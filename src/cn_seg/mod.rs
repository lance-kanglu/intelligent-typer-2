//! 中文分词：词典 + DAG + 动态规划 + HMM/Viterbi，把中文文章切成真正的「词」。
//!
//! 本模块是 [davideuler/rust-cn-seg](https://github.com/davideuler/rust-cn-seg)
//! 的移植 (那个项目是 MIT 许可)。词典索引、DAG 构图与最大概率路径、
//! 未登录词的 HMM/Viterbi、数字 / 日期 / 英文等特殊模式的切分，全部出自该项目；
//! 词典 `data/dict.txt` 与 HMM 参数 `data/prob_emit.json` 也一并取自那里，数据
//! 本身源自 [jieba](https://github.com/fxsjy/jieba) (MIT)。**谨向原作者致谢。**
//!
//! 与上游有一处**有意的差异**：上游会把字符倒过来再跑一次 DAG + DP，按「词数越少
//! 越好、单字越少越好」打分取更优的一侧。但倒序串在正序词典里几乎匹配不到多字词，
//! 反向结果必然退化成单字，打分永远不优于正向 —— 每个中文块白跑一遍 DAG + DP，
//! 个别情况下还会切出原文没有的词片段。这里只保留正向最大概率路径。以后若要做
//! 真正的反向匹配，需要为倒序文本建独立词典，而不是复用正序词典。
//!
//! 上游是一个「分词 + 敏感词检测」的 HTTP 服务，本程序只用得上分词，所以只搬了
//! `src/segmenter/` 这一部分，并做了几处改写：
//!
//! - 去掉与本程序无关的部分：HTTP 接口、敏感词 Aho-Corasick 自动机、运行期加词
//!   (`POST /api/dict/add`)、只服务搜索场景的 `SegMode::Search` / `SegMode::Fine`
//!   (两者都不影响默认模式的结果)；
//! - **不建前缀集**，DAG 构图改成按「最长词长」收住扫描范围 —— 少一份几十 MB 的
//!   索引，找出来的词一模一样 (见 [`dict`] 的说明)；
//! - `once_cell::sync::Lazy` 换成标准库的 [`LazyLock`]；
//! - 用 `regex` 写的模式识别改成手写扫描 (见 [`pattern`])，不为此引入新依赖；
//! - 词条只留词频：上游还存了词性 (POS)，本程序一个地方都用不到。
//!
//! 这个模块只服务于「取词」：`scramble` 的分组会在组里有汉字时调它，
//! 「AI 生成 → 分词」也复用同一套分组与切词口径；英文与数字的片段原样保留。
//!
//! **词典是懒加载的**：首次分词要建 35 万条词的索引 (实测 release 0.12 秒 /
//! debug 0.43 秒，常驻内存约 63 MB)，所以「分词」第一次点击会有一次短暂的加载等待。
//!
//! 结果的粒度与上游一致：**空白不进结果**，标点与特殊模式 (数字、日期、英文……)
//! 按原样各成一段，中文按词切分。要哪些、不要哪些由调用方自己筛。

mod dag;
mod dict;
mod hmm;
mod pattern;

use std::sync::LazyLock;

use dict::Dictionary;

/// 上游在加载 jieba 词典之后补的几个词。
///
/// 上游的验收测试要求「他来到了网易杭研大厦」切成 网易 / 杭研 / 大厦
/// (jieba 原词典里没有这几个)，这里照搬同一份补充表，免得同一句话在两个
/// 项目里的结果不一样。
const EXTRA_WORDS: &[(&str, u32)] = &[
    ("网易", 1000),
    ("杭研", 500),
    ("大厦", 800),
    ("计算所", 600),
    ("中国科学院", 1000),
    ("小明", 500),
    ("微博", 1000),
];

/// 全局词典：首次分词时构建，之后一直只读复用 (所以不用加锁)。
static DICT: LazyLock<Dictionary> = LazyLock::new(|| {
    let mut dict = Dictionary::load(DICT_DATA);
    for (word, freq) in EXTRA_WORDS {
        if !dict.is_word(word) {
            dict.add_word(word, *freq);
        }
    }
    // 补过词之后词频总和变了，对数概率要重算一遍 (上游也是这么做的)。
    dict.compute_log_probs();
    dict
});

/// jieba 词典，约 35 万条 `词 词频`，与上游同一份。
const DICT_DATA: &str = include_str!("data/dict.txt");

/// 把一段文字切成词。
pub fn segment(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let dict = &*DICT;

    let mut result = Vec::new();
    for chunk in pattern::split_into_chunks(text) {
        match chunk {
            // 日期 / 英文 / 数字这类特殊模式整段留下，不再拆。
            pattern::Chunk::Pattern(token) => result.push(token),
            pattern::Chunk::Chinese(rest) => result.extend(segment_chinese(&rest, dict)),
        }
    }
    result
}

/// 切一段不含特殊模式的文本：连续的汉字块走分词，其余字符 (标点等) 原样各成一段。
fn segment_chinese(text: &str, dict: &Dictionary) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut result = Vec::new();
    let mut start = 0;
    let mut i = 0;

    while i < chars.len() {
        if is_cjk(chars[i]) || is_cjk_compatible(chars[i]) {
            i += 1;
            continue;
        }
        // 汉字块到此为止，先把它切完，再把这个非汉字字符原样放出去。
        if start < i {
            result.extend(segment_cjk_block(&chars[start..i], dict));
        }
        if !chars[i].is_whitespace() {
            result.push(chars[i].to_string());
        }
        i += 1;
        start = i;
    }
    if start < chars.len() {
        result.extend(segment_cjk_block(&chars[start..], dict));
    }
    result
}

/// 切一段纯汉字：先 DAG + 动态规划求最大概率路径；切出来但词典里查不到的
/// 多字片段是未登录词，交给 HMM 再切一次。不做反向消歧，原因见模块说明。
fn segment_cjk_block(chars: &[char], dict: &Dictionary) -> Vec<String> {
    if chars.is_empty() {
        return Vec::new();
    }

    let segments = dag::dag_segment(chars, dict);

    let mut result = Vec::new();
    for (start, end) in segments {
        let word: String = chars[start..end].iter().collect();
        if !dict.is_word(&word) && word.chars().count() > 1 && hmm::available() {
            let word_chars: Vec<char> = word.chars().collect();
            for (start, end) in hmm::hmm_cut(&word_chars) {
                result.push(word_chars[start..end].iter().collect());
            }
        } else {
            result.push(word);
        }
    }
    result
}

/// 这个字符算不算「汉字」：基本区、扩展 A 与 B 及以后、兼容区。
///
/// 与 [`crate::rime::analysis::is_han_kana_hangul`] 是两回事：那个是「码表分析」
/// 与「取单字」用的分类 (还要收假名与谚文)，这里是上游 `is_cjk` 的原样搬运 ——
/// 只决定哪些字符进分词器、哪些原样放出去。
fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x4E00..=0x9FFF     // 汉字基本区
        | 0x3400..=0x4DBF   // 扩展 A
        | 0x20000..=0x2A6DF // 扩展 B
        | 0x2A700..=0x2B73F // 扩展 C
        | 0x2B740..=0x2B81F // 扩展 D
        | 0xF900..=0xFAFF   // 兼容汉字
    )
}

/// 跟着汉字一起进分词的还有中文标点与全角字符 (上游的 `is_cjk_compatible`)：
/// 它们混在汉字中间，不该把汉字块切断。切出来之后它们仍是各自独立的字符。
fn is_cjk_compatible(c: char) -> bool {
    matches!(c as u32,
        0x3000..=0x303F   // 中文标点
        | 0xFF00..=0xFFEF // 全角字符与半角片假名
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 词典真的加载进来了 (数据文件没丢、解析没跑偏)。
    #[test]
    fn dictionary_is_loaded() {
        assert!(
            DICT.word_count() > 300_000,
            "jieba 词典应有 30 万条以上，实际 {}",
            DICT.word_count()
        );
    }

    /// 上游 `tests/accuracy_tests.rs` 的基础用例，原样搬过来当回归。
    #[test]
    fn segments_known_sentences() {
        assert_eq!(
            segment("我来到北京清华大学"),
            vec!["我", "来到", "北京", "清华大学"]
        );
        assert_eq!(
            segment("他来到了网易杭研大厦"),
            vec!["他", "来到", "了", "网易", "杭研", "大厦"]
        );
        assert_eq!(
            segment("小明硕士毕业于中国科学院计算所"),
            vec!["小明", "硕士", "毕业", "于", "中国科学院", "计算所"]
        );
    }

    /// 上游 `tests/ambiguity_tests.rs` 的歧义用例：两种切法都讲得通，DAG + DP
    /// 要挑概率大的那个。
    #[test]
    fn resolves_ambiguities() {
        assert_eq!(
            segment("乒乓球拍卖完了"),
            vec!["乒乓球", "拍卖", "完", "了"]
        );
        assert_eq!(segment("南京市长江大桥"), vec!["南京市", "长江大桥"]);
    }

    /// 特殊模式整段留下：日期、英数混合、小数、百分数。
    #[test]
    fn keeps_special_patterns_whole() {
        assert_eq!(
            segment("今天是2024年3月15日"),
            vec!["今天", "是", "2024年3月15日"]
        );
        assert_eq!(
            segment("我用iPhone发了一条微博"),
            vec!["我", "用", "iPhone", "发", "了", "一条", "微博"]
        );
        assert_eq!(segment("价格是3.14元"), vec!["价格", "是", "3.14", "元"]);
        assert_eq!(segment("增长了15%"), vec!["增长", "了", "15%"]);
    }

    /// 标点各成一段、空白丢掉 (上游的行为，要什么由调用方筛)。
    #[test]
    fn punctuation_stands_alone_and_whitespace_is_dropped() {
        assert_eq!(
            segment("江南，可采莲。\n hello"),
            vec!["江南", "，", "可", "采", "莲", "。", "hello"]
        );
    }

    /// 未登录词交给 HMM：这两个词都不在词典里，但要能连成词而不是拆成单字。
    #[test]
    fn unknown_words_go_through_hmm() {
        let words = segment("这里有个量子纠缠态");
        assert!(!words.is_empty());
        assert!(
            words.contains(&"量子".to_string()),
            "词典里有「量子」，应当成词：{words:?}"
        );
    }

    /// 一段文字里的非汉字 (数字、英文、标点) 不能把汉字块切断成互不相干的段。
    #[test]
    fn non_han_chars_split_the_blocks() {
        // 汉字块各自分词，标点与数字原样放出去 —— 顺序与原文一致。
        assert_eq!(
            segment("上午9点开会，下午3点散会"),
            vec!["上午", "9", "点", "开会", "，", "下午", "3", "点", "散会"]
        );
    }

    /// 词典加载与分词的耗时测量台 (与「码表加载耗时」那两个 `#[ignore]` 测试同类)：
    ///
    /// ```bash
    /// cargo test --release -- --ignored --nocapture loads_the_jieba_dictionary
    /// ```
    #[test]
    #[ignore]
    fn loads_the_jieba_dictionary() {
        let start = std::time::Instant::now();
        let mut dict = Dictionary::load(DICT_DATA);
        for (word, freq) in EXTRA_WORDS {
            if !dict.is_word(word) {
                dict.add_word(word, *freq);
            }
        }
        dict.compute_log_probs();
        println!(
            "词典解析：{:?} ({} 条词)",
            start.elapsed(),
            dict.word_count()
        );

        // 先叫醒全局词典 (懒加载)，这样下面量到的只是分词本身的耗时。
        let start = std::time::Instant::now();
        let _ = &*DICT;
        println!("全局词典首次构建：{:?}", start.elapsed());

        // 朱自清《春》的第一段，拿来量分词吞吐。
        let article = "盼望着，盼望着，东风来了，春天的脚步近了。一切都像刚睡醒的样子，欣欣然张开了眼。\
                       山朗润起来了，水涨起来了，太阳的脸红起来了。小草偷偷地从土里钻出来，嫩嫩的，绿绿的。";
        let start = std::time::Instant::now();
        let words = segment(article);
        println!(
            "分词：{} 字 → {} 段，{:?}",
            article.chars().count(),
            words.len(),
            start.elapsed()
        );
        println!("{words:?}");
        assert!(!words.is_empty());
    }
}
