//! 码表分析：码长分布、某一码长下词条的字形分类、以及按字数上限机械拼合练习文章。
//!
//! 全部是纯逻辑 (只吃 [`RimeDict`] 与字符串)，不碰 gpui —— 界面只把这里的结果画
//! 出来、把按钮接到这里，所以这套口径能用普通单元测试钉住。
//!
//! 统计口径是**去重后的词条**：同一个编码下的同一个词只算一条 (与 [`RimeDict`]
//! 的索引一致)。因此各档相加可能小于状态栏那个「N 条」—— 后者数的是文件里的
//! 原始记录数，被引用码表与主码表里的重复条目都算在内。

use super::dict::RimeDict;

/// 码长档位数：1 到 10 码各一档，最后一档是「11 码及以上」。
pub const CODE_LEN_SLOTS: usize = 11;

/// 码长分布：下标 `i` 是 `i + 1` 码的词条数，最后一档是 11 码及以上。
pub type CodeLenCounts = [usize; CODE_LEN_SLOTS];

/// 把实际码长归到**分布**的档位：1 到 10 码各自一档，11 码及以上都归最后一档。
///
/// 只服务于 [`code_len_counts`]；「定码分析」用的是一丝不差的码长 (见 [`analyse`])。
fn slot_of(code_len: usize) -> usize {
    code_len.clamp(1, CODE_LEN_SLOTS) - 1
}

/// 档位的名字：单码、双码、三码……十码、十一码及以上。
pub fn slot_label(slot: usize) -> &'static str {
    const LABELS: [&str; CODE_LEN_SLOTS] = [
        "单码",
        "双码",
        "三码",
        "四码",
        "五码",
        "六码",
        "七码",
        "八码",
        "九码",
        "十码",
        "十一码及以上",
    ];
    LABELS[slot.min(CODE_LEN_SLOTS - 1)]
}

/// 当前码表的码长分布。
pub fn code_len_counts(dict: &RimeDict) -> CodeLenCounts {
    let mut counts = [0usize; CODE_LEN_SLOTS];
    for code in dict.codes() {
        counts[slot_of(code.chars().count())] += dict.lookup(code).len();
    }
    counts
}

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

    /// 分类个数，用来开定长数组。
    pub const COUNT: usize = Self::ALL.len();

    /// 在 [`EntryShape::ALL`] 里的下标，也是计数组的下标。
    pub fn index(self) -> usize {
        match self {
            EntryShape::Single => 0,
            EntryShape::Double => 1,
            EntryShape::Long => 2,
            EntryShape::NonHan => 3,
        }
    }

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

/// 某一码长下的分析结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeLenReport {
    /// 分析的码长：**正好**这么多码，不与更长的码合并。
    pub code_len: usize,
    /// 各类词条数，下标是 [`EntryShape::index`]。
    pub counts: [usize; EntryShape::COUNT],
}

impl CodeLenReport {
    /// 某一类的词条数。
    pub fn count(&self, shape: EntryShape) -> usize {
        self.counts[shape.index()]
    }

    /// 这个码长下的词条总数 (各类之和)。
    pub fn total(&self) -> usize {
        self.counts.iter().sum()
    }
}

/// 报告里那个码长的名字：1 到 10 码沿用码长分布那一套 (单码、双码……十码)，
/// 10 码以上写不出汉字数词，就直接写「12 码」—— 与用户填进输入框的数字一致。
pub fn code_len_label(code_len: usize) -> String {
    if (1..CODE_LEN_SLOTS).contains(&code_len) {
        slot_label(code_len - 1).to_string()
    } else {
        format!("{code_len} 码")
    }
}

/// 数一数正好是这个码长的词条里，各类各有多少条。
///
/// 「定码分析」不设上限：填几就数几码，12 码只数 12 码，不会把更长的并进来。
pub fn analyse(dict: &RimeDict, code_len: usize) -> CodeLenReport {
    let mut counts = [0usize; EntryShape::COUNT];
    for code in codes_of_len(dict, code_len) {
        for text in dict.lookup(code) {
            counts[entry_shape(text).index()] += 1;
        }
    }
    CodeLenReport { code_len, counts }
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

/// 解析「生成」输入框里的字数上限：留空与 0 都按完整生成一篇处理 (即 `0`)，
/// 写了别的就按数字来；不是数字 (负数、小数、文字) 返回 `None`，由调用方提示。
pub fn parse_limit(text: &str) -> Option<usize> {
    let text = text.trim();
    if text.is_empty() {
        return Some(0);
    }
    text.parse::<usize>().ok()
}

/// 一篇生成文章的篇名：只有一篇时就是基础名，拼成多篇时在末尾加 (第几篇/共几篇)。
///
/// 括号里的序号按**「共几篇」的位数补前导 0**，斜线前后两截一样宽：(01/27)、
/// (001/200) —— 一列篇名排下来时数字对得齐。
pub fn article_title(base: &str, index: usize, count: usize) -> String {
    if count <= 1 {
        base.to_string()
    } else {
        let width = count.ilog10() as usize + 1;
        format!("{base} ({:0width$}/{count})", index + 1)
    }
}


/// 码表情况：单码到九码各多少条，第十格是「其他」(十码及以上)。
///
/// 「其他」单独一档是因为界面上只列单码到九码；词条仍按去重后的口径统计。
pub fn code_len_buckets(dict: &RimeDict) -> [usize; 10] {
    let mut counts = [0usize; 10];
    for code in dict.codes() {
        let len = code.chars().count();
        let slot = if (1..=9).contains(&len) { len - 1 } else { 9 };
        counts[slot] += dict.lookup(code).len();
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
    use std::path::PathBuf;

    /// 用 `编码 -> 文字` 的一串记录造一张小码表。
    fn dict_of(rows: &[(&str, &str)]) -> RimeDict {
        let mut body = String::from("---\nname: t\ncolumns:\n  - code\n  - text\n...\n");
        for (code, text) in rows {
            body.push_str(&format!("{code}\t{text}\n"));
        }
        RimeDict::from_entries("t".into(), PathBuf::from("t"), parse_rime_dict_yaml(&body))
            .expect("建表成功")
    }

    #[test]
    fn slot_labels_cover_one_to_ten_and_the_open_top_slot() {
        assert_eq!(slot_of(1), 0);
        assert_eq!(slot_of(10), 9);
        assert_eq!(slot_of(11), 10);
        assert_eq!(slot_of(30), 10, "更高的码长也归最后一档");
        assert_eq!(slot_label(slot_of(1)), "单码");
        assert_eq!(slot_label(slot_of(2)), "双码");
        assert_eq!(slot_label(slot_of(10)), "十码");
        assert_eq!(slot_label(slot_of(11)), "十一码及以上");
        assert_eq!(slot_label(99), "十一码及以上", "越界的档位收进最后一档");
    }

    /// 码长分布：1 到 10 码各一档，11 码及以上合成最后一档；同码同字只算一条。
    #[test]
    fn code_len_counts_fold_the_top_end_into_the_last_slot() {
        let dict = dict_of(&[
            ("a", "工"),
            ("a", "工"), // 同码同字，去重后只算一条
            ("a", "乙"),
            ("ab", "工期"),
            ("ab", "工"),  // 同码不同字，两条都算
            ("abc", "共产党"),
            ("abcdefghijk", "长"),
            ("abcdefghijkl", "长"),
        ]);
        let counts = code_len_counts(&dict);
        assert_eq!(counts[0], 2, "单码两条 (重复的那条去掉)");
        assert_eq!(counts[1], 2, "双码两条");
        assert_eq!(counts[2], 1, "三码一条");
        assert_eq!(counts[9], 0, "十码没有");
        assert_eq!(counts[10], 2, "11 码与 12 码合成「十一码及以上」一档");
        let total: usize = counts.iter().sum();
        assert_eq!(total, 7);
    }

    /// 字形分类：汉字、假名与谚文都算「纯汉字」这一边，混进别的字符算非汉字。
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
    fn analyse_counts_each_shape_of_one_code_length() {
        let dict = dict_of(&[
            ("ab", "工"),
            ("ac", "工a"),
            ("ad", "工期"),
            ("ae", "工期长"),
            ("af", "ABC"),
            ("abc", "工"), // 三码的，不该进双码这一档
        ]);
        let report = analyse(&dict, 2);
        assert_eq!(report.code_len, 2);
        assert_eq!(report.count(EntryShape::Single), 1);
        assert_eq!(report.count(EntryShape::Double), 1);
        assert_eq!(report.count(EntryShape::Long), 1);
        assert_eq!(report.count(EntryShape::NonHan), 2);
        assert_eq!(report.total(), 5);
        assert_eq!(
            entries_of(&dict, 2, EntryShape::NonHan),
            vec!["工a".to_string(), "ABC".to_string()],
            "按编码字典序，计数与取词条对得上"
        );
        assert_eq!(entries_of(&dict, 2, EntryShape::Long), vec!["工期长"]);
        assert_eq!(
            entries_of(&dict, 3, EntryShape::Single),
            vec!["工".to_string()],
            "三码那一档里也有一个单字"
        );
    }

    /// 「定码分析」不设上限也不合并档位：填 12 就数 12 码，不会把 11 码与 13 码并进来。
    #[test]
    fn analyse_counts_exactly_one_code_length() {
        let dict = dict_of(&[
            ("abcdefghijk", "工"),    // 11 码
            ("abcdefghijkl", "工期"), // 12 码
            ("abcdefghijklm", "abc"), // 13 码
        ]);
        let eleven = analyse(&dict, 11);
        assert_eq!(eleven.code_len, 11);
        assert_eq!(eleven.count(EntryShape::Single), 1);
        assert_eq!(eleven.total(), 1, "12 码起的不算进 11 码");

        let twelve = analyse(&dict, 12);
        assert_eq!(twelve.count(EntryShape::Double), 1);
        assert_eq!(twelve.total(), 1, "11 码与 13 码都不算进 12 码");
        assert_eq!(entries_of(&dict, 12, EntryShape::Double), vec!["工期"]);

        let thirteen = analyse(&dict, 13);
        assert_eq!(thirteen.count(EntryShape::NonHan), 1);
        // 码表里没有的码长就是 0 条，不是把更长的并进来。
        assert_eq!(analyse(&dict, 14).total(), 0);
    }

    /// 报告里的码长名沿用分布那一套；10 码以上写数字，与输入框里填的一样。
    #[test]
    fn report_labels_reuse_the_distribution_names() {
        assert_eq!(code_len_label(1), "单码");
        assert_eq!(code_len_label(2), "双码");
        assert_eq!(code_len_label(4), "四码");
        assert_eq!(code_len_label(10), "十码");
        assert_eq!(code_len_label(11), "11 码", "11 码是正好 11 码，不是「及以上」");
        assert_eq!(code_len_label(12), "12 码");
    }

    /// 拼合：顺序原样；上限内尽量装满，装不下就起下一篇，全部词条都要覆盖到；
    /// 单条超上限的独占一篇；分隔符只放同一篇内的两条之间。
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

    /// 字数上限：留空与 0 都是完整生成一篇，别的按数字来，不是数字返回 `None`。
    #[test]
    fn limit_parsing_treats_blank_as_complete_generation() {
        assert_eq!(parse_limit(""), Some(0));
        assert_eq!(parse_limit("   "), Some(0));
        assert_eq!(parse_limit(" 300 "), Some(300));
        assert_eq!(parse_limit("0"), Some(0));
        assert_eq!(parse_limit("abc"), None);
        assert_eq!(parse_limit("-1"), None);
        assert_eq!(parse_limit("1.5"), None);
    }

    /// 篇名：一篇就是基础名；多篇才带 (第几篇/共几篇)，序号按总数位数补前导 0。
    #[test]
    fn article_titles_only_number_the_multiple_pieces() {
        assert_eq!(article_title("四码单字词条", 0, 1), "四码单字词条");
        assert_eq!(article_title("四码单字词条", 0, 3), "四码单字词条 (1/3)");
        assert_eq!(article_title("四码单字词条", 2, 3), "四码单字词条 (3/3)");
        // 总数是两位数，序号也补成两位；斜线前后一样宽。
        assert_eq!(
            article_title("四码单字词条", 0, 27),
            "四码单字词条 (01/27)"
        );
        assert_eq!(
            article_title("四码单字词条", 8, 27),
            "四码单字词条 (09/27)"
        );
        assert_eq!(
            article_title("四码单字词条", 26, 27),
            "四码单字词条 (27/27)"
        );
        // 三位数、以及恰好落在进位边界上的总数 (10、100)。
        assert_eq!(
            article_title("四码单字词条", 0, 200),
            "四码单字词条 (001/200)"
        );
        assert_eq!(
            article_title("四码单字词条", 199, 200),
            "四码单字词条 (200/200)"
        );
        assert_eq!(article_title("四码单字词条", 0, 10), "四码单字词条 (01/10)");
        assert_eq!(
            article_title("四码单字词条", 0, 100),
            "四码单字词条 (001/100)"
        );
    }
}
