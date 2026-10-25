//! 未登录词切分：HMM + Viterbi。
//!
//! 移植自 [davideuler/rust-cn-seg](https://github.com/davideuler/rust-cn-seg) 的
//! `src/segmenter/hmm.rs` 与 `hmm_params.rs` (MIT)：状态是 BMES (词首 / 词中 /
//! 词尾 / 单字)，转移与起始概率是上游写死的常量，发射概率取自
//! `data/prob_emit.json` —— 那份参数由 jieba 的训练数据导出。改写之处只有
//! `once_cell::sync::Lazy` 换成标准库的 [`LazyLock`]。
//!
//! 只切「DAG 切出来但词典里查不到的多字片段」，也就是未登录词 (人名、新词、
//! 专有名词)，已有词条一律以词典为准。

use std::collections::HashMap;
use std::sync::LazyLock;

/// 状态序号：BMES。
const B: usize = 0;
const M: usize = 1;
const E: usize = 2;
const S: usize = 3;
const NUM_STATES: usize = 4;

/// 对数概率的「负无穷」(上游同款)。
const MIN_FLOAT: f64 = -3.14e+100;

/// 转移概率 `TRANS[from][to]`，不可能的组合是 `MIN_FLOAT`。
/// 合法的只有 B→E、B→M、E→B、E→S、M→E、M→M、S→B、S→S。
static TRANS: [[f64; NUM_STATES]; NUM_STATES] = [
    // 到:  B            M            E            S
    [MIN_FLOAT, -0.916290731874155, -0.510825623765990, MIN_FLOAT], // 从 B
    [
        MIN_FLOAT,
        -1.2603623820268226,
        -0.33344856811948514,
        MIN_FLOAT,
    ], // 从 M
    [
        -0.5897149736854513,
        MIN_FLOAT,
        MIN_FLOAT,
        -0.8085250474669937,
    ], // 从 E
    [
        -0.7211965654669841,
        MIN_FLOAT,
        MIN_FLOAT,
        -0.6658631448798212,
    ], // 从 S
];

/// 起始概率：一段话只能以「词首」或「单字」开头。
static START: [f64; NUM_STATES] = [
    -0.26268660809250016, // B
    MIN_FLOAT,            // M
    MIN_FLOAT,            // E
    -1.4652633398537678,  // S
];

/// 发射概率：`EMIT[状态][字符]`，jieba 训练数据导出的 JSON。
///
/// 数据是 `include_str!` 编进来的，解析失败只可能是构建产物损坏。这时退化为空表，
/// [`available`] 随之为假，分词跳过 HMM、未登录词整段保留，而不是让「分词」按钮 panic。
static EMIT: LazyLock<[HashMap<char, f64>; NUM_STATES]> = LazyLock::new(|| {
    parse_emit(EMIT_DATA).unwrap_or_else(|| std::array::from_fn(|_| HashMap::new()))
});

/// 解析内嵌的发射概率；失败返回 `None` 并写日志，调用方据此跳过 HMM。
fn parse_emit(data: &str) -> Option<[HashMap<char, f64>; NUM_STATES]> {
    let raw: serde_json::Value = match serde_json::from_str(data) {
        Ok(raw) => raw,
        Err(error) => {
            crate::applog::write(&format!(
                "[错误] 内嵌 HMM 参数解析失败，分词将跳过未登录词切分：{error}"
            ));
            return None;
        }
    };
    let mut emit: [HashMap<char, f64>; NUM_STATES] = std::array::from_fn(|_| HashMap::new());
    for (name, index) in [("B", B), ("M", M), ("E", E), ("S", S)] {
        let Some(state) = raw.get(name).and_then(|value| value.as_object()) else {
            continue;
        };
        for (text, prob) in state {
            if let Some(c) = text.chars().next() {
                emit[index].insert(c, prob.as_f64().unwrap_or(MIN_FLOAT));
            }
        }
    }
    Some(emit)
}

const EMIT_DATA: &str = include_str!("data/prob_emit.json");

/// 内嵌 HMM 参数是否可用；不可用时调用方应跳过 HMM，把未登录词整段保留。
pub fn available() -> bool {
    EMIT[B].len() > 1000
}

/// 某个状态下这个字符的发射概率 (没见过的字符按负无穷算)。
fn get_emit(state: usize, c: char) -> f64 {
    EMIT[state].get(&c).copied().unwrap_or(MIN_FLOAT)
}

/// Viterbi：求最可能的 BMES 状态序列。
fn viterbi(chars: &[char]) -> Vec<usize> {
    let n = chars.len();
    if n == 0 {
        return Vec::new();
    }

    let mut vit = vec![[MIN_FLOAT; NUM_STATES]; n];
    let mut path = vec![[0usize; NUM_STATES]; n];

    for state in 0..NUM_STATES {
        let emit = get_emit(state, chars[0]);
        if emit > MIN_FLOAT / 2.0 {
            vit[0][state] = START[state] + emit;
        }
    }

    for t in 1..n {
        for state in 0..NUM_STATES {
            let emit = get_emit(state, chars[t]);
            if emit <= MIN_FLOAT / 2.0 {
                continue;
            }
            let mut best_prob = MIN_FLOAT;
            let mut best_prev = 0;
            for prev in 0..NUM_STATES {
                if vit[t - 1][prev] <= MIN_FLOAT / 2.0 || TRANS[prev][state] <= MIN_FLOAT / 2.0 {
                    continue;
                }
                let prob = vit[t - 1][prev] + TRANS[prev][state] + emit;
                if prob > best_prob {
                    best_prob = prob;
                    best_prev = prev;
                }
            }
            vit[t][state] = best_prob;
            path[t][state] = best_prev;
        }
    }

    // 末尾只能是词尾或单字。
    let mut best_final = MIN_FLOAT;
    let mut best_state = S;
    for state in [E, S] {
        if vit[n - 1][state] > best_final {
            best_final = vit[n - 1][state];
            best_state = state;
        }
    }
    // 一条合法路径都没有 (整段都是没见过的字符)：全部当单字。
    if best_final <= MIN_FLOAT / 2.0 {
        return vec![S; n];
    }

    let mut states = vec![0usize; n];
    states[n - 1] = best_state;
    for t in (1..n).rev() {
        states[t - 1] = path[t][states[t]];
    }
    states
}

/// 把一段未登录词按最可能的 BMES 序列切开，返回 `(起点, 终点)`。
pub fn hmm_cut(chars: &[char]) -> Vec<(usize, usize)> {
    if chars.is_empty() {
        return Vec::new();
    }
    segments_from_states(&viterbi(chars))
}

/// 把 BMES 状态序列翻成字符区间。
///
/// 收尾分支单独抽出来：序列以 B 或 M 结束时，`start` 之后剩下的字要自成一段，
/// 否则末尾那几个字会从结果里消失。
fn segments_from_states(states: &[usize]) -> Vec<(usize, usize)> {
    let mut result = Vec::new();
    let mut start = 0;
    for (i, &state) in states.iter().enumerate() {
        match state {
            S => {
                result.push((i, i + 1));
                start = i + 1;
            }
            E => {
                result.push((start, i + 1));
                start = i + 1;
            }
            B => start = i,
            _ => {} // M: 接着往下走
        }
    }
    if start < states.len() {
        result.push((start, states.len()));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(text: &str) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        hmm_cut(&chars)
            .into_iter()
            .map(|(start, end)| chars[start..end].iter().collect())
            .collect()
    }

    /// 发射概率表真的加载进来了 (四个状态都非空)。
    #[test]
    fn emission_table_is_loaded() {
        for (index, name) in [(B, "B"), (M, "M"), (E, "E"), (S, "S")] {
            assert!(
                EMIT[index].len() > 1000,
                "状态 {name} 的发射概率太少：{}",
                EMIT[index].len()
            );
        }
    }

    /// 切出来的片段必须首尾相接、覆盖整段。
    /// 内嵌参数损坏时返回 `None`，不会 panic。
    #[test]
    fn broken_emit_data_degrades_instead_of_panicking() {
        assert!(parse_emit("{ 不是 JSON").is_none());
        assert!(parse_emit(r#"{"B":{"中":-1.0}}"#).is_some());
    }

    #[test]
    fn cuts_cover_the_whole_run() {
        let chars: Vec<char> = "杭研大厦量子纠缠".chars().collect();
        let segments = hmm_cut(&chars);
        assert_eq!(segments.first().map(|(s, _)| *s), Some(0));
        assert_eq!(segments.last().map(|(_, e)| *e), Some(chars.len()));
        for pair in segments.windows(2) {
            assert_eq!(pair[0].1, pair[1].0, "片段之间不能有缝：{segments:?}");
        }
    }

    /// 状态序列以 B / M 收尾时，末尾剩下的字必须补成一段，不能丢。
    #[test]
    fn trailing_b_or_m_is_closed_as_one_segment() {
        assert_eq!(segments_from_states(&[B, M]), vec![(0, 2)]);
        assert_eq!(segments_from_states(&[B]), vec![(0, 1)]);
        assert_eq!(segments_from_states(&[B, E, S]), vec![(0, 2), (2, 3)]);
        assert_eq!(segments_from_states(&[B, E, B, M]), vec![(0, 2), (2, 4)]);
        assert!(segments_from_states(&[]).is_empty());
    }

    /// 没见过的字也要有结果，不能空手而归 (整段按单字切)。
    #[test]
    fn unknown_chars_still_cut() {
        assert_eq!(cut("𠀀𠀁"), vec!["𠀀", "𠀁"]);
    }
}
