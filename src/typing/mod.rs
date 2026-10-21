//! 打字引擎：把输入框里的文字转换成「已打 / 打错 / 当前」的逐字状态与统计数据。

pub mod activity;
pub mod engine;
pub mod keys;
pub mod stats;

pub use activity::pause_and_refocus;
pub use engine::{CharState, HintMode, Session};
pub use keys::{KeyKind, classify};
pub use stats::format_duration;
