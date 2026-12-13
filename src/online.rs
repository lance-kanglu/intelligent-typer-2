//! 在线解释：直接抓取汉语国学页面，解析当前字词的读音与释义。
//!
//! 单字走 `/zidian/zi-<codepoint>`；词语先走 `/cidian/search?words=<词语>`，
//! 从搜索结果里找到完全同名的词条，再进 `/cidian/ci-<hash>` 详情页。页面解析
//! 在 [`page`] 里。
//!
//! 站点偶尔会返回一张「安全验证」页而不是正文：要按页面里的脚本算一个工作量
//! 证明，拿到放行 cookie 后重新请求，这部分在 [`challenge`] 里。
//!
//! 只保留「音」和「释」：例句、英文、引证等 extra 内容不取；释义里混入的
//! 句首读音、纯读音括号、列表编号等项目在 [`normalize_explanation`] 统一修正。

mod challenge;
mod dom;
mod page;
mod rate_limit;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use ureq::ResponseExt;

use crate::article::chars::is_han;

const BASE_URL: &str = "https://www.hanyuguoxue.com";
const MAX_QUERY_LENGTH: usize = 24;
const TIMEOUT: Duration = Duration::from_secs(15);
/// 释义缓存的总量上限：条目数与磁盘占用，超过就按 LRU 删最旧的。
const CACHE_MAX_ENTRIES: usize = 10_000;
const CACHE_MAX_BYTES: u64 = 400 * 1024 * 1024;
/// 空结果 (查不到) 的缓存时间：上游后来补了词条时不能永远显示「未收录」。
const EMPTY_CACHE_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// 词典页响应体上限：正常页面几十 KB，超过 2 MB 的多半不是我们要解析的东西，
/// 先挡住，免得先读进内存再被 DOM 遍历拖垮。
const MAX_PAGE_BYTES: u64 = 2 * 1024 * 1024;
/// 安全验证 cookie 的有效期是 60 秒；留一点余量，过期前重新解一次。
const CHALLENGE_COOKIE_TTL: Duration = Duration::from_secs(50);

/// 上游请求头：与 Chrome 直接打开详情页时发送的一致。
///
/// 汉语国学按出口 IP 限流时，缺少 `Referer` 与 `Sec-Fetch-*` 的请求更容易被
/// 判成爬虫；这里按 hanyu-explanation 的 `REQUEST_HEADERS` 补齐。
const REQUEST_HEADERS: &[(&str, &str)] = &[
    (
        "accept",
        "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8",
    ),
    ("accept-language", "zh-CN,zh;q=0.9,en;q=0.6"),
    ("cache-control", "max-age=0"),
    ("referer", "https://www.hanyuguoxue.com/"),
    (
        "sec-ch-ua",
        "\"Chromium\";v=\"131\", \"Not_A Brand\";v=\"24\"",
    ),
    ("sec-ch-ua-mobile", "?0"),
    ("sec-ch-ua-platform", "\"Windows\""),
    ("sec-fetch-dest", "document"),
    ("sec-fetch-mode", "navigate"),
    ("sec-fetch-site", "same-origin"),
    ("sec-fetch-user", "?1"),
    ("upgrade-insecure-requests", "1"),
    (
        "user-agent",
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
    ),
];

static HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .new_agent()
});

/// 全局上游请求节流：每秒最多发出 1 次请求，重试也计入。
static THROTTLE: LazyLock<rate_limit::Throttle> =
    LazyLock::new(|| rate_limit::Throttle::new(rate_limit::MIN_INTERVAL));

/// 通过安全验证后的 cookie 与写入时刻：有效期内所有请求都带上，免得每次
/// 取正文都先解一遍工作量证明。
static CHALLENGE_COOKIE: LazyLock<Mutex<Option<(String, Instant)>>> =
    LazyLock::new(|| Mutex::new(None));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueryKind {
    Character,
    Word,
}

struct PageResponse {
    final_url: String,
    status: u16,
    content_type: String,
    body: String,
}

/// 一个词条：几条读音，以及双击时打开的来源页。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub readings: Vec<Reading>,
    pub source_url: Option<String>,
}

/// 一条读音：拼音 + 对应的全部释义 (已去掉例句与句首读音)。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub pinyin: String,
    pub explanation: String,
}

/// 落盘缓存的一条记录：带上原始查询词，文件名冲突或旧数据都能校验。
#[derive(Serialize, Deserialize)]
struct CachedEntry {
    query: String,
    /// 写入时间 (Unix 秒)。空结果按它算 TTL；旧缓存没有这个字段时按 0 处理。
    #[serde(default)]
    saved_at: u64,
    entry: Entry,
}

/// 读本地缓存；没有文件、文件损坏或查询词对不上都当作未命中。
///
/// 旧缓存可能是在修正机制之前写下的，读取时再过一遍规范化，保证界面与
/// 磁盘里的修正规则一致。
pub fn load_cached(cache_dir: &Path, query: &str) -> Option<Entry> {
    let path = cache_path(cache_dir, query);
    let text = fs::read_to_string(&path).ok()?;
    let cached: CachedEntry = serde_json::from_str(&text).ok()?;
    if cached.query != query {
        return None;
    }
    let entry = normalize_entry(cached.entry);
    // 空结果带 TTL：上游后补词条时要能重新查到；非空结果不受时间影响。
    if entry.readings.is_empty() && empty_cache_expired(cached.saved_at) {
        let _ = fs::remove_file(&path);
        return None;
    }
    // LRU 用文件 mtime：命中就把 mtime 刷新成现在，清理时最旧的最先删。
    // `File::set_modified` 只改时间戳，不重写内容。
    if let Ok(file) = fs::File::open(&path) {
        let _ = file.set_modified(SystemTime::now());
    }
    Some(entry)
}

/// 空结果是否已经超过 [`EMPTY_CACHE_TTL`]；没有时间戳的旧缓存按过期处理。
fn empty_cache_expired(saved_at: u64) -> bool {
    if saved_at == 0 {
        return true;
    }
    crate::article::now_secs().saturating_sub(saved_at) > EMPTY_CACHE_TTL.as_secs()
}

fn normalize_entry(mut entry: Entry) -> Entry {
    for reading in &mut entry.readings {
        reading.explanation = normalize_explanation(&reading.explanation)
            .trim()
            .to_string();
    }
    entry
}

/// 写本地缓存：一个查询一个文件，覆盖写；失败不影响本次显示。
pub fn save_cached(cache_dir: &Path, query: &str, entry: &Entry) -> Result<()> {
    let cached = CachedEntry {
        query: query.to_string(),
        saved_at: crate::article::now_secs(),
        entry: entry.clone(),
    };
    let text = serde_json::to_string_pretty(&cached).context("序列化释义缓存失败")?;
    crate::fsutil::write_atomic(&cache_path(cache_dir, query), &text)?;
    // 缓存目录没有外部索引，只能写完之后扫一遍：条目数与总字节数任一超限，
    // 就按 mtime 从旧到新删。查询本身有 1 秒节流，这个扫描不会成为热点。
    prune_cache(cache_dir);
    Ok(())
}

/// 清空释义缓存目录里的全部 JSON，返回删除的文件数。
pub fn clear_cache(cache_dir: &Path) -> std::io::Result<usize> {
    let mut removed = 0usize;
    for entry in fs::read_dir(cache_dir)? {
        let path = entry?.path();
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            fs::remove_file(&path)?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// 删掉一个查询词的磁盘缓存；「重试」要让下一次查询真的发出去。
pub fn forget_cached(cache_dir: &Path, query: &str) -> std::io::Result<()> {
    match fs::remove_file(cache_path(cache_dir, query)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn prune_cache(cache_dir: &Path) {
    if let Err(error) = prune_cache_to(cache_dir, CACHE_MAX_ENTRIES, CACHE_MAX_BYTES) {
        crate::applog::write(&format!("[错误] 清理释义缓存失败：{error}"));
    }
}

/// 按「条目数 + 总字节数」两条上限删最旧的缓存；`keep` 是保留上限，便于单测。
fn prune_cache_to(cache_dir: &Path, max_entries: usize, max_bytes: u64) -> std::io::Result<()> {
    let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for entry in fs::read_dir(cache_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let meta = entry.metadata()?;
        if !meta.is_file() {
            continue;
        }
        files.push((meta.modified().unwrap_or(UNIX_EPOCH), meta.len(), path));
    }
    let mut total_bytes: u64 = files.iter().map(|(_, len, _)| *len).sum();
    if files.len() <= max_entries && total_bytes <= max_bytes {
        return Ok(());
    }
    files.sort_by_key(|(modified, _, _)| *modified);
    let mut count = files.len();
    for (_, len, path) in files {
        if count <= max_entries && total_bytes <= max_bytes {
            break;
        }
        match fs::remove_file(&path) {
            Ok(()) => {
                count -= 1;
                total_bytes = total_bytes.saturating_sub(len);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                count -= 1;
                total_bytes = total_bytes.saturating_sub(len);
            }
            Err(error) => {
                crate::applog::write(&format!(
                    "[错误] 删除旧释义缓存 {} 失败：{error}",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

/// 文件名用查询词的 UTF-8 十六进制，避开 Windows 文件名的非法字符与大小写歧义。
fn cache_path(cache_dir: &Path, query: &str) -> PathBuf {
    cache_dir.join(format!("{}.json", hex_encode(query)))
}

fn hex_encode(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(text.len() * 2);
    for byte in text.bytes() {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// 查询一个汉字或词语。
pub fn fetch(query: &str) -> Result<Entry> {
    let (query, kind) = normalize_query(query)?;
    match kind {
        QueryKind::Character => fetch_character(&query),
        QueryKind::Word => fetch_word(&query),
    }
}

fn fetch_character(query: &str) -> Result<Entry> {
    let codepoint = query.chars().next().map(|ch| ch as u32).unwrap_or(0);
    let response = fetch_page(&format!("{BASE_URL}/zidian/zi-{codepoint}"))?;
    if response.status == 404 {
        return Ok(Entry::default());
    }
    check_response(&response)?;
    page::parse_character(&response.body, &response.final_url)
}

/// 词语要先查一次搜索页：站点不再把 `/cidian/search` 直接重定向到详情页，
/// 而是给一张结果列表，得自己挑出完全同名的那一条。
fn fetch_word(query: &str) -> Result<Entry> {
    let search_url = format!("{BASE_URL}/cidian/search?words={}", percent_encode(query));
    let response = fetch_page(&search_url)?;
    if response.status == 404 {
        return Ok(Entry::default());
    }
    check_response(&response)?;
    // 旧版会直接重定向到详情页；两套行为都兼容。
    if url_path(&response.final_url).starts_with("/cidian/ci-") {
        return page::parse_word(&response.body, &response.final_url);
    }
    let Some(path) = page::find_word_link(&response.body, query)? else {
        return Ok(Entry::default());
    };
    let response = fetch_page(&format!("{BASE_URL}{path}"))?;
    if response.status == 404 {
        return Ok(Entry::default());
    }
    check_response(&response)?;
    page::parse_word(&response.body, &response.final_url)
}

/// 上游非 2xx 与内容类型不对的响应，统一在这里转成用户能看懂的报错。
fn check_response(response: &PageResponse) -> Result<()> {
    if !(200..300).contains(&response.status) {
        bail!("{}", response_error_message(response.status));
    }
    if !response.content_type.contains("text/html") {
        bail!("汉语国学返回了非网页内容");
    }
    Ok(())
}

/// 上游非 2xx 状态对应的提示；404 在调用处单独处理成「未收录」。
fn response_error_message(status: u16) -> String {
    match status {
        403 | 429 => "汉语国学暂时限制了访问，请稍后再试。".to_string(),
        503 => "汉语国学的详情页暂时返回 503，可能是站点限流或当前网络访问受限；请稍后重试，或切换网络与代理。".to_string(),
        status => format!("汉语国学返回了异常状态 {status}"),
    }
}

fn normalize_query(input: &str) -> Result<(String, QueryKind)> {
    let query: String = input.chars().filter(|ch| !ch.is_whitespace()).collect();
    if query.is_empty() {
        bail!("请输入一个汉字或词语");
    }
    let length = query.chars().count();
    if length > MAX_QUERY_LENGTH {
        bail!("查询内容不能超过 {MAX_QUERY_LENGTH} 个汉字");
    }
    if !query.chars().all(is_han) {
        bail!("只支持汉字或由汉字组成的词语");
    }
    Ok((
        query,
        if length == 1 {
            QueryKind::Character
        } else {
            QueryKind::Word
        },
    ))
}

fn percent_encode(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    out
}

fn url_path(url: &str) -> &str {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    rest.find('/').map(|index| &rest[index..]).unwrap_or("/")
}

fn fetch_page(url: &str) -> Result<PageResponse> {
    let mut last_error = String::new();
    // 三次机会：首次请求、5xx 重试、安全验证后带上 cookie 重来。
    for attempt in 0..3 {
        // 每次真正发请求前先排队；首次请求与失败重试都算一次上游请求。
        THROTTLE.wait();
        let mut request = HTTP.get(url);
        for (name, value) in REQUEST_HEADERS {
            request = request.header(*name, *value);
        }
        if let Some(cookie) = challenge_cookie() {
            request = request.header("cookie", cookie);
        }
        let response = request
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(TIMEOUT))
            .build()
            .call();
        match response {
            Ok(mut response) => {
                let status = response.status().as_u16();
                let final_url = response.get_uri().to_string();
                let content_type = response
                    .headers()
                    .get("content-type")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                let body = response
                    .body_mut()
                    .with_config()
                    .limit(MAX_PAGE_BYTES)
                    .read_to_string()
                    .context("读取汉语国学页面失败")?;
                if challenge::is_challenge(&body) {
                    if attempt == 2 {
                        bail!("汉语国学要求安全验证，重试后仍未通过");
                    }
                    let cookie = challenge::solve(&body).context("解汉语国学安全验证失败")?;
                    remember_challenge_cookie(cookie);
                    continue;
                }
                if status >= 500 && attempt == 0 {
                    thread::sleep(Duration::from_millis(250));
                    continue;
                }
                return Ok(PageResponse {
                    final_url,
                    status,
                    content_type,
                    body,
                });
            }
            Err(error) => {
                last_error = error.to_string();
                if attempt == 0 {
                    thread::sleep(Duration::from_millis(250));
                }
            }
        }
    }
    bail!("无法连接汉语国学：{last_error}")
}

/// 取有效期内缓存的放行 cookie。
fn challenge_cookie() -> Option<String> {
    let guard = CHALLENGE_COOKIE.lock().ok()?;
    guard
        .as_ref()
        .filter(|(_, saved_at)| saved_at.elapsed() < CHALLENGE_COOKIE_TTL)
        .map(|(cookie, _)| cookie.clone())
}

fn remember_challenge_cookie(cookie: String) {
    if let Ok(mut guard) = CHALLENGE_COOKIE.lock() {
        *guard = Some((cookie, Instant::now()));
    }
}

/// 把一条读音的原始释义整理成面板直接可用的文本。
pub(super) fn build_reading(pinyin: &str, meanings: &[(String, String)]) -> Reading {
    let explanation = meanings
        .iter()
        .filter_map(|(marker, text)| clean_meaning(marker, text))
        .collect::<Vec<_>>()
        .join(" ");
    let explanation = normalize_explanation(&explanation).trim().to_string();
    Reading {
        pinyin: pinyin.trim().to_string(),
        explanation,
    }
}

/// 一条释义：去掉句首的拼音 / 注音、括号里的纯读音与纯英文内容，只留中文解释。
fn clean_meaning(marker: &str, text: &str) -> Option<String> {
    let text = strip_reading_prefix(text.trim());
    let text = strip_reading_parentheticals(text);
    let text = text.trim();
    if text.is_empty() || !text.chars().any(is_han) {
        return None;
    }
    let marker = marker.trim();
    Some(match marker {
        // 「◎」只是单条释义的装饰，不占一个编号位。
        "" | "◎" => text.to_string(),
        marker => format!("{marker} {text}"),
    })
}

/// 统一「释」里的编号与标点：`1. ` → `① `，全角圆括号按正文规则改半角。
fn normalize_explanation(text: &str) -> String {
    let numbered = normalize_numbering(text);
    // 词典里用项目符号「•」分条，UI 统一改成间隔号「·」。
    normalize_punctuation(&numbered).replace('•', "·")
}

/// 把列表编号换成带圈数字；编号前的分隔空格一并收掉，接在上一句后面。
fn normalize_numbering(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < chars.len() {
        let Some((marker, end)) = numbered_marker(&chars, index) else {
            out.push(chars[index]);
            index += 1;
            continue;
        };
        while out.chars().last().is_some_and(|ch| ch.is_whitespace()) {
            out.pop();
        }
        out.push(marker);
        out.push(' ');
        index = end;
    }
    out
}

/// 识别 `1. ` / `2、` / `3．` 这类编号，返回带圈数字与编号后的位置。
fn numbered_marker(chars: &[char], index: usize) -> Option<(char, usize)> {
    if index > 0 && !is_numbering_boundary(chars[index - 1]) {
        return None;
    }
    let mut cursor = index;
    let mut value = 0u32;
    let mut digits = 0usize;
    while cursor < chars.len() && digits < 2 {
        let Some(digit) = chars[cursor].to_digit(10) else {
            break;
        };
        value = value * 10 + digit;
        cursor += 1;
        digits += 1;
    }
    if digits == 0 || cursor >= chars.len() {
        return None;
    }
    // 第三位还是数字：2024. 不是编号；紧跟着数字的 `.` 是小数点。
    if chars[cursor].is_ascii_digit() {
        return None;
    }
    if !matches!(chars[cursor], '.' | '．' | '、') {
        return None;
    }
    let mut end = cursor + 1;
    if end < chars.len() && chars[end].is_ascii_alphanumeric() {
        return None;
    }
    let marker = circled_number(value)?;
    while end < chars.len() && chars[end].is_whitespace() {
        end += 1;
    }
    Some((marker, end))
}

fn is_numbering_boundary(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '。' | '！' | '？' | '；' | '：' | '，' | '、' | '”' | '」' | '』'
        )
}

/// 1 ~ 20 对应 ① ~ ⑳；超出范围不转换。
fn circled_number(value: u32) -> Option<char> {
    if (1..=20).contains(&value) {
        char::from_u32(0x2460 + value - 1)
    } else {
        None
    }
}

/// 全角圆括号转半角，并与相邻文字留一个空格；弯引号统一成直角引号。
fn normalize_punctuation(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '（' => {
                let mut next = index + 1;
                while next < chars.len() && chars[next].is_whitespace() {
                    next += 1;
                }
                if needs_space_before_paren(out.chars().last()) {
                    out.push(' ');
                }
                out.push('(');
                index = next;
            }
            '）' => {
                while out.chars().last().is_some_and(|ch| ch.is_whitespace()) {
                    out.pop();
                }
                out.push(')');
                if index + 1 < chars.len()
                    && !chars[index + 1].is_whitespace()
                    && !is_punctuation(chars[index + 1])
                {
                    out.push(' ');
                }
                index += 1;
            }
            '“' => {
                out.push('「');
                let mut next = index + 1;
                while next < chars.len() && chars[next].is_whitespace() {
                    next += 1;
                }
                index = next;
            }
            '”' => {
                while out.chars().last().is_some_and(|ch| ch.is_whitespace()) {
                    out.pop();
                }
                out.push('」');
                index += 1;
            }
            ch => {
                out.push(ch);
                index += 1;
            }
        }
    }
    out
}

fn needs_space_before_paren(prev: Option<char>) -> bool {
    prev.is_some_and(|ch| !ch.is_whitespace() && !is_punctuation(ch))
}

fn is_punctuation(ch: char) -> bool {
    ch.is_ascii_punctuation()
        || matches!(
            ch,
            '。' | '，'
                | '、'
                | '；'
                | '：'
                | '？'
                | '！'
                | '…'
                | '—'
                | '～'
                | '·'
                | '‘'
                | '’'
                | '“'
                | '”'
                | '「'
                | '」'
                | '『'
                | '』'
                | '（'
                | '）'
                | '《'
                | '》'
                | '【'
                | '】'
                | '〈'
                | '〉'
        )
}

/// 剥掉释义开头的「拼音 + 注音」：`dí ㄉㄧˊ 真实，实在。` → `真实，实在。`。
///
/// 只剥开头连续出现的拼音 / 注音词；碰到第一个中文或标点就停，避免误伤
/// 以英文缩写开头的正常解释。
fn strip_reading_prefix(text: &str) -> &str {
    let mut rest = text;
    let mut stripped = false;
    while let Some(end) = rest.find(|ch: char| ch.is_whitespace()) {
        let token = &rest[..end];
        if is_pinyin_token(token) || is_zhuyin_token(token) {
            rest = rest[end..].trim_start();
            stripped = true;
        } else {
            break;
        }
    }
    if stripped { rest } else { text }
}

/// 剥掉只含读音的括号：`〔自～儿（ gěr ）〕` → `〔自～儿〕`。
///
/// 词典里的括注有时只是给多音字再标一遍读音；「音」一行已经有拼音了，不需要。
/// 括号里只要出现汉字就原样保留 —— 那是解释，不是读音。
fn strip_reading_parentheticals(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        let close = match ch {
            '(' => Some(')'),
            '（' => Some('）'),
            _ => None,
        };
        let Some(close) = close else {
            out.push(ch);
            continue;
        };
        let mut inner = String::new();
        let mut closed = false;
        for next in chars.by_ref() {
            if next == close {
                closed = true;
                break;
            }
            inner.push(next);
        }
        if closed && is_reading_only(&inner) {
            continue;
        }
        out.push(ch);
        out.push_str(&inner);
        if closed {
            out.push(close);
        }
    }
    out
}

/// 括号里是不是只有读音 / 英文：有汉字就不算，数字也保守地当正文保留。
fn is_reading_only(inner: &str) -> bool {
    let inner = inner.trim();
    !inner.is_empty()
        && !inner.chars().any(is_han)
        && inner
            .chars()
            .all(|ch| ch.is_whitespace() || is_pinyin_char(ch) || is_zhuyin_char(ch) || ch == '·')
}

/// 形如 `dí` / `lǜ` / `dǎ` 的拼音词。
fn is_pinyin_token(token: &str) -> bool {
    !token.is_empty() && token.chars().all(is_pinyin_char)
}

fn is_pinyin_char(ch: char) -> bool {
    ch.is_ascii_alphabetic()
        // 带声调的字母：ā á ǎ à、ǖ ǘ ǚ ǜ、ê 等都在 Latin-1 / Extended-A。
        || ('\u{00C0}'..='\u{024F}').contains(&ch)
}

/// 形如 `ㄉㄧˊ` / `ㄏㄠˇ` 的注音词。
fn is_zhuyin_token(token: &str) -> bool {
    !token.is_empty() && token.chars().all(is_zhuyin_char)
}

fn is_zhuyin_char(ch: char) -> bool {
    matches!(
        ch as u32,
        // 注音符号、扩展注音与四个声调符号。
        0x3100..=0x312F | 0x31A0..=0x31BF | 0x02C7..=0x02CC | 0x02D9
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "intelligent-typer-2-online-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn normalize_query_accepts_han_and_rejects_other() {
        assert_eq!(
            normalize_query(" 盼 望 ").unwrap(),
            ("盼望".into(), QueryKind::Word)
        );
        assert_eq!(normalize_query("好").unwrap().1, QueryKind::Character);
        assert!(normalize_query("hello").is_err());
        assert!(normalize_query("好a").is_err());
        assert!(normalize_query(&"好".repeat(MAX_QUERY_LENGTH + 1)).is_err());
    }

    #[test]
    fn request_headers_look_like_a_browser_navigation() {
        let header = |name: &str| {
            REQUEST_HEADERS
                .iter()
                .find_map(|(key, value)| (*key == name).then_some(*value))
        };

        assert_eq!(header("referer"), Some("https://www.hanyuguoxue.com/"));
        assert_eq!(header("sec-fetch-dest"), Some("document"));
        assert_eq!(header("sec-fetch-mode"), Some("navigate"));
        assert_eq!(header("sec-fetch-site"), Some("same-origin"));
        assert_eq!(header("sec-fetch-user"), Some("?1"));
        assert_eq!(header("upgrade-insecure-requests"), Some("1"));
        assert_eq!(header("cache-control"), Some("max-age=0"));
        assert!(header("accept").unwrap().contains("image/avif"));
        assert!(header("user-agent").unwrap().contains("Mozilla/5.0"));
    }

    #[test]
    fn response_error_message_explains_503() {
        let unavailable = response_error_message(503);
        assert!(unavailable.contains("503"));
        assert!(unavailable.contains("切换网络与代理"));
        assert_eq!(
            response_error_message(403),
            "汉语国学暂时限制了访问，请稍后再试。"
        );
        assert!(response_error_message(500).contains("500"));
    }

    #[test]
    fn disk_cache_round_trips_success_and_negative_entries() {
        let dir = temp_dir("cache");
        let entry = Entry {
            readings: vec![Reading {
                pinyin: "pàn".into(),
                explanation: "① 见「盼」".into(),
            }],
            source_url: Some("https://example.com/zi-30460".into()),
        };
        assert_eq!(load_cached(&dir, "盼"), None);
        save_cached(&dir, "盼", &entry).unwrap();
        assert_eq!(load_cached(&dir, "盼"), Some(entry));
        assert_eq!(
            load_cached(&dir, "望"),
            None,
            "不同查询词不能命中别人的缓存"
        );

        save_cached(&dir, "不存在的词", &Entry::default()).unwrap();
        assert_eq!(
            load_cached(&dir, "不存在的词"),
            Some(Entry::default()),
            "查不到也要缓存，避免反复请求"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_cache_explanation_is_normalized_on_load() {
        let dir = temp_dir("old-cache");
        let old = Entry {
            readings: vec![Reading {
                pinyin: "jiǎ".into(),
                explanation: "① 甲 • 乙".into(),
            }],
            source_url: None,
        };
        save_cached(&dir, "甲", &old).unwrap();
        let loaded = load_cached(&dir, "甲").expect("旧缓存可读");
        assert_eq!(loaded.readings[0].explanation, "① 甲 · 乙");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 空结果有 TTL：过期的「未收录」要能在下次查询时重新联网；非空结果不受影响。
    #[test]
    fn empty_results_expire_but_real_entries_do_not() {
        let dir = temp_dir("ttl");
        let old = crate::article::now_secs() - EMPTY_CACHE_TTL.as_secs() - 1;
        let expired = CachedEntry {
            query: "无".into(),
            saved_at: old,
            entry: Entry::default(),
        };
        let path = cache_path(&dir, "无");
        std::fs::write(&path, serde_json::to_string(&expired).unwrap()).unwrap();
        assert_eq!(load_cached(&dir, "无"), None, "过期空结果不能命中");
        assert!(!path.exists(), "过期空结果顺手删掉");

        let real = CachedEntry {
            query: "甲".into(),
            saved_at: old,
            entry: Entry {
                readings: vec![Reading {
                    pinyin: "jiǎ".into(),
                    explanation: "① 天干第一位".into(),
                }],
                source_url: None,
            },
        };
        std::fs::write(
            cache_path(&dir, "甲"),
            serde_json::to_string(&real).unwrap(),
        )
        .unwrap();
        assert!(load_cached(&dir, "甲").is_some(), "非空结果不因 TTL 失效");

        // 没有时间戳的旧缓存：非空的照旧能用，空结果按过期处理。
        let legacy = CachedEntry {
            query: "乙".into(),
            saved_at: 0,
            entry: Entry {
                readings: vec![Reading {
                    pinyin: "yǐ".into(),
                    explanation: "① 天干第二位".into(),
                }],
                source_url: None,
            },
        };
        std::fs::write(
            cache_path(&dir, "乙"),
            serde_json::to_string(&legacy).unwrap(),
        )
        .unwrap();
        assert!(load_cached(&dir, "乙").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 超出条目上限时按 mtime 从旧到新删，保留最新写入的那一条。
    #[test]
    fn cache_pruning_drops_the_oldest_entries() {
        let dir = temp_dir("prune-entries");
        for (name, age_minutes) in [("old", 30u64), ("mid", 20), ("new", 10)] {
            let path = cache_path(&dir, name);
            std::fs::write(&path, "{}").unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age_minutes * 60))
                .unwrap();
        }
        prune_cache_to(&dir, 2, u64::MAX).unwrap();
        assert!(!cache_path(&dir, "old").exists(), "最旧的先删");
        assert!(cache_path(&dir, "mid").exists());
        assert!(cache_path(&dir, "new").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 字节上限同样生效：删到总大小落回上限以内。
    #[test]
    fn cache_pruning_honours_the_byte_budget() {
        let dir = temp_dir("prune-bytes");
        for (name, age_minutes) in [("old", 30u64), ("mid", 20), ("new", 10)] {
            let path = cache_path(&dir, name);
            std::fs::write(&path, vec![b'x'; 100]).unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age_minutes * 60))
                .unwrap();
        }
        prune_cache_to(&dir, 100, 150).unwrap();
        assert!(!cache_path(&dir, "old").exists());
        assert!(!cache_path(&dir, "mid").exists());
        assert!(cache_path(&dir, "new").exists(), "最新的留下");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clearing_the_cache_removes_only_json_files() {
        let dir = temp_dir("clear");
        std::fs::write(cache_path(&dir, "甲"), "{}").unwrap();
        std::fs::write(cache_path(&dir, "乙"), "{}").unwrap();
        std::fs::write(dir.join("notes.txt"), "keep").unwrap();
        assert_eq!(clear_cache(&dir).unwrap(), 2);
        assert!(!cache_path(&dir, "甲").exists());
        assert!(dir.join("notes.txt").is_file(), "非缓存文件不能动");
        assert_eq!(clear_cache(&dir).unwrap(), 0, "重复清空是 0");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forgetting_a_missing_entry_is_not_an_error() {
        let dir = temp_dir("forget");
        forget_cached(&dir, "没查过").unwrap();
        save_cached(&dir, "甲", &Entry::default()).unwrap();
        forget_cached(&dir, "甲").unwrap();
        assert!(!cache_path(&dir, "甲").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn strips_pinyin_and_zhuyin_but_not_markers() {
        assert_eq!(
            strip_reading_prefix("dí ㄉㄧˊ 真实，实在。"),
            "真实，实在。"
        );
        assert_eq!(
            strip_reading_prefix("de ㄉㄜ˙ 用在词或词组后。"),
            "用在词或词组后。"
        );
        assert_eq!(strip_reading_prefix("① 优点多。"), "① 优点多。");
        assert_eq!(strip_reading_prefix("X光。"), "X光。");
        assert_eq!(
            strip_reading_parentheticals("〔自～儿（ gěr ）〕自己，亦作“自个儿”。"),
            "〔自～儿〕自己，亦作“自个儿”。"
        );
        assert_eq!(strip_reading_parentheticals("同“地2”（ dì ）"), "同“地2”");
        assert_eq!(
            strip_reading_parentheticals("按（甲）处理"),
            "按（甲）处理",
            "括号里有汉字时是正文，不能删"
        );
    }

    #[test]
    fn normalizes_numbering_and_parentheses_like_the_spec() {
        assert_eq!(
            normalize_explanation("1. 见“盼” 2. 见“盼 2 ” 3. 以愉快或满足的心情期待。"),
            "① 见「盼」② 见「盼 2」③ 以愉快或满足的心情期待。"
        );
        assert_eq!(
            normalize_explanation(
                "① 穿（衣） ② 接触，挨上。③ 使接触别的事物，使附在别的物体上。④ 下落，来源。⑤ 派遣。⑥ 公文用语，表示命令的口气。"
            ),
            "① 穿 (衣) ② 接触，挨上。③ 使接触别的事物，使附在别的物体上。④ 下落，来源。⑤ 派遣。⑥ 公文用语，表示命令的口气。"
        );
        assert_eq!(
            normalize_punctuation("见（ 衣 ）"),
            "见 (衣)",
            "括号内侧不留空格"
        );
        assert_eq!(
            normalize_punctuation("穿（衣），走。"),
            "穿 (衣)，走。",
            "右括号后是标点时不加空格"
        );
        assert_eq!(normalize_explanation("甲•乙•丙"), "甲·乙·丙");
    }

    #[test]
    fn numbering_leaves_decimals_and_long_numbers_alone() {
        assert_eq!(normalize_numbering("3.14 和 2024.10"), "3.14 和 2024.10");
    }
}
