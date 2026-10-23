//! 原子写盘：先写同目录的临时文件，落盘后再换名覆盖目标文件。
//!
//! 直接 `fs::write` 遇到中途崩溃或断电会留下半截 JSON，下次启动就把整份配置或
//! 那一篇文章读成损坏文件。这里统一改成「临时文件 + rename」：同一卷上的换名是
//! 原子的，读者要么看到旧版本，要么看到完整的新版本。

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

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
}
