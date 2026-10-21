//! 歧义消解：正反两个方向各切一遍，取更「像话」的那个。
//!
//! 移植自 [davideuler/rust-cn-seg](https://github.com/davideuler/rust-cn-seg) 的
//! `src/segmenter/disambiguation.rs` (MIT)：反向切分就是把字符倒过来跑同一套
//! DAG + 动态规划，再把下标翻回去；两个结果按「词数越少越好、单字越少越好」
//! 打分，分高者胜。上游的评分为 `-(词数 + 单字数 * 0.5)`，原样保留。

use crate::cn_seg::dag::dag_segment;
use crate::cn_seg::dict::Dictionary;

/// 反向切分：倒着跑一遍 DAG，再把下标翻回正向。
fn segment_reversed(chars: &[char], dict: &Dictionary) -> Vec<(usize, usize)> {
    let n = chars.len();
    let reversed: Vec<char> = chars.iter().rev().copied().collect();
    dag_segment(&reversed, dict)
        .iter()
        .map(|(start, end)| (n - end, n - start))
        .rev()
        .collect()
}

/// 打分：词数越少越好，单字额外罚分 (上游同款)。
fn score(segments: &[(usize, usize)]) -> f64 {
    let total_words = segments.len() as f64;
    let single_char_count = segments.iter().filter(|(s, e)| e - s == 1).count() as f64;
    -(total_words + single_char_count * 0.5)
}

/// 正向与反向比一比，返回更好的那个 (打平算正向赢)。
pub fn disambiguate(
    chars: &[char],
    forward: Vec<(usize, usize)>,
    dict: &Dictionary,
) -> Vec<(usize, usize)> {
    let reverse = segment_reversed(chars, dict);
    if score(&forward) >= score(&reverse) {
        forward
    } else {
        reverse
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 反向切分能把正向切碎的地方收拢成词。
    #[test]
    fn picks_the_side_with_fewer_pieces() {
        let dict = Dictionary::load(
            "南京市 9000 ns\n长江大桥 9000 ns\n南京 1 ns\n市长 1 n\n长江 1 ns\n大桥 1 n\n",
        );
        let chars: Vec<char> = "南京市长江大桥".chars().collect();
        let forward = dag_segment(&chars, &dict);
        let picked: Vec<String> = disambiguate(&chars, forward, &dict)
            .into_iter()
            .map(|(start, end)| chars[start..end].iter().collect())
            .collect();
        assert_eq!(picked, vec!["南京市", "长江大桥"]);
    }

    /// 反向切分的下标要能翻回正向，且覆盖整段、不留缝不重叠。
    #[test]
    fn reversed_indices_cover_the_whole_text() {
        let dict = Dictionary::load("北京 100 ns\n来到 80 v\n");
        let chars: Vec<char> = "来到北京".chars().collect();
        let reversed = segment_reversed(&chars, &dict);
        assert_eq!(reversed.first().map(|(s, _)| *s), Some(0));
        assert_eq!(reversed.last().map(|(_, e)| *e), Some(chars.len()));
        for pair in reversed.windows(2) {
            assert_eq!(pair[0].1, pair[1].0, "片段之间不能有缝：{reversed:?}");
        }
    }
}
