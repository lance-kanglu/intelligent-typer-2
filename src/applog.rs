//! 轻量运行日志：写入 `%APPDATA%\intelligent-typer-2\app.log`。
//!
//! 只记关键事件 (启动、写盘失败、码表与 AI 请求失败、panic)，不做分级、不做
//! 日志窗口；文件超过 2 MB 时换一份 `app.log.1`，避免无限长。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// 超过这个大小就换一份新日志。
const LOG_MAX_BYTES: u64 = 2 * 1024 * 1024;

/// 日志写失败只在第一次走 stderr / 调试输出，避免每次都刷屏。
static FALLBACK_WARNED: AtomicBool = AtomicBool::new(false);

static LOG_PATH: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

/// 指定日志文件。已有文件超过上限时先备份成 `app.log.1`。
pub fn init(path: PathBuf) {
    let slot = LOG_PATH.get_or_init(|| Mutex::new(None));
    let Ok(mut guard) = slot.lock() else {
        return;
    };
    if fs::metadata(&path).is_ok_and(|meta| meta.len() > LOG_MAX_BYTES) {
        let backup = path.with_extension("log.1");
        let _ = fs::remove_file(&backup);
        let _ = fs::rename(&path, &backup);
    }
    *guard = Some(path);
}

/// 写一行日志 (自动补时间戳)。没有初始化时静默跳过。
pub fn write(message: &str) {
    let Some(slot) = LOG_PATH.get() else {
        return;
    };
    let Ok(guard) = slot.lock() else {
        return;
    };
    let Some(path) = guard.as_ref() else {
        return;
    };
    let line = format!(
        "[{}] {}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
        message
    );
    if let Err(error) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| file.write_all(line.as_bytes()))
    {
        // 日志是 release 下唯一的诊断渠道；它自己写不进去时，至少把原因送到
        // stderr 与调试输出 (没有控制台时只有 DebugView 能看到)，且只送一次。
        if !FALLBACK_WARNED.swap(true, Ordering::Relaxed) {
            let notice = format!("[日志写入失败] {error}；本行内容：{line}");
            let _ = std::io::stderr().write_all(notice.as_bytes());
            #[cfg(windows)]
            crate::platform::output_debug_string(&notice);
        }
    }
}

/// 安装 panic hook：先把 panic 写进日志，再交回原来的 hook。
///
/// release 构建没有控制台，日志是唯一能拿到现场的地方；debug 构建保留控制台，
/// 原 hook 仍会把回溯打到屏幕上。
pub fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|location| format!("{}:{}", location.file(), location.line()))
            .unwrap_or_else(|| "未知位置".into());
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|text| (*text).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "未知 panic".into());
        write(&format!("[PANIC] {payload} @ {location}"));
        default_hook(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一次测完写日志与 panic hook：两者共用全局路径，拆成两个测试会互相抢。
    #[test]
    fn writes_lines_and_captures_panics() {
        let path = std::env::temp_dir().join(format!(
            "intelligent-typer-2-applog-{}.log",
            std::process::id()
        ));
        let _ = fs::remove_file(&path);
        init(path.clone());
        write("测试日志：码表加载失败");
        install_panic_hook();
        let result = std::panic::catch_unwind(|| panic!("测试 panic"));
        assert!(result.is_err());

        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with('['), "每行以时间戳开头：{text}");
        assert!(text.contains("测试日志：码表加载失败"));
        assert!(text.contains("[PANIC]"), "panic 要写进日志：{text}");
        assert!(text.contains("测试 panic"));
        assert!(text.lines().count() >= 2, "日志应有两行：{text}");
    }
}
