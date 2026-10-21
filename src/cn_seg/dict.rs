//! 分词词典：`HashMap` 存词条，外加一条「最长词有多长」，供 DAG 构图时收住扫描范围。
//!
//! 移植自 [davideuler/rust-cn-seg](https://github.com/davideuler/rust-cn-seg) 的
//! `src/segmenter/dict.rs` (MIT)。改写之处有三条：
//!
//! - **不再另建前缀集**。上游给每个词条的每一层前缀都存一条记录 (这份 jieba 词典
//!   有 49.8 万条去重前缀，约几十 MB)，只为 DAG 构图能提前收手；本程序要切的是
//!   几千字的文章，改成「每个位置最多往后试 [`Dictionary::max_word_len`] 个字」，
//!   能找出哪些词**完全一样** (前缀集只管剪枝，不影响结果)，代价只是每个位置多
//!   几次查询；
//! - 词条只留词频：上游还带词性 (POS)，本程序一个地方都用不到；
//! - `add_word` 只留给加载时补那几个词 (见 `mod.rs` 的 `EXTRA_WORDS`)，上游还能
//!   运行期加词 (服务于 `POST /api/dict/add`)。

use std::collections::HashMap;

/// 一个词条：词频，以及由词频算出的对数概率 (DAG 的动态规划用的就是它)。
#[derive(Clone, Copy, Debug)]
struct WordEntry {
    freq: u32,
    log_prob: f64,
}

pub struct Dictionary {
    words: HashMap<String, WordEntry>,
    /// 最长词条的字符数：DAG 构图时每个位置最多往后试这么多个字。
    max_word_len: usize,
    /// 全部词频之和，算对数概率用。
    total: u64,
}

impl Dictionary {
    fn new() -> Self {
        Self {
            words: HashMap::new(),
            max_word_len: 0,
            total: 0,
        }
    }

    /// 解析 `词 词频 [词性]` 三列 (空格分隔，`#` 开头的行跳过)，然后算一遍对数概率。
    pub fn load(data: &str) -> Self {
        let mut dict = Self::new();
        for line in data.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.splitn(3, ' ');
            let Some(word) = parts.next().filter(|w| !w.is_empty()) else {
                continue;
            };
            // 词频缺失或不是数字时按 1 算 (上游的兜底)。
            let freq = parts.next().and_then(|f| f.parse().ok()).unwrap_or(1);
            dict.add_word(word, freq);
        }
        dict.compute_log_probs();
        dict
    }

    /// 加一个词：记下词频，并顺手把「最长词长」抬上去。
    pub fn add_word(&mut self, word: &str, freq: u32) {
        self.max_word_len = self.max_word_len.max(word.chars().count());
        // 同一个词被写第二遍时，旧的词频要从总和里扣掉 (上游同款)。
        let old_freq = self.words.get(word).map(|entry| entry.freq).unwrap_or(0);
        self.total = self.total.saturating_sub(old_freq as u64) + freq as u64;
        self.words.insert(
            word.to_string(),
            WordEntry {
                freq,
                log_prob: 0.0, // 由 compute_log_probs 填
            },
        );
    }

    pub fn compute_log_probs(&mut self) {
        let total = self.total.max(1) as f64;
        for entry in self.words.values_mut() {
            entry.log_prob = if entry.freq > 0 {
                (entry.freq as f64).ln() - total.ln()
            } else {
                // 词频为 0 的词给一个很低但有限的对数概率 (上游的 -20)。
                -20.0
            };
        }
    }

    #[inline]
    pub fn is_word(&self, word: &str) -> bool {
        self.words.contains_key(word)
    }

    /// 最长词条的字符数。
    #[inline]
    pub fn max_word_len(&self) -> usize {
        self.max_word_len
    }

    /// 词的对数概率。词典里没有的词按「未登录词」罚分，长度越长罚得越狠，
    /// 这样动态规划在同等条件下会倾向于更少的、更长的词 (上游同款)。
    pub fn get_log_prob(&self, word: &str) -> f64 {
        match self.words.get(word) {
            Some(entry) => entry.log_prob,
            None => -20.0 * word.chars().count() as f64,
        }
    }

    /// 词条数。只给测试用 (断言词典真的加载进来了)。
    #[cfg(test)]
    pub fn word_count(&self) -> usize {
        self.words.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 词典里有哪些词，以及最长词有多长。
    #[test]
    fn knows_its_words_and_the_longest_one() {
        let dict = Dictionary::load("北京 100 ns\n清华大学 50 nt\n");
        assert!(dict.is_word("北京"));
        assert!(dict.is_word("清华大学"));
        assert!(!dict.is_word("清华"), "没被收作词条的片段不算词");
        assert_eq!(dict.word_count(), 2);
        assert_eq!(dict.max_word_len(), 4);
    }

    /// 词频越高，对数概率越大：动态规划就是靠这个挑切法的。
    #[test]
    fn frequent_words_have_higher_probability() {
        let dict = Dictionary::load("常见 1000 n\n罕见 1 n\n");
        assert!(dict.get_log_prob("常见") > dict.get_log_prob("罕见"));
        // 词典里没有的多字词按长度罚分。
        assert!(dict.get_log_prob("没有这个词") < dict.get_log_prob("常见"));
    }

    /// 同一个词写两遍不算两条，词频取最后一次 (上游的 total 记账方式)。
    #[test]
    fn repeated_entries_replace_instead_of_accumulating() {
        let dict = Dictionary::load("北京 100 ns\n北京 300 ns\n");
        assert_eq!(dict.word_count(), 1);
        assert_eq!(dict.words["北京"].freq, 300);
    }
}
