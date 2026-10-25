//! 「文章字词」：把文章的**字符序**或**词序**打乱，用来练盲打。
//!
//! 三种模式 ([`OrderMode`]，设置页「打字 → 文章字词」的下拉菜单)：
//!
//! - **正常顺序**：原文；
//! - **简单乱序**：先拿掉**全部换行**，再把剩下的字符 (含标点与空格) 一起洗牌 ——
//!   什么都不考虑，见 [`shuffle_chars`]；
//! - **分词乱序**：先按空白与标点分组 (分隔符不进结果)，把**组**的顺序全局打乱；组里
//!   出现汉字时 (见 [`has_han`])，组内再用 [`crate::cn_seg`] 分一次词、把词序也打乱 ——
//!   但**中文组短到 [`SHORT_GROUP_CHARS`] 个字以内就不再分词**，整组当一个词参与
//!   乱序 (短组切出来多半是孤零零的「的」「了」，打散之后读不出原来的搭配)。
//!   最后用单个空格把词与组连成一段。
//!
//! 分词只决定**怎么切**，不决定**留哪些**：切成词之后一律原样收下，不再按
//! [`is_practice_word`] 过滤 —— 否则 `——`、`……`、`《》` 这些不在分隔符表里的
//! 标点会连同所在 token 一起被丢掉，练出来的文本静默变短 (字符多重集不守恒)。
//! 需要「只取可打词」的是 [`unique_words`]，它在最后一步自己过滤。
//!
//! 这套「按空白与标点分组 → 中文长组分词 → 空格连接」的口径也被
//! 「AI 生成 → 分词」复用 ([`unique_words`])：那边不打乱，保持原文顺序，
//! 最后去重并按「分词上限」截断。
//!
//! 乱序**只派生文本、不动原文**：调用方 (`AppView::start_practice`) 拿派生出来的文本
//! 建会话，文章库里那一份始终是原样。同一个模式每次调用都重新打乱一次，而「重来」
//! (`AppView::restart`) 只重置会话，所以一轮练习里的顺序是稳定的。
//!
//! 随机数出自本文件里的小发生器 ([`Rng`]，splitmix64) —— 只为打乱用，不值得为它
//! 引入新的依赖。**同一个种子给出同一个结果**，测试据此钉住行为。

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{is_practice_word, split_on_punctuation};
use crate::cn_seg;
use crate::rime::analysis::is_han_kana_hangul;

/// 文章字词：正常顺序 / 简单乱序 / 分词乱序。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderMode {
    /// 原文顺序 (默认)。
    #[default]
    Normal,
    /// 「简单乱序」：先移除全部换行，再把剩下的字符 (含标点与空格) 一起洗牌。
    Chars,
    /// 「分词乱序」：分组之间乱序；中文组内分词后再把词序打乱。
    Words,
}

impl OrderMode {
    /// 设置页下拉菜单里的三项，从上到下。
    pub fn all() -> [OrderMode; 3] {
        [OrderMode::Normal, OrderMode::Chars, OrderMode::Words]
    }

    pub fn label(self) -> &'static str {
        match self {
            OrderMode::Normal => "正常顺序",
            OrderMode::Chars => "简单乱序",
            OrderMode::Words => "分词乱序",
        }
    }
}

/// 打乱用的小号伪随机数发生器 (splitmix64)。
pub struct Rng(u64);

/// 进程内的取种子序号：系统时钟的粒度可能粗到毫秒，连续两次调用会拿到同一个
/// 纳秒，只靠时间不能保证「每次都换一个种子」。
static CLOCK_SEQ: AtomicU64 = AtomicU64::new(0);

impl Rng {
    /// 按当前时间取种子，并混入进程内自增序号：同一进程里连续两次调用不会同种子。
    pub fn from_clock() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        let seq = CLOCK_SEQ.fetch_add(1, Ordering::Relaxed);
        Self::new(nanos ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }

    /// 指定种子 (测试用)。splitmix64 对任意种子都成立 —— 0 也行，
    /// 相邻的两个种子给出的序列同样不相干。
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `0..bound` 里的一个随机下标 (`bound <= 1` 时给 0)。
    ///
    /// 拒绝采样：`u64` 空间里不能整除 `bound` 的那一小段直接丢掉，剩下的部分取模
    /// 才是等概率的。`% bound` 直接取会让小的余数略占便宜 (洗牌里表现为某些位置
    /// 更容易被选中)。
    fn below(&mut self, bound: usize) -> usize {
        if bound <= 1 {
            return 0;
        }
        let bound = bound as u64;
        let zone = u64::MAX - (u64::MAX % bound);
        loop {
            let value = self.next_u64();
            if value < zone {
                return (value % bound) as usize;
            }
        }
    }

    /// Fisher-Yates 原地洗牌。
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.below(i + 1);
            items.swap(i, j);
        }
    }
}

/// 按 `mode` 派生练习文本；`Normal` 原样返回。
pub fn scramble(content: &str, mode: OrderMode, rng: &mut Rng) -> String {
    match mode {
        OrderMode::Normal => content.to_string(),
        OrderMode::Chars => shuffle_chars(content, rng),
        OrderMode::Words => shuffle_words(content, rng),
    }
}

/// 「简单乱序」：**先拿掉全部换行**，再把剩下的字符放进一个池子洗完拼回去。
///
/// 与 [`shuffle_words`] 的区别就是「什么都不考虑」—— 不认词、不认标点，标点与空格的
/// 位置全变。换行**不参与洗牌、直接丢掉** (`\r` 一起，导入的文章可能带来 CRLF)，
/// 所以练习文本是一整段，跟打时照样逐字打过去。
fn shuffle_chars(content: &str, rng: &mut Rng) -> String {
    let mut chars: Vec<char> = content
        .chars()
        .filter(|c| *c != '\n' && *c != '\r')
        .collect();
    rng.shuffle(&mut chars);
    chars.into_iter().collect()
}

/// 中文组短到这么多字就不再分词：整组当一个「词」参与组间乱序。
///
/// 短组多半是一个短语或成语，切出来的往往是「的」「了」「不」这种单字 —— 打散之后
/// 读不出原来的搭配，练起来也没有词界可言。字数按**整组**的字符数算
/// (`chars().count()`)，所以「Rust语言」这种中英混排的组照样会分词。
const SHORT_GROUP_CHARS: usize = 4;

/// 按空白与标点分组，并按「分词乱序」的口径把中文长组切成词。
///
/// 返回「组 → 词」两层结构，顺序与原文一致：中文短组 (不超过
/// [`SHORT_GROUP_CHARS`] 个字) 与非中文组整组保留，其它中文组走 [`cn_seg`] 分词。
///
/// 切出来的 token **全部保留**，包括 `——`、`《` 这类不能打的标点：它们不在
/// [`split_on_punctuation`] 的分隔符表里，本来就该算正文。以前这里用
/// [`is_practice_word`] 过滤，会把它们永久吃掉 (见本模块的说明)。
fn word_groups(content: &str) -> Vec<Vec<String>> {
    split_on_punctuation(content)
        .into_iter()
        .map(|group| {
            if !has_han(&group) || group.chars().count() <= SHORT_GROUP_CHARS {
                // 不是中文的组 (英文单词、数字) 原样留着；中文短组同样整组留着，
                // 不再往下分词 (见上)。
                vec![group]
            } else {
                cn_seg::segment(&group)
            }
        })
        .filter(|words| !words.is_empty())
        .collect()
}

/// 把文字切成保持原文顺序的词表：去重、丢掉纯标点，最多 `limit` 个。
///
/// 这是「AI 生成 → 分词」的入口：分组与切词口径与 [`shuffle_words`] 完全一致，
/// 只是不打乱；去重保留每个词第一次出现的位置。
pub fn unique_words(content: &str, limit: usize) -> Vec<String> {
    let mut seen = HashSet::new();
    word_groups(content)
        .into_iter()
        .flatten()
        // 乱序要守恒，取词表则只要「能打」的词：标点与坏 token 在这里才丢掉。
        .filter(|word| is_practice_word(word))
        .filter(|word| {
            word.chars()
                .any(|ch| is_han_kana_hangul(ch) || ch.is_alphanumeric())
        })
        .filter(|word| seen.insert(word.clone()))
        .take(limit)
        .collect()
}

/// 按空白与标点分组 → 打乱组序 → 中文组内分词后打乱词序 → 用空格连成一段。
///
/// **短中文组不分词**：整组 (不超过 [`SHORT_GROUP_CHARS`] 个字) 原样留着，只跟着组间
/// 乱序走 —— 免得把「很不错」拆成三个互不相干的孤字。
fn shuffle_words(content: &str, rng: &mut Rng) -> String {
    let mut groups = word_groups(content);
    rng.shuffle(&mut groups);

    let mut out: Vec<String> = Vec::with_capacity(groups.len());
    for mut group in groups {
        rng.shuffle(&mut group);
        out.push(group.join(" "));
    }
    out.join(" ")
}

/// 组里有没有汉字 (含假名与谚文)：有就值得再分一次词。
fn has_han(text: &str) -> bool {
    text.chars().any(is_han_kana_hangul)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::article::is_separator;

    /// 任意种子都能给出数：0 也可以，相邻种子序列不相干。
    #[test]
    fn any_seed_produces_numbers() {
        let mut zero = Rng::new(0);
        let draws: Vec<u64> = (0..8).map(|_| zero.next_u64()).collect();
        assert!(draws.iter().all(|n| *n != 0));
        assert!(draws.windows(2).all(|pair| pair[0] != pair[1]));

        // 「只差最低位」的种子曾经撞过车 (旧实现做了 `seed | 1`)，这里钉住。
        let first = |seed: u64| {
            let mut rng = Rng::new(seed);
            rng.next_u64()
        };
        assert_ne!(first(42), first(43));
    }

    /// 连续两次 `from_clock` 不能撞种子：时钟粒度再粗也有进程内序号兜底。
    #[test]
    fn clock_seeds_differ_even_with_a_coarse_clock() {
        let first = Rng::from_clock().next_u64();
        let second = Rng::from_clock().next_u64();
        assert_ne!(first, second, "连续两次取种子应当得到不同的序列");
    }

    /// 拒绝采样之后 `below` 仍然只会给出范围内的小标。
    #[test]
    fn below_stays_in_range() {
        let mut rng = Rng::new(123);
        for bound in [2, 3, 10, 1000] {
            for _ in 0..200 {
                assert!(rng.below(bound) < bound);
            }
        }
        assert_eq!(rng.below(0), 0);
        assert_eq!(rng.below(1), 0);
    }

    /// 同一个种子给出同一串数 (测试依赖这条才能钉住行为)。
    #[test]
    fn the_same_seed_replays_the_same_sequence() {
        let draw = |seed| {
            let mut rng = Rng::new(seed);
            (0..8).map(|_| rng.next_u64()).collect::<Vec<u64>>()
        };
        assert_eq!(draw(42), draw(42));
        assert_ne!(draw(42), draw(43));
    }

    /// 洗牌只换位置，一个元素都不会多、不会少。
    #[test]
    fn shuffle_keeps_every_element() {
        let mut rng = Rng::new(2026);
        let mut items: Vec<u32> = (0..64).collect();
        rng.shuffle(&mut items);
        let mut sorted = items.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..64).collect::<Vec<u32>>());
        assert_ne!(items, (0..64).collect::<Vec<u32>>(), "64 个元素应当被洗动");
    }

    /// 「正常顺序」原样返回，一个字都不动。
    #[test]
    fn normal_mode_keeps_the_text_as_is() {
        let text = "盼望着，盼望着，东风来了。\n\nhello world";
        let mut rng = Rng::new(1);
        assert_eq!(scramble(text, OrderMode::Normal, &mut rng), text);
    }

    /// 简单乱序：先把换行拿掉，剩下的字符 (含标点与空格) 一个不多一个不少，
    /// 只是顺序变了。
    #[test]
    fn char_mode_keeps_every_character_and_only_reorders_them() {
        let text = "盼望着，盼望着，东风来了。\n\nhello world";
        let mut rng = Rng::new(3);
        let out = scramble(text, OrderMode::Chars, &mut rng);

        let base: String = text.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        let mut got: Vec<char> = out.chars().collect();
        let mut want: Vec<char> = base.chars().collect();
        got.sort_unstable();
        want.sort_unstable();
        assert_eq!(got, want, "除换行外字符一个不多一个不少");
        assert!(!out.contains('\n'), "换行先被拿掉：{out:?}");
        // 基准是去掉换行的原文 —— 拿 text 比会因换行差异永远不等，形同虚设。
        assert_ne!(out, base, "洗过之后不该还是原样");
    }

    /// 简单乱序：换行**全部移除**，标点与空格跟着一起洗。
    #[test]
    fn char_mode_drops_newlines_and_shuffles_punctuation_and_whitespace() {
        let text = "春天的脚步近了，盼望着。\n\nhello world\n";
        let mut rng = Rng::new(23);
        let out = scramble(text, OrderMode::Chars, &mut rng);

        assert!(
            !out.contains('\n') && !out.contains('\r'),
            "换行一个不留：{out:?}"
        );
        // 首次出现的位置就是判据，基准取「原文去掉换行」：与输出同池同长，位置变了
        // 才算真洗过。拿带换行的 text 当基准，下标会整体平移，恒等洗牌也能过。
        let base: String = text.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        let moved = |target: char| {
            base.chars().position(|c| c == target) != out.chars().position(|c| c == target)
        };
        assert!(moved('，'), "标点位置应当变了：{out:?}");
        assert!(moved(' '), "空格位置应当变了：{out:?}");
    }

    /// 分词乱序：分隔符不进结果，词/组一个不少 —— 这里的两个中文组都长过
    /// `SHORT_GROUP_CHARS`，所以组内都分词 (短组整组留着的规则见下一条)。
    #[test]
    fn word_mode_keeps_every_group_and_only_reorders_them() {
        let text = "春天已来了，燕子飞回来了。hello world";
        let mut rng = Rng::new(11);
        let out = scramble(text, OrderMode::Words, &mut rng);

        // 期望：两组中文各自分一次词，英文组原样留下。
        let mut want: Vec<String> = vec!["hello".to_string(), "world".to_string()];
        for group in ["春天已来了", "燕子飞回来了"] {
            want.extend(
                cn_seg::segment(group)
                    .into_iter()
                    .filter(|word| is_practice_word(word)),
            );
        }
        let mut got: Vec<String> = out.split(' ').map(str::to_string).collect();
        got.sort_unstable();
        want.sort_unstable();
        assert_eq!(got, want, "只剩顺序不同");
        assert!(!out.contains('，') && !out.contains('。'), "分隔符不进结果");
        assert!(!out.contains('\n'));
    }

    /// 分词乱序：中文组内照样分词 —— 词与词的边界用空格摆出来。
    #[test]
    fn word_mode_splits_chinese_groups_into_words() {
        // 一个组、没有标点：结果里应当出现空格 (分词后按词排开)。
        let text = "春天的脚步近了";
        let mut rng = Rng::new(5);
        let out = scramble(text, OrderMode::Words, &mut rng);
        assert!(out.contains(' '), "中文组内分词后应当用空格分开：{out}");
        // 去掉空格之后，字符一个不少。
        let mut got: Vec<char> = out.chars().filter(|c| !c.is_whitespace()).collect();
        let mut want: Vec<char> = text.chars().collect();
        got.sort_unstable();
        want.sort_unstable();
        assert_eq!(got, want);
    }

    /// 分词乱序：不含汉字的组不切词，只跟着一起乱序 (英文单词保持完整)。
    #[test]
    fn word_mode_leaves_non_chinese_groups_whole() {
        let text = "one two three four five six";
        let mut rng = Rng::new(13);
        let out = scramble(text, OrderMode::Words, &mut rng);
        let mut got: Vec<&str> = out.split(' ').collect();
        got.sort_unstable();
        assert_eq!(got, vec!["five", "four", "one", "six", "three", "two"]);
    }

    /// 分词乱序：分隔符表之外的标点会原样留在结果里，不会在组与组之间制造
    /// 多余空格 —— 它们是正文，只是不再是「词」。
    #[test]
    fn word_mode_keeps_non_separator_punctuation() {
        let text = "春天，……！燕子";
        let mut rng = Rng::new(17);
        let out = scramble(text, OrderMode::Words, &mut rng);
        assert!(!out.contains("  "), "不该有连续空格：{out}");
        assert!(
            !out.starts_with(' ') && !out.ends_with(' '),
            "首尾不该有空格：{out}"
        );
        assert!(out.contains("……"), "省略号不是分隔符，必须留下：{out}");
        assert!(!out.contains('，') && !out.contains('！'), "分隔符不进结果");
    }

    /// 分词乱序的字符守恒：`——`、`……`、`《》`、「」、`·`、`–`、`—` 这些不在
    /// 分隔符表里的标点，曾经会被 `is_practice_word` 连同所在的 token 一起滤掉。
    #[test]
    fn word_mode_conserves_every_character_outside_the_separator_table() {
        // 样本刻意不带空白与分隔符表里的标点：这样「非空白字符数」可以直接与原文比。
        let text = "春天——来了《红楼梦》很好看……「引号」·间隔–破折—长";
        let mut rng = Rng::new(2026);
        let out = scramble(text, OrderMode::Words, &mut rng);

        let mut got: Vec<char> = out.chars().filter(|ch| !ch.is_whitespace()).collect();
        let mut want: Vec<char> = text.chars().filter(|ch| !ch.is_whitespace()).collect();
        got.sort_unstable();
        want.sort_unstable();
        assert_eq!(got, want, "只允许换序与空格分隔：{out}");
        assert_eq!(
            out.chars().filter(|ch| !ch.is_whitespace()).count(),
            text.chars().filter(|ch| !ch.is_whitespace()).count(),
            "非空白字符计数与原文一致：{out}"
        );
    }

    /// 带分隔符的样本：去掉分隔符之后，字符多重集一个不少、一个不多。
    #[test]
    fn word_mode_conserves_characters_apart_from_separators() {
        let text = "盼望着，东风——来了。\n《春》很好看！hello world";
        let mut rng = Rng::new(31);
        let out = scramble(text, OrderMode::Words, &mut rng);

        let mut got: Vec<char> = out.chars().filter(|ch| !ch.is_whitespace()).collect();
        let mut want: Vec<char> = text.chars().filter(|ch| !is_separator(*ch)).collect();
        got.sort_unstable();
        want.sort_unstable();
        assert_eq!(got, want, "分隔符按设计可以丢，其余字符必须守恒：{out}");
        assert!(
            out.contains('《') && out.contains('》'),
            "书名号保留：{out}"
        );
        assert_eq!(
            out.chars().filter(|ch| *ch == '—').count(),
            2,
            "破折号的两个字都保留 (可以被打散成两个 token)：{out}"
        );
    }

    /// 分词乱序：中文组不超过 4 个字就整组留着，不再拆成一个个孤字。
    #[test]
    fn word_mode_keeps_short_chinese_groups_whole() {
        // 3 个字与 4 个字 (边界)：整组留着，只跟着组间乱序走。
        let one = |text: &str| scramble(text, OrderMode::Words, &mut Rng::new(7));
        assert_eq!(one("很不错"), "很不错");
        assert_eq!(
            one("很不错啊"),
            "很不错啊",
            "4 个字正好是边界，仍然整组留着"
        );

        // 5 个字起才分词：中文长组内会出现空格 (词与词之间排开)。
        assert!(one("春天的脚步近了").contains(' '), "长组照旧分词");
    }

    /// 组里有汉字才分词：中英混排的组也要切开。
    #[test]
    fn han_characters_decide_whether_a_group_is_split() {
        assert!(has_han("Rust语言"));
        assert!(!has_han("iPhone16"), "纯英数不算中文组");
        let text = "Rust语言 很不错";
        let mut rng = Rng::new(19);
        let out = scramble(text, OrderMode::Words, &mut rng);
        assert!(out.contains("Rust") && out.contains("语言"), "{out}");
    }

    /// 「AI 生成 → 分词」复用分词乱序的切分口径：组序与词序保持原文，短组不拆。
    #[test]
    fn unique_words_reuse_word_mode_grouping_without_shuffling() {
        let groups = word_groups("春天的脚步近了，很不错 hello world");
        assert_eq!(groups.len(), 4);
        assert!(groups[0].len() > 1, "长中文组要分词：{:?}", groups[0]);
        assert_eq!(groups[0].join(""), "春天的脚步近了");
        assert_eq!(groups[1], vec!["很不错"]);
        assert_eq!(groups[2], vec!["hello"]);
        assert_eq!(groups[3], vec!["world"]);
    }

    /// 「AI 生成 → 分词」在最后拼词时去重，并按上限截断。
    #[test]
    fn unique_words_dedupe_and_stop_at_limit() {
        let words = unique_words("春天 夏天 春天 秋天 冬天", 3);
        assert_eq!(words, vec!["春天", "夏天", "秋天"], "保留首次出现的位置");

        let words = unique_words("恭恭敬敬 恭恭敬敬 春天", 10);
        assert_eq!(words, vec!["恭恭敬敬", "春天"]);
    }

    /// 「AI 生成 → 分词」不把纯标点片段写进词表。
    #[test]
    fn unique_words_drop_punctuation_only_groups() {
        assert_eq!(unique_words("…… 春天", 10), vec!["春天"]);
    }

    /// 设置页下拉菜单的三项：文字与顺序都钉住，配置里的字面量也在这里定。
    #[test]
    fn order_modes_map_to_menu_labels() {
        assert_eq!(
            OrderMode::all().map(|mode| mode.label()),
            ["正常顺序", "简单乱序", "分词乱序"]
        );
        assert_eq!(OrderMode::default(), OrderMode::Normal);
        assert_eq!(
            serde_json::to_string(&OrderMode::Words).unwrap(),
            "\"words\""
        );
    }
}
