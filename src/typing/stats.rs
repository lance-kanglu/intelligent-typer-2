//! 跟打统计。
//!
//! 两套账，来源不同，别混：
//!
//! - **按位置**：正确率 = 非空白正确 / (非空白正确 + 打错)，错误次数 = 已判定过的
//!   错误位置数。判定时机由引擎决定 (见 `Session::sync_from_text`)。**打对的空白
//!   位置不算「打对了一个字」**：空格与全角空格这类位置自己打上去就行，不进
//!   [`TypingStats::correct_chars`]，与「自动空格」开着还是关着无关；打错一个空白
//!   位置仍照常算错误位置。
//! - **按真实按键**：`keys` / `backspaces` 是界面旁听按键数出来的 (见
//!   [`crate::typing::keys`])，不再拿上屏文字的长度来推。
//!
//! 界面上带 `*` 的指标都出自第二套账：[`TypingStats::keystrokes`] (实按键 + 退格)
//! 是它的唯一分子 —— 「击键」= 它 / 分钟，「码长」= 它 / 正确字数。

use std::time::Duration;

/// 一次练习过程中的累计计数。
#[derive(Clone, Debug, Default)]
pub struct TypingStats {
    /// 实按键数：按下去会在屏幕上输入文字的键，**不含空格与回车** (见
    /// [`crate::typing::keys::classify`])。
    pub keys: u64,
    /// 退格键击数。
    pub backspaces: u64,
    /// 已经判定过的错误位置数。
    pub error_positions: u64,
    /// 已经打对的位置数，**不含空白位置** (见本模块开头)。
    pub correct_chars: u64,
    /// 当前仍然打错的位置数。
    pub wrong_chars: u64,
}

impl TypingStats {
    /// 总击键 = 实按键 + 退格键。退格也是用户真按下的一键，所以算进来；
    /// 「击键」与「码长」的分子都是它。
    pub fn keystrokes(&self) -> u64 {
        self.keys + self.backspaces
    }
}

// 常错字词不在这里累计：它由 `Session::error_units` 按「已判定过的错误位置」
// 现算现取 (见 `typing::engine`)，所以只记录位置，不记录每个字/词错了几次。

/// 已经换算成速率 / 百分比的展示指标。
#[derive(Clone, Copy, Debug, Default)]
pub struct Metrics {
    pub elapsed: Duration,
    /// 速度：正确字数 / 分钟。
    pub cpm: f32,
    /// 击键：总击键 / 分钟。用于看**原始输入速度** —— 同一句话，全拼一定比五笔
    /// 多很多击键，两者的速度 (字/分) 却可以一样。
    pub kpm: f32,
    /// 码长：总击键 / 正确字数 —— 平均打对一个字按了几下键，直接体现输入法效率。
    pub code_len: f32,
    pub accuracy: f32,
    pub error_rate: f32,
    /// 回改率：退格 / 总击键。
    pub backspace_rate: f32,
    pub correct_chars: u64,
    pub backspaces: u64,
    /// 错误次数：已判定过的错误位置数。
    pub error_keys: u64,
    pub keystrokes: u64,
    /// 进度百分比。
    pub progress: f32,
}

impl Metrics {
    /// `pos` 是当前待打位置 ([`crate::typing::engine::Session::pos`])：进度按它算，
    /// **不是**「用户敲出来的字符数」—— 开了自动空格时它会越过程序补上的空白。
    pub fn compute(stats: &TypingStats, elapsed: Duration, pos: usize, total_chars: usize) -> Self {
        let minutes = elapsed.as_secs_f64() / 60.0;
        let progress = if total_chars == 0 {
            0.0
        } else {
            (pos as f32 / total_chars as f32).clamp(0.0, 1.0)
        };
        let judged = stats.correct_chars + stats.wrong_chars;
        let mut m = Metrics {
            elapsed,
            accuracy: if judged == 0 {
                1.0
            } else {
                stats.correct_chars as f32 / judged as f32
            },
            error_rate: if judged == 0 {
                0.0
            } else {
                stats.wrong_chars as f32 / judged as f32
            },
            correct_chars: stats.correct_chars,
            backspaces: stats.backspaces,
            error_keys: stats.error_positions,
            keystrokes: stats.keystrokes(),
            progress,
            ..Default::default()
        };
        if minutes > 0.0 {
            m.cpm = stats.correct_chars as f32 / minutes as f32;
            m.kpm = m.keystrokes as f32 / minutes as f32;
        }
        if stats.correct_chars > 0 {
            // 分子就是总击键 (实按键 + 退格)，与「击键」同一个数 —— 分母只数打对的
            // 非空白位置 (空格不占码，自动补进去的也不算)。
            m.code_len = m.keystrokes as f32 / stats.correct_chars as f32;
        }
        if m.keystrokes > 0 {
            m.backspace_rate = stats.backspaces as f32 / m.keystrokes as f32;
        }
        m
    }
}

/// 把时长格式化成 `mm:ss`。
pub fn format_duration(d: Duration) -> String {
    let total = d.as_secs();
    format!("{:02}:{:02}", total / 60, total % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats() -> TypingStats {
        TypingStats {
            keys: 100,
            backspaces: 10,
            error_positions: 4,
            correct_chars: 90,
            wrong_chars: 10,
        }
    }

    #[test]
    fn keystrokes_add_backspaces() {
        assert_eq!(stats().keystrokes(), 110);
    }

    #[test]
    fn metrics_handle_zero_input() {
        let m = Metrics::compute(&TypingStats::default(), Duration::ZERO, 0, 10);
        assert_eq!(m.cpm, 0.0);
        assert_eq!(m.accuracy, 1.0);
        assert_eq!(m.error_rate, 0.0);
        assert_eq!(m.progress, 0.0);
    }

    /// 位置越过总字数时进度封在 100%，总字数为 0 时不除零。
    #[test]
    fn metrics_progress_clamps_past_the_end() {
        let at_end = Metrics::compute(&TypingStats::default(), Duration::ZERO, 5, 5);
        assert_eq!(at_end.progress, 1.0);
        let past_end = Metrics::compute(&TypingStats::default(), Duration::ZERO, 9, 5);
        assert_eq!(past_end.progress, 1.0, "越过末尾也只显示 100%");
        let empty = Metrics::compute(&TypingStats::default(), Duration::ZERO, 0, 0);
        assert_eq!(empty.progress, 0.0, "空文章不能除零");
    }

    #[test]
    fn metrics_use_position_counts() {
        let m = Metrics::compute(&stats(), Duration::from_secs(60), 100, 200);
        assert!((m.accuracy - 0.9).abs() < 1e-6);
        assert!((m.error_rate - 0.1).abs() < 1e-6);
        assert_eq!(m.error_keys, 4);
        assert!((m.cpm - 90.0).abs() < 1e-6);
        assert!((m.kpm - 110.0).abs() < 1e-6);
        assert!((m.backspace_rate - 10.0 / 110.0).abs() < 1e-6);
        assert!((m.progress - 0.5).abs() < 1e-6);
    }

    /// 码长的分子是**总击键** (实按键 + 退格)：75 个正确字、100 个实按键、25 次退格
    /// → 125 / 75 ≈ 1.67，不是 100 / 75。
    #[test]
    fn average_code_length_uses_the_keystroke_total() {
        let s = TypingStats {
            keys: 100,
            backspaces: 25,
            correct_chars: 75,
            ..Default::default()
        };
        let m = Metrics::compute(&s, Duration::from_secs(60), 75, 75);
        assert!((m.code_len - 125.0 / 75.0).abs() < 1e-6);
        assert!((m.kpm - 125.0).abs() < 1e-6, "退格也算进击键");
    }

    /// 用时格式化成 `mm:ss`，分钟不设上限 (65 分钟就写 65:00)。
    #[test]
    fn durations_format_as_mm_ss() {
        assert_eq!(format_duration(Duration::ZERO), "00:00");
        assert_eq!(format_duration(Duration::from_secs(65)), "01:05");
        assert_eq!(format_duration(Duration::from_secs(65 * 60)), "65:00");
    }
}
