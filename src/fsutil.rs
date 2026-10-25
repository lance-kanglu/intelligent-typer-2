//! 原子写盘：先写同目录的临时文件，落盘后再换名覆盖目标文件。
//!
//! 直接 `fs::write` 遇到中途崩溃或断电会留下半截 JSON，下次启动就把整份配置或
//! 那一篇文章读成损坏文件。这里统一改成「临时文件 + rename」：同一卷上的换名是
//! 原子的，读者要么看到旧版本，要么看到完整的新版本。

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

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

/// 覆盖写 `path`：内容先落到同目录的 `.名字.tmp`，`sync_all` 之后再换名。
///
/// 失败时会删掉临时文件，目标文件保持原样。
pub fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).with_context(|| format!("创建目录失败: {}", parent.display()))?;
    let tmp = temp_path(path);
    let result = write_then_rename(path, &tmp, contents);
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.with_context(|| format!("写入文件失败: {}", path.display()))
}

fn write_then_rename(path: &Path, tmp: &Path, contents: &str) -> Result<()> {
    let mut file = File::create(tmp)?;
    file.write_all(contents.as_bytes())?;
    // 先刷到磁盘再换名：换名之后只剩新文件，半截内容没有机会被看见。
    file.sync_all()?;
    drop(file);
    fs::rename(tmp, path)?;
    Ok(())
}

/// 同目录下的临时文件名：`.config.json.tmp`。
fn temp_path(path: &Path) -> PathBuf {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut name = OsString::from(".");
    if let Some(file_name) = path.file_name() {
        name.push(file_name);
    }
    name.push(".tmp");
    parent.join(name)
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

    #[test]
    fn write_atomic_creates_and_replaces_the_file() {
        let dir = temp_dir("replace");
        let path = dir.join("config.json");
        write_atomic(&path, "{\"version\":1}").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"version\":1}");
        write_atomic(&path, "{\"version\":2}").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"version\":2}");
        assert!(!temp_path(&path).exists(), "换名后不该留下临时文件");
    }

    /// 写入失败时目标文件保持上一版的完整内容，临时文件也要清掉。
    #[test]
    fn a_failed_write_keeps_the_previous_version() {
        let dir = temp_dir("failure");
        let path = dir.join("article.json");
        write_atomic(&path, "{\"title\":\"旧版\"}").unwrap();
        // 用同名目录占住临时文件路径，让 `File::create` 必定失败。
        let tmp = temp_path(&path);
        fs::create_dir(&tmp).unwrap();

        assert!(write_atomic(&path, "{\"title\":\"新版\"}").is_err());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\"title\":\"旧版\"}",
            "写一半失败时原文件必须还是完整的上一版"
        );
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
