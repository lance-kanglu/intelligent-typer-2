//! Rime 码表读取。
//!
//! 支持两种码表格式：
//! - Rime 词典文件 `*.dict.yaml`，即 `---` YAML 头 + `...` 之后以 Tab 分隔的
//!   `编码<TAB>文字[<TAB>权重]` 正文，例如小狼毫的五笔大字库。
//! - 通用纯文本码表 `*.txt`，每行 `编码<TAB>文字`，Tab 与空格均可作分隔符。
//!
//! 参考实现：librime 的 `src/rime/dict/dictionary.cc` 与 `dict_compiler.cc`，
//! 其正文部分同样按 `code \t text \t weight` 解析，本模块只取前两列。
//!
//! [`analysis`] 是建在索引之上的分析：码长分布、某一码长下词条的字形分类，以及
//! 按字数上限把词条机械拼成练习文章 —— 同样是纯逻辑，不碰界面。

pub mod analysis;
pub mod archive;
pub mod dict;
pub mod schema;

pub use archive::read_zip;
pub use dict::{DictStats, RimeDict, decode_text};

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};

/// 码表加载状态，用于状态栏与设置面板展示。
#[derive(Clone, Debug)]
pub enum DictStatus {
    None,
    Loading(String),
    Ready(DictStats),
    Failed(String),
}

impl DictStatus {
    /// 状态栏里的展示文案。
    pub fn label(&self) -> String {
        match self {
            DictStatus::None => "未加载码表".into(),
            DictStatus::Loading(p) => format!("正在加载 {p} …"),
            DictStatus::Ready(s) => {
                format!("{} · {} 条 · 最长 {} 码", s.name, s.entries, s.max_code_len)
            }
            DictStatus::Failed(e) => format!("码表加载失败：{e}"),
        }
    }
}

/// 把用户选中的路径变成一份真正要读的码表文件，并返回它的路径。
///
/// - `.dict.yaml` / `.txt` 通用码表：直接用。
/// - `.schema.yaml` 方案：按它 `translator` 的 `dictionary` 找同目录的码表。
/// - `.zip` 方案包：**完整解压**到 `dest_dir` 下的同名目录 (包里的码表会
///   `import_tables` 引用同包的别的文件，只留一张是打不开的)，再按包里的方案找
///   码表 —— 见 [`schema::find_dict_in`]。
///
/// 解析成功返回的这条路径就是「真正的 `.dict.yaml` 地址」，界面据此回填输入框
/// (见 `app::dict` 与 `FrameEffect::FillDictPath`)。
pub fn resolve_dict_source(path: &Path, dest_dir: &Path) -> Result<PathBuf> {
    if is_zip(path) {
        return extract_package(path, dest_dir);
    }
    if schema::is_schema_file(path) {
        return schema::dict_path_for_schema(path).ok_or_else(|| {
            anyhow!(
                "方案 {} 里没有能用的 translator.dictionary (或它指的码表不在同一个目录里)",
                path.display()
            )
        });
    }
    Ok(path.to_path_buf())
}

fn is_zip(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

/// 解压一个方案包并挑出要读的码表。
fn extract_package(path: &Path, dest_dir: &Path) -> Result<PathBuf> {
    let bytes = fs::read(path).with_context(|| format!("读取压缩包失败: {}", path.display()))?;
    let entries = read_zip(&bytes)?;
    fs::create_dir_all(dest_dir)
        .with_context(|| format!("创建方案目录失败: {}", dest_dir.display()))?;
    let dest = dest_dir.join(package_dir_name(path));
    // 同一个包再选一次时先清干净：上一次留下的文件可能干扰「按方案找码表」。
    if dest.exists() {
        fs::remove_dir_all(&dest)
            .with_context(|| format!("清理旧的解压目录失败: {}", dest.display()))?;
    }
    archive::extract_all(&entries, &dest)?;
    schema::find_dict_in(&dest).ok_or_else(|| {
        anyhow!(
            "压缩包 {} 里没有找到可用的码表 (*.dict.yaml)",
            path.display()
        )
    })
}

/// 解压目录名：压缩包文件名去掉扩展名，文件名里的非法字符换成下划线。
///
/// 只取文件名这一截 (`file_stem`)，再加一层保险：空名与全是点的名字 (`.` / `..`)
/// 一律退回固定的 `schemas` —— 解压目录必须落在 `dest_dir` 里面。
fn package_dir_name(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let cleaned: String = stem
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    if cleaned.is_empty() {
        "schemas".into()
    } else {
        cleaned.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dict_status_labels() {
        assert_eq!(DictStatus::None.label(), "未加载码表");
        assert_eq!(
            DictStatus::Loading("wubi.dict.yaml".into()).label(),
            "正在加载 wubi.dict.yaml …"
        );
        let stats = DictStats {
            name: "wubi".into(),
            entries: 98314,
            chars: 27542,
            words: 65138,
            max_code_len: 4,
        };
        assert_eq!(
            DictStatus::Ready(stats).label(),
            "wubi · 98314 条 · 最长 4 码"
        );
        assert_eq!(
            DictStatus::Failed("读取失败".into()).label(),
            "码表加载失败：读取失败"
        );
    }

    /// 真的解压一个方案包并装起来 (默认忽略，需 `--ignored` 才跑)。
    ///
    /// 用 `ITYPER_TEST_ZIP` 指定压缩包；没给就跳过 —— 方案包没有约定俗成的落点，
    /// 不像码表总在 `%APPDATA%\Rime` 下。解压目录用 `target/test-package/`。
    #[test]
    #[ignore = "需要本机有一个 Rime 方案压缩包"]
    fn resolves_a_real_schema_package() {
        let Ok(zip) = std::env::var("ITYPER_TEST_ZIP") else {
            eprintln!("跳过：没有设置 ITYPER_TEST_ZIP");
            return;
        };
        let zip = PathBuf::from(zip);
        if !zip.is_file() {
            eprintln!("跳过：找不到 {}", zip.display());
            return;
        }
        let dest = PathBuf::from("target/test-package");
        let started = std::time::Instant::now();
        let dict_path = resolve_dict_source(&zip, &dest).expect("解出码表");
        let extracted = started.elapsed();
        let dict = RimeDict::load(&dict_path).expect("加载码表");
        let stats = dict.stats();
        println!(
            "解压+定位 {:?} -> {}\n  加载 {:?}，{} 条编码，{} 个单字，{} 个词组，最长 {} 码",
            extracted,
            dict_path.display(),
            started.elapsed() - extracted,
            stats.entries,
            stats.chars,
            stats.words,
            stats.max_code_len
        );
        assert!(dict_path.is_file(), "返回的必须是真实存在的码表文件");
        assert!(stats.entries > 1000, "条目数偏少：{}", stats.entries);
    }
}
