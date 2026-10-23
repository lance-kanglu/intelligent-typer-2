//! 码表分析：码长分布、某一码长下词条的字形分类、以及按字数上限机械拼合练习文章。
//!
//! 全部是纯逻辑 (只吃 [`RimeDict`] 与字符串)，不碰 gpui —— 界面只把这里的结果画
//! 出来、把按钮接到这里，所以这套口径能用普通单元测试钉住。
//!
//! 统计口径是**去重后的词条**：同一个编码下的同一个词只算一条 (与 [`RimeDict`]
//! 的索引一致)。因此各档相加可能小于状态栏那个「N 条」—— 后者数的是文件里的
//! 原始记录数，被引用码表与主码表里的重复条目都算在内。

use super::dict::RimeDict;

/// 词条的字形分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryShape {
    /// 一个纯汉字 / 假名 / 谚文字。
    Single,
    /// 两个这样的字。
    Double,
    /// 三个及以上这样的字。
    Long,
    /// 含汉字 / 假名 / 谚文之外的字符 (拉丁字母、数字、标点……)。
    NonHan,
}

impl EntryShape {
    /// 分类顺序，界面按它排列：三个纯汉字段在上，非汉字单独在下。
    pub const ALL: [EntryShape; 4] = [
        EntryShape::Single,
        EntryShape::Double,
        EntryShape::Long,
        EntryShape::NonHan,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EntryShape::Single => "单字",
            EntryShape::Double => "双字",
            EntryShape::Long => "三字及以上",
            EntryShape::NonHan => "非汉字",
        }
    }
}

/// 这个字符算不算「纯汉字」里的字：汉字、假名与谚文都算。
///
/// 与 `dict::is_cjk_or_common` 是两回事 —— 那个只管汉字，用来决定词组要不要进
/// 最大匹配索引；这里还要收假名与谚文，只服务于「码表分析」的分类。
pub fn is_han_kana_hangul(ch: char) -> bool {
    matches!(
        ch as u32,
        // 汉字：基本区、扩展 A、兼容区、扩展 B 及以后。
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F
        // 假名：平假名、片假名、片假名语音扩展。
            | 0x3040..=0x30FF | 0x31F0..=0x31FF
        // 谚文：字母、兼容字母、音节、字母扩展 A / B。
            | 0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7A3
            | 0xD7B0..=0xD7FF
    )
}

/// 词条的字形分类：全部字符都是汉字 / 假名 / 谚文时按字数分 1、2、3+，
/// 混进别的字符 (或空词条) 一律算非汉字。
pub fn entry_shape(text: &str) -> EntryShape {
    let count = text.chars().count();
    if count == 0 || !text.chars().all(is_han_kana_hangul) {
        return EntryShape::NonHan;
    }
    match count {
        1 => EntryShape::Single,
        2 => EntryShape::Double,
        _ => EntryShape::Long,
    }
}

/// 正好是这个码长的词条里，属于某一类的全部词条。
///
/// 顺序固定为「编码字典序，同码按录入顺序」，所以同样的码表每次生成的结果一致。
pub fn entries_of(dict: &RimeDict, code_len: usize, shape: EntryShape) -> Vec<String> {
    let mut out = Vec::new();
    for code in codes_of_len(dict, code_len) {
        for text in dict.lookup(code) {
            if entry_shape(text) == shape {
                out.push(text.to_string());
            }
        }
    }
    out
}

/// 正好是这么多码的全部编码，按字典序 —— 顺序固定，生成的文章才可复现。
fn codes_of_len(dict: &RimeDict, code_len: usize) -> Vec<&str> {
    let mut codes: Vec<&str> = dict
        .codes()
        .filter(|code| code.chars().count() == code_len)
        .collect();
    codes.sort_unstable();
    codes
}

/// 这一类词条拼成文章时，词条之间的分隔符 (见 [`pack_articles`])。
///
/// 双字与三字及以上是**词**，一条接一条地贴在一起会粘成一个长句、看不出词界，
/// 所以之间加一个英文空格；单字本身就是一个个独立的字，非汉字混着字母数字标点、
/// 空格只会把原本的片段切断，这两类照旧直接相接。
pub fn entry_separator(shape: EntryShape) -> &'static str {
    match shape {
        EntryShape::Single | EntryShape::NonHan => "",
        EntryShape::Double | EntryShape::Long => " ",
    }
}

/// 把词条机械拼成练习文章：按给定顺序一条接一条地拼，条与条之间放 `separator`
/// (见 [`entry_separator`]；`""` 就是直接相接)。
///
/// `limit` 是每篇的字数上限：`0` 表示不限 (全部拼成一篇)；否则每篇尽量装到不超过
/// `limit` 个字 (分隔符也算字数，生成出来的文章里它确实占了一个字)，装满就起下一篇，
/// 直到把所有词条都用完。单条自己就超过上限的词条独占一篇 —— 词条不能再切，切开
/// 就不是这个词了。
///
/// 分隔符只放在**同一篇之内**的两条之间：篇首、篇尾都不留，所以拼出来的文章不会
/// 以空格开头或结尾。
pub fn pack_articles(entries: &[String], limit: usize, separator: &str) -> Vec<String> {
    let sep_len = separator.chars().count();
    let mut articles: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut used = 0usize;
    for entry in entries {
        let len = entry.chars().count();
        // 这一条要占的位：不是第一篇第一条时还要算上中间那个分隔符。
        let extra = if used > 0 { sep_len + len } else { len };
        if limit > 0 && used > 0 && used + extra > limit {
            articles.push(std::mem::take(&mut current));
            used = 0;
        }
        if used > 0 {
            current.push_str(separator);
            used += sep_len;
        }
        current.push_str(entry);
        used += len;
    }
    if !current.is_empty() {
        articles.push(current);
    }
    articles
}

/// 码表情况：单码到九码各多少条，第十格是「其他」(十码及以上)。
///
/// 「其他」单独一档是因为界面上只列单码到九码；词条仍按去重后的口径统计。
pub fn code_len_buckets(dict: &RimeDict) -> [usize; 10] {
    let mut counts = [0usize; 10];
    for (code, entries) in dict.code_counts() {
        let len = code.chars().count();
        let slot = if (1..=9).contains(&len) { len - 1 } else { 9 };
        counts[slot] += entries;
    }
    counts
}

/// 码表情况里每一档的名字。
pub fn bucket_label(slot: usize) -> &'static str {
    const LABELS: [&str; 10] = [
        "单码", "双码", "三码", "四码", "五码", "六码", "七码", "八码", "九码", "其他",
    ];
    LABELS[slot.min(9)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rime::dict::parse_rime_dict_yaml;

    fn dict_of(rows: &[(&str, &str)]) -> RimeDict {
        let mut body = String::from(
            "---
name: t
columns:
  - code
  - text
...
",
        );
        for (code, text) in rows {
            body.push_str(&format!(
                "{code}	{text}
"
            ));
        }
        RimeDict::from_entries(
            "t".into(),
            std::path::PathBuf::from("t"),
            parse_rime_dict_yaml(&body),
        )
        .expect("建表成功")
    }

    #[test]
    fn buckets_cover_single_through_nine_and_lump_the_rest() {
        let dict = dict_of(&[
            ("a", "工"),
            ("ab", "工期"),
            ("abc", "共产党"),
            ("abcd", "共产党宣言"),
            ("abcdefghij", "长"),
            ("abcdefghijk", "长"),
        ]);
        let buckets = code_len_buckets(&dict);
        assert_eq!(buckets[0], 1);
        assert_eq!(buckets[1], 1);
        assert_eq!(buckets[2], 1);
        assert_eq!(buckets[3], 1);
        assert_eq!(buckets[9], 2, "十码及以上并入「其他」");
        assert_eq!(buckets.iter().sum::<usize>(), 6);
        assert_eq!(bucket_label(0), "单码");
        assert_eq!(bucket_label(9), "其他");
    }

    #[test]
    fn entry_shape_tells_han_kana_hangul_from_the_rest() {
        assert_eq!(entry_shape("工"), EntryShape::Single);
        assert_eq!(entry_shape("工期"), EntryShape::Double);
        assert_eq!(entry_shape("共产党"), EntryShape::Long);
        assert_eq!(entry_shape("あ"), EntryShape::Single);
        assert_eq!(entry_shape("ア"), EntryShape::Single);
        assert_eq!(entry_shape("あい"), EntryShape::Double);
        assert_eq!(entry_shape("한"), EntryShape::Single);
        assert_eq!(entry_shape("한글"), EntryShape::Double);
        assert_eq!(entry_shape("工a"), EntryShape::NonHan);
        assert_eq!(entry_shape("abc"), EntryShape::NonHan);
        assert_eq!(entry_shape("123"), EntryShape::NonHan);
        assert_eq!(entry_shape("工期!"), EntryShape::NonHan);
        assert_eq!(entry_shape(""), EntryShape::NonHan);
    }

    /// 定码分析只看正好这么多码，四类各归各的；取词条与计数是同一套口径。
    #[test]
    fn pack_articles_covers_every_entry_within_the_limit() {
        let entries: Vec<String> = ["工期", "工", "共产党", "工期长", "乙"]
            .iter()
            .map(|s| s.to_string())
            .collect();

        // 不限 (0)：一篇拼完，不加分隔就是连成一串。
        assert_eq!(pack_articles(&entries, 0, ""), vec!["工期工共产党工期长乙"]);

        // 上限 4 个字 (不分隔)：装满就换下一篇，拼起来仍是全部词条、顺序不变。
        let packed = pack_articles(&entries, 4, "");
        assert_eq!(packed, vec!["工期工", "共产党", "工期长乙"]);
        assert!(packed.iter().all(|a| a.chars().count() <= 4));
        assert_eq!(packed.concat(), "工期工共产党工期长乙");

        // 加了分隔符之后，那个空格也算字数，分篇的切点随之变化；
        // 篇首篇尾都不留分隔符。
        let spaced = pack_articles(&entries, 4, " ");
        assert_eq!(spaced, vec!["工期 工", "共产党", "工期长", "乙"]);
        assert!(spaced.iter().all(|a| a.chars().count() <= 4));
        assert!(
            spaced
                .iter()
                .all(|a| !a.starts_with(' ') && !a.ends_with(' ')),
            "分隔符只在词条之间：{spaced:?}"
        );

        // 上限比任何一条都小：单条独占一篇，不切开。
        assert_eq!(
            pack_articles(&["共产党".to_string(), "工".to_string()], 2, ""),
            vec!["共产党", "工"]
        );

        // 空词条表不产出空文章。
        assert!(pack_articles(&[], 0, "").is_empty());
    }

    /// 分隔符按分类给：双字与三字及以上是词，之间加一个英文空格；
    /// 单字与非汉字照旧直接相接。
    #[test]
    fn only_multi_char_han_entries_get_a_space_between_them() {
        assert_eq!(entry_separator(EntryShape::Single), "");
        assert_eq!(entry_separator(EntryShape::NonHan), "");
        assert_eq!(entry_separator(EntryShape::Double), " ");
        assert_eq!(entry_separator(EntryShape::Long), " ");

        let words: Vec<String> = ["工期", "工期长", "共产党"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            pack_articles(&words, 0, entry_separator(EntryShape::Double)),
            vec!["工期 工期长 共产党"]
        );
        assert_eq!(
            pack_articles(&words, 0, entry_separator(EntryShape::Single)),
            vec!["工期工期长共产党"]
        );
    }

    /// 拼出来的文章里那些分隔空格也算字数 —— 文章卡片与打字页信息栏
    /// (`session.target.len()`) 数的是同一个数：双字 / 三字及以上差的就是它们。
    #[test]
    fn packed_articles_count_the_separator_spaces() {
        let words: Vec<String> = ["工期", "工期长", "共产党"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let packed = pack_articles(&words, 0, entry_separator(EntryShape::Double));
        let article = crate::article::Article::new(
            "t",
            packed[0].clone(),
            crate::article::ArticleSource::Dict,
        );
        assert_eq!(article.char_count(), 10, "2 + 空格 + 3 + 空格 + 3");

        // 单字没有分隔符，两边本来就一样。
        let chars: Vec<String> = ["工", "期", "共"].iter().map(|s| s.to_string()).collect();
        let packed = pack_articles(&chars, 0, entry_separator(EntryShape::Single));
        let article = crate::article::Article::new(
            "t",
            packed[0].clone(),
            crate::article::ArticleSource::Dict,
        );
        assert_eq!(article.char_count(), 3);
    }
}
