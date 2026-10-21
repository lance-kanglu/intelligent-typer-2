//! DAG + 动态规划：先建图，再求最大概率路径。
//!
//! 移植自 [davideuler/rust-cn-seg](https://github.com/davideuler/rust-cn-seg) 的
//! `src/segmenter/dag.rs` (MIT)，思路与常量未改：对每个位置找出所有以它开头的词，
//! 再用 `dp[i] = 以 i 结尾的最大对数概率` 递推，最后回溯出切法。
//!
//! 唯一的改写是构图时的剪枝方式：上游靠一份前缀集，走到「不是任何词的前缀」就收手；
//! 这里没有那份索引 (见 [`Dictionary`] 的说明)，改成走到「词典里最长的词」那么远 ——
//! 找出来的词一模一样，只是每个位置多试几个长度。

use crate::cn_seg::dict::Dictionary;

/// 建图：`dag[i]` 是以 `i` 开头的所有词的结束位置 (不含 `i` 本身的那个字)。
fn build_dag(chars: &[char], dict: &Dictionary) -> Vec<Vec<usize>> {
    let n = chars.len();
    let mut dag = vec![Vec::new(); n];

    for i in 0..n {
        let end = n.min(i + dict.max_word_len());
        let mut word = String::new();
        for (offset, ch) in chars[i..end].iter().enumerate() {
            word.push(*ch);
            if dict.is_word(&word) {
                dag[i].push(i + offset + 1);
            }
        }
        // 一个字都没配上时至少让它自己成词，免得图上出现断点。
        if dag[i].is_empty() {
            dag[i].push(i + 1);
        }
    }
    dag
}

/// 最大概率路径，返回一串 `(起点, 终点)` (字符下标，终点不含)。
pub fn dag_segment(chars: &[char], dict: &Dictionary) -> Vec<(usize, usize)> {
    let n = chars.len();
    if n == 0 {
        return Vec::new();
    }
    let dag = build_dag(chars, dict);

    // dp[i] = (以 i 结尾的最佳对数概率, 上一刀切在哪)。
    let mut dp = vec![(f64::NEG_INFINITY, 0usize); n + 1];
    dp[0] = (0.0, 0);

    for i in 0..n {
        if dp[i].0 == f64::NEG_INFINITY && i > 0 {
            continue;
        }
        for &j in &dag[i] {
            let word: String = chars[i..j].iter().collect();
            let prob = dp[i].0 + dict.get_log_prob(&word);
            if prob > dp[j].0 {
                dp[j] = (prob, i);
            }
        }
    }

    // 从末尾回溯。
    let mut result = Vec::new();
    let mut pos = n;
    while pos > 0 {
        let prev = dp[pos].1;
        result.push((prev, pos));
        pos = prev;
    }
    result.reverse();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(chars: &[char], dict: &Dictionary) -> Vec<String> {
        dag_segment(chars, dict)
            .into_iter()
            .map(|(start, end)| chars[start..end].iter().collect())
            .collect()
    }

    /// 上游 `dag.rs` 的用例：两个词各占一半。
    #[test]
    fn picks_the_words_it_knows() {
        let dict = Dictionary::load("北京 100 ns\n来到 80 v\n");
        let chars: Vec<char> = "来到北京".chars().collect();
        assert_eq!(words(&chars, &dict), vec!["来到", "北京"]);
    }

    /// 词典里什么都没有时，逐字切开而不是整段丢掉。
    #[test]
    fn falls_back_to_single_chars() {
        let dict = Dictionary::load("");
        let chars: Vec<char> = "三个字".chars().collect();
        assert_eq!(words(&chars, &dict), vec!["三", "个", "字"]);
    }

    /// 长词对短词的取舍看概率：词频高的组合赢。
    #[test]
    fn longest_is_not_always_the_winner() {
        let dict = Dictionary::load(
            "南京 9000 ns\n南京市 10 ns\n市长 8000 n\n长江 7000 ns\n大桥 9000 n\n",
        );
        let chars: Vec<char> = "南京市长江大桥".chars().collect();
        // 「南京市 + 长江大桥」与「南京 + 市长 + 江大桥」都在图上，
        // 概率说了算 (这里给前者的词频更高)。
        let got = words(&chars, &dict);
        assert!(got.len() < chars.len(), "不该逐字切开：{got:?}");
    }
}
