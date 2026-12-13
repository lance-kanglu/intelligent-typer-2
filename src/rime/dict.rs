//! 码表数据结构与解析。
//!
//! `.yaml` 码表按 librime 的规则加载：主码表正文加上文档头 `import_tables`
//! 引用的各码表，按声明顺序合并；每个文件按它自己文档头的 `columns` 定列位
//! (详见 [`RimeDict::load`])。非 yaml 的散表仍按 `code<TAB>text` 宽松解析。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// 码表中的一条记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeEntry {
    /// 键入的编码，例如 `aaad`。
    pub code: Box<str>,
    /// 编码对应的文字，可能是一个字，也可能是词。
    pub text: Box<str>,
}

/// 码表概览信息，用于界面展示。
#[derive(Clone, Debug, Default)]
pub struct DictStats {
    pub name: String,
    pub entries: usize,
    pub chars: usize,
    pub words: usize,
    pub max_code_len: usize,
}

/// 已索引的 Rime 码表。
pub struct RimeDict {
    name: String,
    entries: Vec<CodeEntry>,
    by_code: HashMap<Box<str>, Vec<u32>>,
    /// 单字 -> 记录下标，按编码长度升序排列，长度相同时按编码字典序。
    by_char: HashMap<char, Vec<u32>>,
    /// 词组 -> 记录下标，同样按编码长度升序排列。
    by_word: HashMap<Box<str>, Vec<u32>>,
    max_code_len: usize,
    max_word_len: usize,
}

impl RimeDict {
    /// 从文件加载码表，按扩展名选择解析器。
    ///
    /// `.yaml` / `.yml` 走 librime (`dict_compiler.cc` / `entry_collector.cc`)
    /// 的合并规则：先收主码表正文，再按它文档头 `import_tables` 的声明顺序逐个
    /// 收 `<名字>.dict.yaml` (相对主码表所在目录，名字可带子目录)。被引用码表
    /// 自己的 `import_tables` 不展开 —— librime 只在主表这一层收集文件列表；
    /// 引用自己跳过；被引用的文件缺失则整个加载失败 (librime 的编译直接报错)。
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if !path.exists() {
            bail!("码表文件不存在: {}", path.display());
        }
        let stem = file_stem_name(path);
        if !is_yaml(path) {
            let raw =
                fs::read(path).with_context(|| format!("读取码表失败: {}", path.display()))?;
            return Self::from_entries(
                stem,
                path.to_path_buf(),
                parse_plain_table(&decode_text(&raw)),
            );
        }

        let (header, mut entries) = read_yaml_dict_file(path)?;
        let dir = path.parent().unwrap_or(Path::new("."));
        let self_name = header.name.clone().unwrap_or_else(|| stem.clone());
        for table in &header.import_tables {
            // librime：码表不能引用自己。
            if *table == self_name {
                continue;
            }
            // 引用名只允许相对路径。`dir.join` 遇到 `\evil` / `C:x` 会整体替换目录部分，
            // `..\x` 会往上跳，拼出来可能是任意位置的 `*.dict.yaml`；`cn_dicts/8105`
            // 这种带子目录的名字照常通过 (详见 safe_name_component)。
            if let Err(error) = crate::fsutil::safe_name_component(table) {
                bail!(
                    "码表 {} 的 import_tables 引用名 {:?} 非法：{error}",
                    path.display(),
                    table
                );
            }
            let import_path = crate::fsutil::checked_join(dir, &format!("{table}.dict.yaml"))
                .with_context(|| {
                    format!(
                        "码表 {} 的 import_tables 引用名 {:?} 非法",
                        path.display(),
                        table
                    )
                })?;
            if !import_path.is_file() {
                bail!(
                    "码表 {} 引用的 {} 不存在: {}",
                    path.display(),
                    table,
                    import_path.display()
                );
            }
            let (_, imported) = read_yaml_dict_file(&import_path)
                .with_context(|| format!("加载码表 {} 引用的 {} 失败", path.display(), table))?;
            entries.extend(imported);
        }
        let name = header.name.unwrap_or(stem);
        Self::from_entries(name, path.to_path_buf(), entries)
    }

    /// 用一批已解析的记录建索引。
    pub fn from_entries(name: String, source: PathBuf, entries: Vec<CodeEntry>) -> Result<Self> {
        if entries.is_empty() {
            bail!("码表 {} 中没有解析出任何编码", source.display());
        }
        let mut by_code: HashMap<Box<str>, Vec<u32>> = HashMap::new();
        let mut by_char: HashMap<char, Vec<u32>> = HashMap::new();
        let mut by_word: HashMap<Box<str>, Vec<u32>> = HashMap::new();
        let mut max_code_len = 0usize;
        let mut max_word_len = 1usize;

        let mut kept: Vec<CodeEntry> = Vec::with_capacity(entries.len());
        for entry in entries {
            if entry.code.is_empty() || entry.text.is_empty() {
                continue;
            }
            let idx = kept.len() as u32;
            max_code_len = max_code_len.max(entry.code.chars().count());
            by_code.entry(entry.code.clone()).or_default().push(idx);

            let text_len = entry.text.chars().count();
            if text_len == 1 {
                let ch = entry.text.chars().next().expect("单字符文字");
                by_char.entry(ch).or_default().push(idx);
            } else if text_len <= 6 && entry.text.chars().all(is_cjk_or_common) {
                max_word_len = max_word_len.max(text_len);
                by_word.entry(entry.text.clone()).or_default().push(idx);
            }
            kept.push(entry);
        }

        // 去掉同一编码下重复的文字。保留首次出现，同时把被去掉的下标从旁系索引里
        // 一并剪掉 —— 否则 `codes_for_text` 等会透过 `by_char` / `by_word` 吐重复编码。
        let mut dropped: HashSet<u32> = HashSet::new();
        for list in by_code.values_mut() {
            if list.len() > 1 {
                let mut seen: HashSet<&str> = HashSet::with_capacity(list.len());
                list.retain(|i| {
                    if seen.insert(kept[*i as usize].text.as_ref()) {
                        true
                    } else {
                        dropped.insert(*i);
                        false
                    }
                });
            }
        }
        for list in by_char.values_mut() {
            list.retain(|i| !dropped.contains(i));
        }
        for list in by_word.values_mut() {
            list.retain(|i| !dropped.contains(i));
        }
        if kept.is_empty() {
            bail!("码表 {} 中没有有效编码", source.display());
        }

        let cmp = |entries: &Vec<CodeEntry>, a: &u32, b: &u32| {
            let ea = &entries[*a as usize];
            let eb = &entries[*b as usize];
            ea.code
                .len()
                .cmp(&eb.code.len())
                .then_with(|| ea.code.cmp(&eb.code))
        };
        for list in by_char.values_mut() {
            list.sort_by(|a, b| cmp(&kept, a, b));
        }
        for list in by_word.values_mut() {
            list.sort_by(|a, b| cmp(&kept, a, b));
        }

        Ok(Self {
            name,
            entries: kept,
            by_code,
            by_char,
            by_word,
            max_code_len,
            max_word_len,
        })
    }

    pub fn stats(&self) -> DictStats {
        DictStats {
            name: self.name.clone(),
            entries: self.entries.len(),
            chars: self.by_char.len(),
            words: self.by_word.len(),
            max_code_len: self.max_code_len,
        }
    }

    /// 反查：某个编码对应的全部候选文字，按录入顺序。
    pub fn lookup(&self, code: &str) -> Vec<&str> {
        self.by_code
            .get(code)
            .map(|list| {
                list.iter()
                    .map(|i| self.entries[*i as usize].text.as_ref())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 码表里全部不同的编码 (顺序不定)。「码表分析」按码长分档要用它。
    pub fn codes(&self) -> impl Iterator<Item = &str> {
        self.by_code.keys().map(|code| &**code)
    }

    /// 每个编码下的词条数，顺序不定。
    ///
    /// 只读索引表的长度，不分配 `Vec`：`codes()` + `lookup()` 的写法每遇到一个编码
    /// 就要收集一次候选，9.8 万条的码表在界面每帧扫一遍会很明显。
    pub fn code_counts(&self) -> impl Iterator<Item = (&str, usize)> {
        self.by_code
            .iter()
            .map(|(code, indices)| (&**code, indices.len()))
    }

    /// 某个单字的全部编码，按长度升序。
    pub fn codes_for_char(&self, ch: char) -> Vec<&str> {
        self.by_char
            .get(&ch)
            .map(|list| {
                list.iter()
                    .map(|i| self.entries[*i as usize].code.as_ref())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 某个词组 (含单字) 的全部编码，按长度升序。
    pub fn codes_for_text(&self, text: &str) -> Vec<&str> {
        let mut codes = self.codes_for_char_str(text);
        if codes.is_empty()
            && let Some(list) = self.by_word.get(text)
        {
            codes = list
                .iter()
                .map(|i| self.entries[*i as usize].code.as_ref())
                .collect();
        }
        codes
    }

    fn codes_for_char_str(&self, text: &str) -> Vec<&str> {
        let mut it = text.chars();
        match (it.next(), it.next()) {
            (Some(ch), None) => {
                let mut list = self.codes_for_char(ch);
                list.dedup();
                list
            }
            _ => Vec::new(),
        }
    }

    /// 码表里有没有这个练习单元 (单字或词组)。
    pub fn contains_unit(&self, text: &str) -> bool {
        let mut it = text.chars();
        match (it.next(), it.next()) {
            (Some(ch), None) => self.by_char.contains_key(&ch),
            _ => self.by_word.contains_key(text),
        }
    }

    /// 最短编码 (简码)，也是界面上优先展示的提示。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn shortest_code(&self, text: &str) -> Option<&str> {
        self.codes_for_text(text).into_iter().next()
    }

    /// 用于提示的编码串，例如 `a / aaa / aaaa`。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn code_hint(&self, text: &str) -> Option<String> {
        let codes = sorted_codes(self.codes_for_text(text));
        if codes.is_empty() {
            return None;
        }
        Some(codes.join(" / "))
    }

    /// 以 `pos` 开头、码表里确实存在的最长词组 (2 字以上)，返回词与它的全部编码。
    ///
    /// 就是最大匹配分词的一步：从能取到的最长长度往下试，命中即返回；都没命中
    /// 返回 `None`，调用方退回单字提示。
    pub fn longest_word_at(&self, target: &[char], pos: usize) -> Option<(String, Vec<String>)> {
        let max_len = self.max_word_len.min(target.len().saturating_sub(pos));
        for len in (2..=max_len).rev() {
            let slice = &target[pos..pos + len];
            if !slice.iter().all(|c| is_cjk_or_common(*c)) {
                continue;
            }
            let word: String = slice.iter().collect();
            let Some(list) = self.by_word.get(word.as_str()) else {
                continue;
            };
            let codes = sorted_codes(
                list.iter()
                    .map(|idx| self.entries[*idx as usize].code.as_ref()),
            );
            return Some((word, codes));
        }
        None
    }

    /// 当前位置的练习单元：文字 + 它的全部编码。
    ///
    /// `prefer_word` 为真 (最长模式) 时先按最大匹配取词；否则按单字查，只有单字
    /// 在码表里没有编码时才退回以它开头的最长词 —— 返回的文字与编码永远配套。
    pub fn unit_at(
        &self,
        target: &[char],
        pos: usize,
        prefer_word: bool,
    ) -> Option<(String, Vec<String>)> {
        let head = *target.get(pos)?;
        if prefer_word && let Some(word) = self.longest_word_at(target, pos) {
            return Some(word);
        }
        let codes = sorted_codes(self.codes_for_char(head));
        if !codes.is_empty() {
            return Some((head.to_string(), codes));
        }
        self.longest_word_at(target, pos)
            .or_else(|| Some((head.to_string(), Vec::new())))
    }
}

/// 编码去重并按长度升序 (简码在前)。
fn sorted_codes<'a>(codes: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut list: Vec<&str> = codes.into_iter().filter(|c| seen.insert(c)).collect();
    list.sort_by_key(|code| code.len());
    list.into_iter().map(str::to_string).collect()
}

fn is_cjk_or_common(ch: char) -> bool {
    matches!(ch as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F)
}

/// 读取文本并处理编码：UTF-8 / UTF-16 BOM 优先，失败则退回 GBK。
///
/// GBK 兜底解码出现替换字符时写一条警告：码表既不是 UTF-8 也不像合法 GBK，
/// 多半是别的编码或文件已经损坏，继续按 GBK 读下去只会得到乱码。
pub fn decode_text(raw: &[u8]) -> String {
    let raw = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    if let Some(rest) = raw.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, true);
    }
    if let Some(rest) = raw.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, false);
    }
    if let Ok(text) = std::str::from_utf8(raw) {
        return text.to_string();
    }
    let (text, _, had_errors) = encoding_rs::GBK.decode(raw);
    if had_errors {
        crate::applog::write(
            "[警告] 码表文本既不是 UTF-8 也不像合法的 GBK，按 GBK 解码时出现替换字符，疑似编码不对",
        );
    }
    text.into_owned()
}

/// UTF-16 字节串 → String (已去掉 BOM)。末尾落单的字节补一个替换字符。
fn decode_utf16(raw: &[u8], little_endian: bool) -> String {
    let mut units = Vec::with_capacity(raw.len() / 2);
    for pair in raw.as_chunks::<2>().0 {
        units.push(if little_endian {
            u16::from_le_bytes([pair[0], pair[1]])
        } else {
            u16::from_be_bytes([pair[0], pair[1]])
        });
    }
    if !raw.len().is_multiple_of(2) {
        units.push(0xFFFD);
    }
    String::from_utf16_lossy(&units)
}

/// 解析 `*.dict.yaml` 文本：文档头提供列位声明，正文按列位解析。
///
/// 只拿到一段文本时的便捷入口，不处理 `import_tables` (那需要文件系统，
/// 见 [`RimeDict::load`])；测试与散表用。
#[cfg_attr(not(test), allow(dead_code))]
pub fn parse_rime_dict_yaml(text: &str) -> Vec<CodeEntry> {
    let (header_text, body) = split_yaml_document(text);
    let header = parse_dict_header(header_text);
    parse_dict_body(body, &dict_columns(&header))
}

/// `*.dict.yaml` 文档头里本项目关心的字段 (librime `DictSettings` 的子集)。
#[derive(Debug, Default)]
struct DictHeader {
    /// 文档头的 `name`，librime 以它标识一张码表。
    name: Option<String>,
    /// `import_tables`：按声明顺序一并加载的其他码表名。
    import_tables: Vec<String>,
    /// `columns`：正文各列的标签顺序；未声明时用 librime 的默认列序。
    columns: Option<Vec<String>>,
}

/// 正文列位 (librime `DictSettings::GetColumnIndex`)：未声明 `columns` 时
/// 默认 text=0、code=1、weight=2 —— luna_pinyin 一系「字在前」的格式；
/// 声明了就按声明的位置取 (wubi 一系声明 `[code, text]`)，缺的列视为没有。
struct DictColumns {
    text: Option<usize>,
    code: Option<usize>,
}

fn dict_columns(header: &DictHeader) -> DictColumns {
    match &header.columns {
        None => DictColumns {
            text: Some(0),
            code: Some(1),
        },
        Some(labels) => DictColumns {
            text: labels.iter().position(|label| label == "text"),
            code: labels.iter().position(|label| label == "code"),
        },
    }
}

/// 切出文档头与正文：librime 读到独占一行的 `...` 为止当头部。没有 `...` 时整份当
/// 正文 (宽容处理没有文档头的散表，等价于默认列序)。
fn split_yaml_document(text: &str) -> (&str, &str) {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if line.trim() == "..." {
            return (&text[..offset], &text[offset + line.len()..]);
        }
        offset += line.len();
    }
    ("", text)
}

/// 读入并解析一份 `*.dict.yaml`：文档头取字段，正文按该文件自己声明的列位
/// 解析 (librime 对每个文件单独取列定义)。
fn read_yaml_dict_file(path: &Path) -> Result<(DictHeader, Vec<CodeEntry>)> {
    let raw = fs::read(path).with_context(|| format!("读取码表失败: {}", path.display()))?;
    let text = decode_text(&raw);
    let (header_text, body) = split_yaml_document(&text);
    let header = parse_dict_header(header_text);
    let entries = parse_dict_body(body, &dict_columns(&header));
    Ok((header, entries))
}

/// 解析文档头里关心的三个字段。手写行解析：真实码表的头部只有顶层标量与
/// 块级 / 行内列表，剥掉引号与行尾注释即可，不值得引入 yaml 依赖。
fn parse_dict_header(header: &str) -> DictHeader {
    let mut out = DictHeader::default();
    // 正在收集块级列表项的键 (`import_tables:` / `columns:` 下层的 `- x`)。
    let mut open_list: Option<&'static str> = None;
    for raw in header.lines() {
        let line = raw.trim_end();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed == "---" {
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            if let (Some(key), Some(item)) = (open_list, trimmed.strip_prefix("- ")) {
                let item = unquote(strip_yaml_comment(item).trim());
                if item.is_empty() {
                    continue;
                }
                match key {
                    "import_tables" => out.import_tables.push(item),
                    "columns" => out.columns.get_or_insert_with(Vec::new).push(item),
                    _ => {}
                }
            }
            continue;
        }
        open_list = None;
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = strip_yaml_comment(value.trim());
        match key.trim() {
            "name" => out.name = Some(unquote(value)),
            "import_tables" | "columns" => {
                if value.starts_with('[') && value.ends_with(']') {
                    let items: Vec<String> = value[1..value.len() - 1]
                        .split(',')
                        .map(|item| unquote(item.trim()))
                        .filter(|item| !item.is_empty())
                        .collect();
                    if key == "import_tables" {
                        out.import_tables = items;
                    } else {
                        out.columns = Some(items);
                    }
                } else if value.is_empty() {
                    // 块级列表在后续 `- ` 行里给出。
                    open_list = Some(if key == "import_tables" {
                        "import_tables"
                    } else {
                        "columns"
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// 解析码表正文 (librime entry_collector 的规则)：行按 Tab 分列，列位由
/// `columns` 决定；空行与 `#` 注释行跳过 (`# no comment` 之后不再当注释)；
/// 缺 text 列声明的整份作废；没有编码的行收录不了 —— 跟打器没有 librime
/// 那套按规则自动注音的 encoder，这类行只能跳过。权重列不解析 (提示按
/// 编码长度排序，用不上)。
fn parse_dict_body(body: &str, columns: &DictColumns) -> Vec<CodeEntry> {
    let Some(text_col) = columns.text else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut enable_comment = true;
    for raw in body.lines() {
        let line = raw.trim_end();
        if line.is_empty() {
            continue;
        }
        if enable_comment && line.starts_with('#') {
            if line == "# no comment" {
                enable_comment = false;
            }
            continue;
        }
        let row: Vec<&str> = line.split('\t').collect();
        let Some(text) = row
            .get(text_col)
            .map(|f| f.trim())
            .filter(|f| !f.is_empty())
        else {
            continue;
        };
        let Some(code) = columns
            .code
            .and_then(|col| row.get(col))
            .map(|f| f.trim())
            .filter(|f| !f.is_empty())
        else {
            continue;
        };
        out.push(CodeEntry {
            code: code.into(),
            text: text.into(),
        });
    }
    out
}

/// 去掉 yaml 行内注释：`#` 在行首或空白之后才起注释作用
/// (真实码表里形如 `- cn_dicts/8105     # 字表`)。
///
/// `pub(crate)`：`config` 的码表自动探测要读小狼毫的方案配置，用的是同一套
/// 手写 YAML 剥壳 (见 [`crate::config`])。
pub(crate) fn strip_yaml_comment(value: &str) -> &str {
    match value.find('#') {
        Some(i) if i == 0 || value[..i].ends_with(char::is_whitespace) => value[..i].trim_end(),
        _ => value,
    }
}

/// 剥掉成对的单 / 双引号。
pub(crate) fn unquote(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        value[1..value.len() - 1].to_string()
    } else {
        value.to_string()
    }
}

fn is_yaml(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml"))
}

/// 展示用的码表名：文件名去扩展名，`*.dict.yaml` 再去掉 `.dict`。
fn file_stem_name(path: &Path) -> String {
    path.file_stem()
        .map(|s| {
            let s = s.to_string_lossy().to_string();
            s.strip_suffix(".dict").map(str::to_string).unwrap_or(s)
        })
        .unwrap_or_else(|| "code_table".to_string())
}

/// 解析形如 `code<TAB>text[<TAB>weight]` 的正文。
///
/// 分隔符优先级：先按首个 Tab / 逗号切成两列 (文字里允许有空格)，两者都没有时
/// 才退回按空白切一次，余下整段仍算文字 —— 否则「aaad<TAB>工 期」这种含空格的
/// 词组会被空格切碎，只剩第一个字。
pub fn parse_plain_table(text: &str) -> Vec<CodeEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with("---") || line.starts_with("...") {
            continue;
        }
        let (code, word) = match line.split_once(['\t', ',']) {
            Some((code, word)) => (code.trim(), word.trim()),
            None => match line.split_once(char::is_whitespace) {
                Some((code, rest)) => (code.trim(), rest.trim()),
                None => continue,
            },
        };
        if code.is_empty() || word.is_empty() || code.chars().any(char::is_whitespace) {
            continue;
        }
        out.push(CodeEntry {
            code: code.into(),
            text: word.into(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "---\nname: demo\ncolumns:\n  - code\n  - text\n...\n\na\t工\naa\t式\naaa\t工\naaaa\t工\naaad\t工期\nadwe\t期\n";

    /// 三种 BOM：UTF-8 直读，UTF-16 LE / BE 按 16 位单元组装。
    #[test]
    fn decode_text_handles_utf8_and_utf16_boms() {
        assert_eq!(decode_text(&[0xEF, 0xBB, 0xBF, 0xE5, 0xB7, 0xA5]), "工");

        let mut le = vec![0xFF, 0xFE];
        for unit in "工期".encode_utf16() {
            le.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode_text(&le), "工期");

        let mut be = vec![0xFE, 0xFF];
        for unit in "工期".encode_utf16() {
            be.extend_from_slice(&unit.to_be_bytes());
        }
        assert_eq!(decode_text(&be), "工期");
    }

    /// 没有 BOM 的 GBK 码表照旧能读 (UTF-8 解析失败后退回 GBK)。
    #[test]
    fn decode_text_falls_back_to_gbk() {
        let (gbk, _, had_errors) = encoding_rs::GBK.encode("工期");
        assert!(!had_errors);
        assert_eq!(decode_text(&gbk), "工期");
    }

    #[test]
    fn parses_rime_dict_yaml_header_and_body() {
        let entries = parse_rime_dict_yaml(SAMPLE);
        assert_eq!(entries.len(), 6);
        assert_eq!(entries[0].code.as_ref(), "a");
        assert_eq!(entries[0].text.as_ref(), "工");
    }

    #[test]
    fn yaml_columns_decide_field_order() {
        // 未声明 columns：librime 默认 text=0、code=1 (luna_pinyin 一系「字在前」)，
        // 第三列权重忽略。
        let entries = parse_rime_dict_yaml("---\nname: t\n...\n啊\ta\n爱\tai\t252181\n");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].text.as_ref(), "啊");
        assert_eq!(entries[0].code.as_ref(), "a");
        assert_eq!(entries[1].code.as_ref(), "ai");
        // 声明了 columns 就按声明的位置取 (wubi 一系「码在前」)。
        let entries =
            parse_rime_dict_yaml("---\nname: t\ncolumns:\n  - code\n  - text\n...\na\t工\n");
        assert_eq!(entries[0].code.as_ref(), "a");
        assert_eq!(entries[0].text.as_ref(), "工");
    }

    #[test]
    fn body_skips_comments_until_no_comment_marker() {
        // librime entry_collector：`#` 行是注释，`# no comment` 之后不再当注释。
        let entries = parse_rime_dict_yaml(
            "---\nname: t\ncolumns:\n  - code\n  - text\n...\n### 字表\na\t工\n# no comment\n# b\tB\n",
        );
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].code.as_ref(), "a");
        assert_eq!(entries[0].text.as_ref(), "工");
        // `# b\tB` 在标记之后按正文解析。
        assert_eq!(entries[1].code.as_ref(), "# b");
        assert_eq!(entries[1].text.as_ref(), "B");
    }

    /// 散表的文字列可以带空格：优先 Tab / 逗号切两列，不能按空格切碎词组。
    #[test]
    fn plain_table_keeps_spaces_inside_the_text_column() {
        let entries = parse_plain_table("aaad 工 期\nbbbb\t春 风\ncccc,恭 喜\n  # 注释\n");
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].code.as_ref(), "aaad");
        assert_eq!(entries[0].text.as_ref(), "工 期");
        assert_eq!(entries[1].text.as_ref(), "春 风");
        assert_eq!(entries[2].text.as_ref(), "恭 喜");
    }

    /// 散表按逗号分隔也要能解析，不只是 Tab 与空格。
    #[test]
    fn plain_table_accepts_comma_as_separator() {
        let entries = parse_plain_table("a,工\naa,式\n");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].code.as_ref(), "a");
        assert_eq!(entries[0].text.as_ref(), "工");
        assert_eq!(entries[1].code.as_ref(), "aa");
        assert_eq!(entries[1].text.as_ref(), "式");
    }

    /// `split_yaml_document` 只认独占一行的 `...`，正文里行首 `...` 不是文档结束符。
    #[test]
    fn yaml_doc_end_must_be_on_its_own_line() {
        // 独占一行的 `...` 是文档结束符。
        let (header, body) = split_yaml_document("---\nname: t\n...\na\t工\n");
        assert_eq!(header, "---\nname: t\n");
        assert_eq!(body, "a\t工\n");
        // 行首 `...` 后面还有内容就不是独占一行 —— 不该被当成文档结束符。
        let (header, body) = split_yaml_document("---\nname: t\n...\na\t工\n...ellipsis\nb\t式\n");
        assert_eq!(header, "---\nname: t\n");
        assert_eq!(
            body, "a\t工\n...ellipsis\nb\t式\n",
            "...ellipsis 不该截断正文"
        );
        // 没有独占一行的 `...` 时整份当正文。
        let (header, body) = split_yaml_document("---\nname: t\na\t工\n");
        assert_eq!(header, "");
        assert_eq!(body, "---\nname: t\na\t工\n");
    }

    /// `by_code` 去重后旁系索引 (`by_char` / `by_word`) 也要剪掉重复项，
    /// 否则 `codes_for_text` 等会吐重复编码。
    #[test]
    fn dedup_trims_side_indexes_too() {
        let dict = RimeDict::from_entries(
            "t".into(),
            PathBuf::from("t"),
            parse_rime_dict_yaml(
                "---\nname: t\ncolumns:\n  - code\n  - text\n...\na\t工\na\t工\naaad\t工期\naaad\t工期\n",
            ),
        )
        .expect("建表");
        // 同码同字去重后，「工」只有一条编码。
        assert_eq!(dict.codes_for_char('工'), vec!["a"]);
        // 「工期」也不该出现重复编码。
        let codes = dict.codes_for_text("工期");
        assert_eq!(codes, vec!["aaad"], "去重后不该吐重复编码");
    }

    #[test]
    fn indexes_chars_and_words() {
        let dict = RimeDict::from_entries(
            "demo".into(),
            PathBuf::from("demo"),
            parse_rime_dict_yaml(SAMPLE),
        )
        .expect("建表成功");
        assert_eq!(dict.shortest_code("工"), Some("a"));
        assert_eq!(dict.shortest_code("期"), Some("adwe"));
        assert_eq!(dict.shortest_code("工期"), Some("aaad"));
        assert_eq!(dict.code_hint("工").as_deref(), Some("a / aaa / aaaa"));
    }

    #[test]
    fn longest_word_at_takes_the_longest_match() {
        let yaml = "---\nname: t\ncolumns:\n  - code\n  - text\n...\nwq\t我们\ntrwu\t我们\npy\t社会\npyyy\t社会主义\n";
        let dict =
            RimeDict::from_entries("t".into(), PathBuf::from("t"), parse_rime_dict_yaml(yaml))
                .expect("建表成功");
        let target: Vec<char> = "我们社会主义".chars().collect();
        // 从最长往回试：4 字没有就试 3 字，最后命中 2 字的「我们」。
        assert_eq!(
            dict.longest_word_at(&target, 0),
            Some((
                "我们".to_string(),
                vec!["wq".to_string(), "trwu".to_string()]
            ))
        );
        assert_eq!(
            dict.longest_word_at(&target, 2),
            Some(("社会主义".to_string(), vec!["pyyy".to_string()]))
        );
        // 「会主」不在码表里，没有任何词命中时交给调用方退回单字。
        assert_eq!(dict.longest_word_at(&target, 3), None);
    }

    #[test]
    fn unit_at_respects_mode_and_falls_back() {
        let dict = RimeDict::from_entries(
            "demo".into(),
            PathBuf::from("demo"),
            parse_rime_dict_yaml(SAMPLE),
        )
        .expect("建表成功");
        let target: Vec<char> = "工期".chars().collect();
        // 最长模式取词，最短模式取字；两者都给配套的编码。
        assert_eq!(
            dict.unit_at(&target, 0, true),
            Some(("工期".to_string(), vec!["aaad".to_string()]))
        );
        assert_eq!(
            dict.unit_at(&target, 0, false),
            Some((
                "工".to_string(),
                vec!["a".to_string(), "aaa".to_string(), "aaaa".to_string()]
            ))
        );
        // 单字不在码表里、但它开头的词在，最短模式也退回那个词 (文字与编码永远配套)。
        let target: Vec<char> = "期工".chars().collect();
        assert_eq!(
            dict.unit_at(&target, 0, false),
            Some(("期".to_string(), vec!["adwe".to_string()]))
        );
    }

    /// 在 `target` 下造一套临时码表 (沙箱里 %TEMP% 不保证可写，包根的 target
    /// 一定可写)；同名目录先清空，保证每次从零开始。
    fn make_dict_dir(name: &str) -> PathBuf {
        let dir = Path::new("target").join("test-dicts").join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("建临时码表目录");
        dir
    }

    fn write_file(dir: &Path, name: &str, content: &str) -> PathBuf {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().expect("有父目录")).expect("建子目录");
        fs::write(&path, content).expect("写临时码表");
        path
    }

    /// 主表声明 `[code, text]`；extra_b 不声明列序 (默认「字在前」) 且自己
    /// 也引用了一张 nested，用来验证默认列序与「引用不递归」。
    #[test]
    fn imports_are_collected_in_declared_order() {
        let dir = make_dict_dir("imports_order");
        let main = write_file(
            &dir,
            "main.dict.yaml",
            "---\nname: main\ncolumns:\n  - code\n  - text\nimport_tables:\n  - extra_a\n  - sub/extra_b\n...\n\nm1\t主一\nshared\t主表版\n",
        );
        write_file(
            &dir,
            "extra_a.dict.yaml",
            "---\nname: extra_a\ncolumns:\n  - code\n  - text\n...\n\na1\t甲一\nshared\t被引版\n",
        );
        // 文件名可带子目录 (rime_frost 的 `cn_dicts/8105` 就是这样)。
        write_file(
            &dir,
            "sub/extra_b.dict.yaml",
            "---\nname: extra_b\nimport_tables:\n  - nested\n...\n\n乙一\tb1\n",
        );
        write_file(
            &dir,
            "sub/nested.dict.yaml",
            "---\nname: nested\n...\n\n嵌一\tn1\n",
        );

        let dict = RimeDict::load(&main).expect("加载");
        assert_eq!(dict.lookup("m1"), ["主一"]);
        assert_eq!(dict.lookup("a1"), ["甲一"]);
        // extra_b 没声明 columns，按默认列序「字在前」解析。
        assert_eq!(dict.lookup("b1"), ["乙一"]);
        // 同码不同字都保留，主表先收、排在前头 (librime 里也是全部共存)。
        assert_eq!(dict.lookup("shared"), ["主表版", "被引版"]);
        // 被引用码表自己的 import_tables 不展开 (librime 只收一层)。
        assert!(dict.lookup("n1").is_empty());
    }

    #[test]
    fn missing_import_fails_the_whole_load() {
        let dir = make_dict_dir("imports_missing");
        let main = write_file(
            &dir,
            "main.dict.yaml",
            "---\nname: main\ncolumns:\n  - code\n  - text\nimport_tables:\n  - gone\n...\n\nm1\t主一\n",
        );
        let err = match RimeDict::load(&main) {
            Err(err) => err,
            Ok(_) => panic!("引用的码表缺失要报错"),
        };
        assert!(
            err.to_string().contains("gone"),
            "报错里要点名缺失的码表：{err}"
        );
    }

    /// 恶意引用名不能拼出码表目录之外：绝对路径、盘符、`..` 与 UNC 前缀一律拒绝。
    #[test]
    fn imports_outside_the_dict_directory_are_rejected() {
        let dir = make_dict_dir("imports_escape");
        for table in ["\\evil", "/evil", "\\\\srv\\share\\x", "..\\x", "a:b"] {
            let main = write_file(
                &dir,
                "main.dict.yaml",
                &format!(
                    "---\nname: main\ncolumns:\n  - code\n  - text\nimport_tables:\n  - {table}\n...\n\nm1\t主一\n"
                ),
            );
            let err = match RimeDict::load(&main) {
                Err(err) => err,
                Ok(_) => panic!("{table:?} 应当被拒绝"),
            };
            assert!(
                err.to_string().contains("非法"),
                "{table:?} 的报错要点明非法：{err}"
            );
        }
    }

    #[test]
    fn self_import_is_skipped() {
        let dir = make_dict_dir("imports_self");
        let main = write_file(
            &dir,
            "main.dict.yaml",
            "---\nname: main\ncolumns:\n  - code\n  - text\nimport_tables:\n  - main\n...\n\nm1\t主一\n",
        );
        let dict = RimeDict::load(&main).expect("引用自己要跳过而不是报错");
        assert_eq!(dict.lookup("m1"), ["主一"]);
    }

    /// 本机真实码表的加载冒烟测试 (默认忽略，需 `--ignored` 才跑)。
    ///
    /// 用 `ITYPER_TEST_DICT` 指定码表，否则读 `%APPDATA%\Rime\wubi_large.dict.yaml`。
    #[test]
    #[ignore = "需要本机存在 Rime 码表"]
    fn loads_real_wubi_dict() {
        let path = std::env::var("ITYPER_TEST_DICT").unwrap_or_else(|_| {
            format!(
                "{}\\Rime\\wubi_large.dict.yaml",
                std::env::var("APPDATA").unwrap_or_default()
            )
        });
        if !Path::new(&path).is_file() {
            eprintln!("跳过：找不到 {path}");
            return;
        }
        let started = std::time::Instant::now();
        let dict = RimeDict::load(&path).expect("加载码表");
        let elapsed = started.elapsed();
        let stats = dict.stats();
        println!(
            "加载 {path}\n  用时 {:?}，{} 条编码，{} 个单字，{} 个词组，最长 {} 码",
            elapsed, stats.entries, stats.chars, stats.words, stats.max_code_len
        );
        assert!(stats.entries > 50_000, "条目数偏少：{}", stats.entries);
        assert_eq!(dict.shortest_code("的"), Some("r"));
        assert_eq!(dict.shortest_code("工"), Some("a"));
        assert_eq!(dict.shortest_code("期"), Some("adwe"));
    }

    /// 用 `import_tables` 拆分文件的大码表走一遍真实引用链 (默认忽略)。
    ///
    /// 默认读 `%APPDATA%\Rime\rime_frost.dict.yaml` (它引用 `cn_dicts/*` 一族)，
    /// 可用 `ITYPER_TEST_IMPORT_DICT` 指定别的入口。
    #[test]
    #[ignore = "需要本机存在带引用链的 Rime 码表"]
    fn loads_real_dict_with_imports() {
        let path = std::env::var("ITYPER_TEST_IMPORT_DICT").unwrap_or_else(|_| {
            format!(
                "{}\\Rime\\rime_frost.dict.yaml",
                std::env::var("APPDATA").unwrap_or_default()
            )
        });
        if !Path::new(&path).is_file() {
            eprintln!("跳过：找不到 {path}");
            return;
        }
        let started = std::time::Instant::now();
        let dict = RimeDict::load(&path).expect("加载码表");
        let elapsed = started.elapsed();
        let stats = dict.stats();
        println!(
            "加载 {path}\n  用时 {:?}，{} 条编码，{} 个单字，{} 个词组，最长 {} 码",
            elapsed, stats.entries, stats.chars, stats.words, stats.max_code_len
        );
        // rime_frost 本体几乎没有条目，规模全来自被引用的 cn_dicts/*。
        assert!(stats.entries > 50_000, "条目数偏少：{}", stats.entries);
        assert!(
            !dict.codes_for_char('的').is_empty(),
            "被引用码表里的字查不到"
        );
    }
}
