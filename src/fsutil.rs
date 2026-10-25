//! 原子写盘：先写同目录的临时文件，落盘后再换名覆盖目标文件。
//!
//! 直接 `fs::write` 遇到中途崩溃或断电会留下半截 JSON，下次启动就把整份配置或
//! 那一篇文章读成损坏文件。这里统一改成「临时文件 + rename」：同一卷上的换名是
//! 原子的，读者要么看到旧版本，要么看到完整的新版本。

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};

/// 校验「要拼进路径的名字」：只接受相对路径里的普通段。
///
/// 拒绝空名字、控制字符、冒号 (盘符与备用流)，以及 `Path::components` 里除
/// `Normal` 之外的一切 —— 也就是 `..` 段、`.` 段、根目录与前导分隔符
/// (`\evil`、`/evil`)、盘符 (`C:x`) 与 UNC 前缀 (`\\srv\share\x`)。
///
/// 相对子目录是合法的：rime 的 `dictionary` / `import_tables` 会写
/// `cn_dicts/8105` 这种带子目录的名字。带分隔符不等于越界，拼完再由
/// [`checked_join`] 断言结果仍在目录里。
pub fn safe_name_component(name: &str) -> Result<()> {
    if name.is_empty() {
        bail!("路径名不能为空");
    }
    if name.chars().any(char::is_control) {
        bail!("路径名 {name:?} 含控制字符");
    }
    if name.contains(':') {
        bail!("路径名 {name:?} 含冒号");
    }
    for component in Path::new(name).components() {
        match component {
            Component::Normal(part) if !part.is_empty() => {}
            _ => bail!("路径名 {name:?} 不能是绝对路径，也不能含 `.` / `..` 段"),
        }
    }
    Ok(())
}

/// 校验名字再拼到 `dir` 下，并确认拼出来的路径仍在 `dir` 里。
///
/// 越界或名字非法时写一条 `applog` 再返回错误：这类名字来自磁盘上的码表与方案
/// (第三方方案包), 静默跳过会让人以为「码表就是加载不了」。
pub fn checked_join(dir: &Path, name: &str) -> Result<PathBuf> {
    let path = match safe_name_component(name) {
        Ok(()) => dir.join(name),
        Err(error) => {
            report_unsafe_name(dir, name, &error);
            return Err(error);
        }
    };
    if !path.starts_with(dir) {
        let message = anyhow::anyhow!(
            "路径名 {name:?} 拼出了目录 {} 之外：{}",
            dir.display(),
            path.display()
        );
        crate::applog::write(&format!("[错误] {message}"));
        return Err(message);
    }
    Ok(path)
}

fn report_unsafe_name(dir: &Path, name: &str, error: &anyhow::Error) {
    crate::applog::write(&format!(
        "[错误] 拒绝可疑路径名 {name:?} (目录 {}): {error}",
        dir.display()
    ));
}

/// 进程内的临时文件序号：同一进程里并发写同一目标时靠它错开。
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 覆盖写 `path`：内容先落到同目录的临时文件，`sync_all` 之后再换名。
///
/// 临时文件名带进程号、纳秒与进程内序号，并用 `create_new` 抢占：两个实例同时
/// 写同一目标时各写各的临时文件，不会在同一份内容上交错；名字被外部占住时
/// 换下一个序号重试。失败时会删掉临时文件，目标文件保持原样。
pub fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    let parent = parent_of(path);
    fs::create_dir_all(parent).with_context(|| format!("创建目录失败: {}", parent.display()))?;
    let (file, tmp) = create_temp(path)?;
    let result = write_then_rename(path, &tmp, file, contents);
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.with_context(|| format!("写入文件失败: {}", path.display()))
}

/// 在目标同目录独占创建一个临时文件；名字被占用时换下一个序号重试。
fn create_temp(path: &Path) -> Result<(File, PathBuf)> {
    let parent = parent_of(path);
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    for _ in 0..16 {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let tmp = parent.join(format!(
            ".{file_name}.{}-{nanos}-{seq}.tmp",
            std::process::id()
        ));
        match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(file) => return Ok((file, tmp)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("创建临时文件失败: {}", tmp.display()));
            }
        }
    }
    bail!("临时文件名连续被占用，无法写入 {}", path.display())
}

fn write_then_rename(path: &Path, tmp: &Path, mut file: File, contents: &str) -> Result<()> {
    file.write_all(contents.as_bytes())?;
    // 先刷到磁盘再换名：换名之后只剩新文件，半截内容没有机会被看见。
    file.sync_all()?;
    drop(file);
    fs::rename(tmp, path)?;
    Ok(())
}

fn parent_of(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "intelligent-typer-2-fsutil-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn temp_files(dir: &Path) -> Vec<PathBuf> {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "tmp"))
            .collect()
    }

    #[test]
    fn write_atomic_creates_and_replaces_the_file() {
        let dir = temp_dir("replace");
        let path = dir.join("config.json");
        write_atomic(&path, "{\"version\":1}").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"version\":1}");
        write_atomic(&path, "{\"version\":2}").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"version\":2}");
        assert!(temp_files(&dir).is_empty(), "换名后不该留下临时文件");
    }

    /// 写入失败时目标文件保持上一版的完整内容，临时文件也要清掉。
    #[test]
    fn a_failed_write_keeps_the_previous_version() {
        let dir = temp_dir("failure");
        let path = dir.join("article.json");
        write_atomic(&path, "{\"title\":\"旧版\"}").unwrap();
        // 只读目标让最后的 rename 失败：临时文件写得完，但换不上去。
        let original = fs::metadata(&path).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&path, readonly).unwrap();

        assert!(write_atomic(&path, "{\"title\":\"新版\"}").is_err());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\"title\":\"旧版\"}",
            "写一半失败时原文件必须还是完整的上一版"
        );
        assert!(temp_files(&dir).is_empty(), "失败后临时文件要清掉");
        fs::set_permissions(&path, original).unwrap();
    }

    /// 并发写同一路径：各写各的临时文件，最后落盘的一定是完整 JSON，不会交错。
    #[test]
    fn concurrent_writes_leave_a_valid_file() {
        let dir = temp_dir("concurrent");
        let path = dir.join("config.json");
        write_atomic(&path, "{}").unwrap();
        let mut handles = Vec::new();
        for writer in 0..8 {
            let path = path.clone();
            handles.push(std::thread::spawn(move || {
                for round in 0..50 {
                    write_atomic(&path, &format!("{{\"writer\":{writer},\"round\":{round}}}"))
                        .unwrap();
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        let text = fs::read_to_string(&path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(value["writer"].is_number(), "{text}");
        assert!(value["round"].is_number(), "{text}");
        assert!(temp_files(&dir).is_empty(), "并发写也不许留临时文件");
    }

    /// 会拼出目录之外的名字全部拒绝；rime 那种带子目录的相对名字照常通过。
    #[test]
    fn unsafe_names_are_rejected() {
        for name in [
            "",
            "\\evil",
            "/evil",
            "\\\\srv\\share\\x",
            "..\\x",
            "../x",
            "a:b",
            "C:\\x",
            "a/../../b",
            ".",
            "a\u{0}b",
        ] {
            assert!(safe_name_component(name).is_err(), "{name:?} 应当被拒绝");
        }
        for name in ["cn_dicts/8105", "sub\\extra_b", "wubi", "extra_a.dict.yaml"] {
            assert!(safe_name_component(name).is_ok(), "{name:?} 是合法相对路径");
        }
    }

    /// 拼接之后再断言一次：合法名字拼出来仍在目录里；非法名字直接拒绝。
    #[test]
    fn checked_join_keeps_the_result_inside_the_directory() {
        let dir = temp_dir("checked-join");
        let joined = checked_join(&dir, "cn_dicts/8105.dict.yaml").unwrap();
        assert!(joined.starts_with(&dir));
        assert_eq!(joined, dir.join("cn_dicts/8105.dict.yaml"));

        assert!(checked_join(&dir, "..\\outside.json").is_err());
        assert!(checked_join(&dir, "\\absolute").is_err());
    }
}
