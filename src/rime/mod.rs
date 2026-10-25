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
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};

/// 压缩包文件本身的上限：方案包通常几十 MB，超过这个数的先拒绝再读。
const MAX_ZIP_BYTES: u64 = 128 * 1024 * 1024;
/// 解压目录里的所有权清单：只有带它、且包名对得上的目录才允许复用与替换。
const EXTRACT_MANIFEST: &str = ".extracted-by-intelligent-typer";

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
///
/// 先解到带随机后缀的临时目录，确认里面有可用码表、再换名成最终目录：中途失败
/// 不会留下半套文件，也不会先删掉上一次能用的解压结果。复用同名目录前要核对
/// 清单，只清理本程序为**同一个包**写下的目录 —— `a+b.zip` 与 `a_b.zip` 都会
/// 落成 `a_b`，不能互相删。
fn extract_package(path: &Path, dest_dir: &Path) -> Result<PathBuf> {
    let size = fs::metadata(path)
        .with_context(|| format!("读取压缩包信息失败: {}", path.display()))?
        .len();
    if size > MAX_ZIP_BYTES {
        bail!(
            "压缩包 {} 有 {:.1} MB，超过 {} MB 上限",
            path.display(),
            size as f64 / 1024.0 / 1024.0,
            MAX_ZIP_BYTES / 1024 / 1024
        );
    }
    let bytes = fs::read(path).with_context(|| format!("读取压缩包失败: {}", path.display()))?;
    let entries = read_zip(&bytes)?;
    fs::create_dir_all(dest_dir)
        .with_context(|| format!("创建方案目录失败: {}", dest_dir.display()))?;

    let dir_name = package_dir_name(path);
    let dest = dest_dir.join(&dir_name);
    let temp = unique_sibling(dest_dir, &dir_name, "tmp");
    let staged = (|| -> Result<PathBuf> {
        archive::extract_all(&entries, &temp)?;
        fs::write(temp.join(EXTRACT_MANIFEST), package_identity(path))
            .with_context(|| format!("写入解压清单失败: {}", temp.display()))?;
        // 先确认包里真有码表，再拿它替换上一次的解压结果。
        let found = schema::find_dict_in(&temp).ok_or_else(|| {
            anyhow!(
                "压缩包 {} 里没有找到可用的码表 (*.dict.yaml)",
                path.display()
            )
        })?;
        found
            .strip_prefix(&temp)
            .map(Path::to_path_buf)
            .map_err(|_| anyhow!("解压出的码表不在解压目录里: {}", found.display()))
    })();
    let relative = match staged {
        Ok(relative) => relative,
        Err(error) => {
            let _ = fs::remove_dir_all(&temp);
            return Err(error);
        }
    };

    if let Err(error) = replace_dir(&dest, &temp, path) {
        let _ = fs::remove_dir_all(&temp);
        return Err(error);
    }
    Ok(dest.join(relative))
}

/// 用暂存目录替换最终目录。旧目录先改名备份，换名失败时换回去，避免两头空。
fn replace_dir(dest: &Path, temp: &Path, source: &Path) -> Result<()> {
    let backup = if dest.exists() {
        ensure_manifest_matches(dest, source)?;
        let parent = dest.parent().unwrap_or(Path::new("."));
        let name = dest
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "schemas".into());
        let backup = unique_sibling(parent, &name, "old");
        fs::rename(dest, &backup)
            .with_context(|| format!("备份旧解压目录 {} 失败", dest.display()))?;
        Some(backup)
    } else {
        None
    };
    match fs::rename(temp, dest) {
        Ok(()) => {
            if let Some(backup) = backup {
                let _ = fs::remove_dir_all(backup);
            }
            Ok(())
        }
        Err(error) => {
            if let Some(backup) = backup {
                let _ = fs::rename(&backup, dest);
            }
            Err(anyhow!("替换解压目录 {} 失败: {error}", dest.display()))
        }
    }
}

/// 复用已有解压目录之前核对清单：必须是本程序写的，且属于同一个压缩包。
fn ensure_manifest_matches(dest: &Path, source: &Path) -> Result<()> {
    let identity = package_identity(source);
    match fs::read_to_string(dest.join(EXTRACT_MANIFEST)) {
        Ok(previous) if previous.trim() == identity => Ok(()),
        Ok(previous) => bail!(
            "解压目录 {} 已属于另一个压缩包 ({}), 请先改名或删除后再导入",
            dest.display(),
            previous.trim()
        ),
        Err(_) => bail!(
            "解压目录 {} 已存在且不是本程序创建的，请先改名或删除后再导入",
            dest.display()
        ),
    }
}

/// 压缩包的「身份」：只用文件名。同一个包换目录再导入仍认得出，而 `a+b.zip`
/// 与 `a_b.zip` 这种清洗后同名的不同包能区分开。
fn package_identity(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// 在 `parent` 下取一个不存在的临时目录名：`.` 开头 + 进程号 + 纳秒 + 序号。
fn unique_sibling(parent: &Path, name: &str, tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let mut seq = 0u32;
    loop {
        let candidate = parent.join(format!(
            ".{name}.{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        if !candidate.exists() {
            return candidate;
        }
        seq += 1;
    }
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

    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from("target")
            .join("test-extract")
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("建测试目录");
        dir
    }

    /// 复用解压目录前必须看到本程序写的清单，而且清单得属于同一个包。
    #[test]
    fn replacing_an_extracted_directory_requires_our_manifest() {
        let root = scratch("replace-dir");
        let dest = root.join("a_b");
        fs::create_dir_all(dest.join("old")).expect("建旧目录");
        let temp = root.join("temp");
        fs::create_dir_all(&temp).expect("建暂存目录");
        fs::write(temp.join("new.dict.yaml"), "x").expect("写新码表");
        let source = root.join("a_b.zip");
        fs::write(&source, b"zip").expect("写包名");

        // 没有清单：拒绝，旧目录与暂存目录都原样留着。
        let error = replace_dir(&dest, &temp, &source).expect_err("无清单要拒绝");
        assert!(error.to_string().contains("不是本程序创建"), "{error}");
        assert!(dest.join("old").is_dir());
        assert!(temp.join("new.dict.yaml").is_file());

        // 清单属于另一个压缩包：同样拒绝 (a+b.zip 与 a_b.zip 会落到同一个名字)。
        fs::write(dest.join(EXTRACT_MANIFEST), "other.zip").expect("写清单");
        let error = replace_dir(&dest, &temp, &source).expect_err("换包要拒绝");
        assert!(error.to_string().contains("另一个压缩包"), "{error}");

        // 清单对得上：替换成功，暂存目录换名成目标目录，旧备份被清掉。
        fs::write(dest.join(EXTRACT_MANIFEST), "a_b.zip").expect("写清单");
        replace_dir(&dest, &temp, &source).expect("同一个包可以复用");
        assert!(dest.join("new.dict.yaml").is_file());
        assert!(!temp.exists(), "暂存目录应当已经换名");
        assert!(!dest.join("old").exists(), "旧目录已被替换");
        let leftovers = fs::read_dir(&root)
            .expect("读测试目录")
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(".old-"))
            .count();
        assert_eq!(leftovers, 0, "备份目录要清干净");
        let _ = fs::remove_dir_all(&root);
    }

    /// 超大压缩包在 `fs::read` 之前就按文件大小拒绝，不会先读进内存。
    #[test]
    fn oversized_packages_are_rejected_before_reading() {
        let root = scratch("oversized");
        let zip = root.join("huge.zip");
        let file = fs::File::create(&zip).expect("建空文件");
        file.set_len(MAX_ZIP_BYTES + 1).expect("造稀疏大文件");
        let error = extract_package(&zip, &root.join("schemas")).expect_err("超大包要拒绝");
        assert!(error.to_string().contains("上限"), "{error}");
        let _ = fs::remove_dir_all(&root);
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
