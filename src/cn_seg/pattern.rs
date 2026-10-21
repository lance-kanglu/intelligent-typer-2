//! 特殊模式识别：日期、时间、小数与百分数、英数混合、英文单词、整数。
//!
//! 移植自 [davideuler/rust-cn-seg](https://github.com/davideuler/rust-cn-seg) 的
//! `src/segmenter/pattern.rs` (MIT)。上游用的是六条正则，按优先级依次扫全文、
//! 已被前面模式占用的字节不再匹配，最后按下标排序；本模块用同样的顺序、同样的
//! 抢占规则做**手写扫描** (见 [`MATCHERS`])，为的是不为此引入 `regex` 依赖。
//! 上游还给了每个片段一个 `TokenKind` (日期 / 英文 / 数字……)，这里没有任何地方
//! 读它，故删掉 —— 顺序本身就是优先级。

/// 匹配器：从 `bytes[i]` 开始试匹配，成功返回结束位置 (字节下标，不含)。
type Matcher = fn(&[u8], usize) -> Option<usize>;

/// 六条模式，**顺序即优先级** (与上游那六条正则一一对应)：
/// `\d{2,4}年\d{1,2}月\d{1,2}[日号]?`、`\d{1,2}:\d{2}(:\d{2})?`、
/// `\d+\.\d+%?|\d+%`、`[A-Za-z]+\d+[A-Za-z]*|[A-Za-z]*\d+[A-Za-z]+`、
/// `[A-Za-z][A-Za-z'\-]*[A-Za-z]|[A-Za-z]`、`\d+`。
const MATCHERS: &[Matcher] = &[
    date_at,
    time_at,
    decimal_or_percent_at,
    mixed_alnum_at,
    english_at,
    integer_at,
];

/// 一段文本切出来的片段。
pub enum Chunk {
    /// 特殊模式：整段原样当做一个词。
    Pattern(String),
    /// 其余文本，交给中文分词。
    Chinese(String),
}

/// 按特殊模式切段：模式命中的部分整段留下，剩下的原样交给分词器。
pub fn split_into_chunks(text: &str) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut pos = 0;
    for (start, end) in find_patterns(text) {
        if pos < start {
            chunks.push(Chunk::Chinese(text[pos..start].to_string()));
        }
        chunks.push(Chunk::Pattern(text[start..end].to_string()));
        pos = end;
    }
    if pos < text.len() {
        chunks.push(Chunk::Chinese(text[pos..].to_string()));
    }
    chunks
}

/// 找出全部模式命中的字节区间，按下标升序。
///
/// 优先级高的模式先扫，扫过的字节记下来；后面的模式只在**完全没被占用**的
/// 区间上生效 (与上游 `find_patterns` 的 `covered` 数组同一套规则)。
fn find_patterns(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut covered = vec![false; bytes.len()];
    let mut found: Vec<(usize, usize)> = Vec::new();

    for matcher in MATCHERS {
        let mut i = 0;
        while i < bytes.len() {
            match matcher(bytes, i) {
                Some(end) if end > i => {
                    if !covered[i..end].iter().any(|taken| *taken) {
                        covered[i..end].fill(true);
                        found.push((i, end));
                    }
                    i = end;
                }
                _ => i += 1,
            }
        }
    }
    found.sort_by_key(|(start, _)| *start);
    found
}

/// `\d{2,4}年\d{1,2}月\d{1,2}[日号]?`
fn date_at(b: &[u8], i: usize) -> Option<usize> {
    let j = digits(b, i, 2, 4)?;
    let j = lit(b, j, "年")?;
    let j = digits(b, j, 1, 2)?;
    let j = lit(b, j, "月")?;
    let j = digits(b, j, 1, 2)?;
    // 「日」与「号」都可省。
    Some(lit(b, j, "日").or_else(|| lit(b, j, "号")).unwrap_or(j))
}

/// `\d{1,2}:\d{2}(:\d{2})?`
fn time_at(b: &[u8], i: usize) -> Option<usize> {
    let j = digits(b, i, 1, 2)?;
    let j = lit(b, j, ":")?;
    let j = digits(b, j, 2, 2)?;
    // 秒可省。
    Some(lit(b, j, ":").and_then(|k| digits(b, k, 2, 2)).unwrap_or(j))
}

/// `\d+\.\d+%?|\d+%`
fn decimal_or_percent_at(b: &[u8], i: usize) -> Option<usize> {
    if let Some(j) = digits(b, i, 1, usize::MAX)
        && let Some(k) = lit(b, j, ".")
        && let Some(k) = digits(b, k, 1, usize::MAX)
    {
        return Some(lit(b, k, "%").unwrap_or(k));
    }
    let j = digits(b, i, 1, usize::MAX)?;
    lit(b, j, "%")
}

/// `[A-Za-z]+\d+[A-Za-z]*|[A-Za-z]*\d+[A-Za-z]+`
fn mixed_alnum_at(b: &[u8], i: usize) -> Option<usize> {
    // 字母开头：字母 + 数字 + 可省的字母 (`iPhone16`、`MP4`)。
    if let Some(j) = letters(b, i, 1, usize::MAX)
        && let Some(k) = digits(b, j, 1, usize::MAX)
    {
        return Some(letters(b, k, 0, usize::MAX).unwrap_or(k));
    }
    // 数字开头：可省的字母 + 数字 + 字母 (`4G`、`5G`)。
    let j = digits(b, i, 1, usize::MAX)?;
    letters(b, j, 1, usize::MAX)
}

/// `[A-Za-z][A-Za-z'\-]*[A-Za-z]|[A-Za-z]`
fn english_at(b: &[u8], i: usize) -> Option<usize> {
    if !b.get(i).is_some_and(u8::is_ascii_alphabetic) {
        return None;
    }
    // 先贪心吃字母、撇号与连字符，再把结尾不是字母的收回来 ——
    // 相当于 `[A-Za-z][A-Za-z'-]*[A-Za-z]` 的回溯 (`don't` 整段留、`abc-` 只留 `abc`)。
    let mut end = i + 1;
    while b
        .get(end)
        .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'\'' || *c == b'-')
    {
        end += 1;
    }
    while end > i + 1 && !b[end - 1].is_ascii_alphabetic() {
        end -= 1;
    }
    Some(end)
}

/// `\d+`
fn integer_at(b: &[u8], i: usize) -> Option<usize> {
    digits(b, i, 1, usize::MAX)
}

/// 从 `i` 起吃掉数字，个数落在 `min..=max` 之间才算命中，返回结束位置。
fn digits(b: &[u8], i: usize, min: usize, max: usize) -> Option<usize> {
    run(b, i, min, max, u8::is_ascii_digit)
}

/// 同 [`digits`]，吃字母。
fn letters(b: &[u8], i: usize, min: usize, max: usize) -> Option<usize> {
    run(b, i, min, max, u8::is_ascii_alphabetic)
}

fn run(b: &[u8], i: usize, min: usize, max: usize, keep: fn(&u8) -> bool) -> Option<usize> {
    let mut end = i;
    while end < b.len() && end - i < max && keep(&b[end]) {
        end += 1;
    }
    (end - i >= min).then_some(end)
}

/// 在下标 `i` 处匹配一段字面量 (如「年」)，返回结束位置。
fn lit(b: &[u8], i: usize, s: &str) -> Option<usize> {
    b.get(i..)
        .is_some_and(|rest| rest.starts_with(s.as_bytes()))
        .then_some(i + s.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 固定模式的片段会被整段留下，剩下的文本原样给出。
    #[test]
    fn chunks_split_patterns_from_the_rest() {
        let chunks = split_into_chunks("价格是3.14元");
        let rendered: Vec<String> = chunks
            .into_iter()
            .map(|chunk| match chunk {
                Chunk::Pattern(token) => format!("[{token}]"),
                Chunk::Chinese(rest) => rest,
            })
            .collect();
        assert_eq!(rendered, vec!["价格是", "[3.14]", "元"]);
    }

    /// 六条模式各自的边界 (与上游那六条正则对齐)。
    #[test]
    fn each_pattern_matches_what_it_should() {
        let found = |text: &str| -> Vec<String> {
            find_patterns(text)
                .into_iter()
                .map(|(start, end)| text[start..end].to_string())
                .collect()
        };
        assert_eq!(found("2024年3月15日"), vec!["2024年3月15日"]);
        assert_eq!(found("24年3月15号"), vec!["24年3月15号"]);
        assert_eq!(found("12:30:00"), vec!["12:30:00"]);
        assert_eq!(found("12:30"), vec!["12:30"]);
        assert_eq!(found("3.14"), vec!["3.14"]);
        assert_eq!(found("15%"), vec!["15%"]);
        assert_eq!(found("iPhone16"), vec!["iPhone16"]);
        assert_eq!(found("4G"), vec!["4G"]);
        assert_eq!(found("don't"), vec!["don't"]);
        assert_eq!(found("abc-"), vec!["abc"]);
        assert_eq!(found("42"), vec!["42"]);
        assert_eq!(found("汉字"), Vec::<String>::new());
    }

    /// 优先级：日期压过数字，英数混合压过英文，先占的字节后面的模式不再抢。
    #[test]
    fn earlier_patterns_win_the_bytes() {
        let found = |text: &str| -> Vec<String> {
            find_patterns(text)
                .into_iter()
                .map(|(start, end)| text[start..end].to_string())
                .collect()
        };
        // 日期里的数字不再被「整数」重复匹配。
        assert_eq!(found("今天是2024年3月15日"), vec!["2024年3月15日"]);
        // 英数混合整段留，英文字母部分不再单独成段。
        assert_eq!(found("我用iPhone16"), vec!["iPhone16"]);
        // 连续的数字各成一段，互不重叠。
        assert_eq!(found("1 2"), vec!["1", "2"]);
    }

    /// 扫描只落在字符边界上，切出来的片段可以直接当字符串切片用。
    #[test]
    fn patterns_land_on_char_boundaries() {
        for text in ["汉字3.14汉字", "2024年3月15日汉字", "iPhone汉字4G汉字"] {
            for (start, end) in find_patterns(text) {
                assert!(
                    text.is_char_boundary(start),
                    "{text} 的 {start} 不是字符边界"
                );
                assert!(text.is_char_boundary(end), "{text} 的 {end} 不是字符边界");
            }
        }
    }
}
