//! 在线解释：把当前高亮的字词送到本地词典服务，取回读音与释义。
//!
//! 服务约定：`GET http://127.0.0.1:3000/api/v1/entries?q=<汉字或词语>`，正常时返回
//! `{ ok: true, result: { readings: [...], sourceUrl } }`，失败时返回
//! `{ ok: false, error: { message } }`。面板只要「音」和「释」：
//! `readings[].pinyin` 与 `readings[].meanings[].text`。
//!
//! `meanings[].extras` 是例句，不取；部分条目的 `text` 开头还混着
//! 「dí ㄉㄧˊ 」这样的读音前缀，也在这里剥掉，免得和「音」一行重复。

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::article::chars::is_han;

/// 本地词典服务的入口。
pub const ENDPOINT: &str = "http://127.0.0.1:3000/api/v1/entries";

/// 本地服务不该慢：超过这个时间就当作不可用，避免后台任务一直挂着。
const TIMEOUT: Duration = Duration::from_secs(5);

static HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .build()
        .new_agent()
});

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
    entry: Entry,
}

/// 读本地缓存；没有文件、文件损坏或查询词对不上都当作未命中。
///
/// 旧缓存可能是在修正机制之前写下的，读取时再过一遍规范化，保证界面与
/// 磁盘里的修正规则一致。
pub fn load_cached(cache_dir: &Path, query: &str) -> Option<Entry> {
    let text = std::fs::read_to_string(cache_path(cache_dir, query)).ok()?;
    let cached: CachedEntry = serde_json::from_str(&text).ok()?;
    if cached.query != query {
        return None;
    }
    Some(normalize_entry(cached.entry))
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
        entry: entry.clone(),
    };
    let text = serde_json::to_string_pretty(&cached).context("序列化释义缓存失败")?;
    crate::fsutil::write_atomic(&cache_path(cache_dir, query), &text)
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
    let mut response = HTTP
        .get(ENDPOINT)
        .query("q", query)
        .header("Accept", "application/json")
        .config()
        // 4xx / 5xx 也把响应体读出来，交给 parse 里的 error 分支给出中文提示。
        .http_status_as_error(false)
        .build()
        .call()
        .map_err(|error| anyhow!("连接在线解释服务失败：{error}"))?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .read_to_string()
        .context("读取在线解释响应失败")?;
    if (200..300).contains(&status) {
        parse(&text)
    } else {
        // 404 也可能是合法的「未收录」，由 parse 按 NOT_FOUND 转成空词条。
        parse(&text).with_context(|| format!("在线解释服务返回 HTTP {status}"))
    }
}

/// 解析接口响应，只保留「音」与「释」。
fn parse(text: &str) -> Result<Entry> {
    let envelope: Envelope = serde_json::from_str(text)
        .with_context(|| format!("在线解释响应不是合法 JSON：{}", truncate(text, 200)))?;
    if !envelope.ok {
        let error = envelope.error.unwrap_or_default();
        if error.code == "NOT_FOUND" {
            return Ok(Entry::default());
        }
        let message = if error.message.trim().is_empty() {
            "在线解释服务返回失败".to_string()
        } else {
            error.message
        };
        bail!("{message}");
    }
    let raw = envelope
        .result
        .ok_or_else(|| anyhow!("在线解释响应里没有 result"))?;
    let readings = raw
        .readings
        .into_iter()
        .filter_map(|reading| {
            let pinyin = reading.pinyin.trim().to_string();
            let explanation = reading
                .meanings
                .iter()
                .filter_map(clean_meaning)
                .collect::<Vec<_>>()
                .join(" ");
            let explanation = normalize_explanation(&explanation).trim().to_string();
            if pinyin.is_empty() && explanation.is_empty() {
                None
            } else {
                Some(Reading {
                    pinyin,
                    explanation,
                })
            }
        })
        .collect();
    Ok(Entry {
        readings,
        source_url: raw.source_url.filter(|url| !url.trim().is_empty()),
    })
}

/// 一条释义：去掉句首的拼音 / 注音、括号里的纯读音与纯英文内容，只留中文解释。
fn clean_meaning(meaning: &RawMeaning) -> Option<String> {
    let text = strip_reading_prefix(meaning.text.trim());
    let text = strip_reading_parentheticals(text);
    let text = text.trim();
    if text.is_empty() || !text.chars().any(is_han) {
        return None;
    }
    let marker = meaning.marker.trim();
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

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut out: String = text.chars().take(limit).collect();
    out.push('…');
    out
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    result: Option<RawEntry>,
    #[serde(default)]
    error: Option<RawError>,
}

#[derive(Deserialize)]
struct RawEntry {
    #[serde(default)]
    readings: Vec<RawReading>,
    #[serde(rename = "sourceUrl", default)]
    source_url: Option<String>,
}

#[derive(Deserialize)]
struct RawReading {
    #[serde(default)]
    pinyin: String,
    #[serde(default)]
    meanings: Vec<RawMeaning>,
}

#[derive(Deserialize)]
struct RawMeaning {
    #[serde(default)]
    marker: String,
    #[serde(default)]
    text: String,
}

#[derive(Default, Deserialize)]
struct RawError {
    #[serde(default)]
    code: String,
    #[serde(default)]
    message: String,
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
    fn parses_readings_and_drops_examples_and_reading_prefix() {
        let text = r#"{
            "ok": true,
            "result": {
                "query": "的",
                "readings": [
                    {
                        "pinyin": "dí",
                        "meanings": [
                            {
                                "marker": "◎",
                                "text": "dí ㄉㄧˊ 真实，实在。",
                                "extras": [{"label": "例如", "text": "～确。"}]
                            }
                        ]
                    },
                    {
                        "pinyin": "de",
                        "meanings": [
                            {
                                "marker": "①",
                                "text": "用在词或词组后表明形容词性。",
                                "extras": [{"label": "例如", "text": "美丽～。"}]
                            }
                        ]
                    }
                ],
                "sourceUrl": "https://example.com/zi-30340"
            }
        }"#;
        let entry = parse(text).expect("响应可解析");
        assert_eq!(
            entry.readings,
            vec![
                Reading {
                    pinyin: "dí".into(),
                    explanation: "真实，实在。".into(),
                },
                Reading {
                    pinyin: "de".into(),
                    explanation: "① 用在词或词组后表明形容词性。".into(),
                },
            ]
        );
        assert_eq!(
            entry.source_url.as_deref(),
            Some("https://example.com/zi-30340")
        );
    }

    /// 项目符号替换属于通用修正，网络结果与缓存读取都走同一条路径。
    #[test]
    fn parse_replaces_bullets_too() {
        let text = r#"{
            "ok": true,
            "result": {
                "readings": [{
                    "pinyin": "jiǎ",
                    "meanings": [{"marker": "①", "text": "甲 • 乙"}]
                }]
            }
        }"#;
        let entry = parse(text).expect("响应可解析");
        assert_eq!(entry.readings[0].explanation, "① 甲 · 乙");
    }

    #[test]
    fn drops_english_only_meanings_and_keeps_readings_with_pinyin() {
        let text = r#"{
            "ok": true,
            "result": {
                "readings": [
                    {
                        "pinyin": "yī",
                        "meanings": [
                            {"marker": "◎", "text": "one"},
                            {"marker": "①", "text": "最小的正整数。"}
                        ]
                    },
                    {
                        "pinyin": "",
                        "meanings": [{"marker": "◎", "text": "hello"}]
                    }
                ]
            }
        }"#;
        let entry = parse(text).expect("响应可解析");
        assert_eq!(entry.readings.len(), 1);
        assert_eq!(entry.readings[0].pinyin, "yī");
        assert_eq!(entry.readings[0].explanation, "① 最小的正整数。");
        assert_eq!(entry.source_url, None);
    }

    #[test]
    fn parses_service_error_message() {
        let text = r#"{
            "ok": false,
            "error": {"code": "INVALID_QUERY", "message": "只支持汉字或由汉字组成的词语。"}
        }"#;
        let error = parse(text).expect_err("ok=false 应当报错");
        assert_eq!(error.to_string(), "只支持汉字或由汉字组成的词语。");
    }

    #[test]
    fn not_found_is_an_empty_entry() {
        let text = r#"{
            "ok": false,
            "error": {"code": "NOT_FOUND", "message": "未收录这个词。"}
        }"#;
        assert_eq!(parse(text).unwrap(), Entry::default());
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
