//! 方案文件 (`*.schema.yaml`) 与方案压缩包：从方案里找出该载入的那张码表。
//!
//! 一条 Rime 方案把「怎么打字」与「有哪些字词」分在两处：`*.schema.yaml` 的
//! 顶层 `translator` 声明 `dictionary` (码表的名字)，真正的条目在 `<名字>.dict.yaml`
//! 里。所以用户无论是选了一个方案文件、还是一个方案压缩包，最后都要落到那张
//! 码表上 —— 这段推导就是干这个的 ([`dict_path_for_schema`] / [`find_dict_in`])。
//!
//! 自动探测 (跟着 `default.custom.yaml` 的 `schema_list` 走) 用的是同一套推导，
//! 见 [`crate::config::Config::guess_dict_path`]。

use std::fs;
use std::path::{Path, PathBuf};

use crate::rime::dict::{decode_text, strip_yaml_comment, unquote};

/// 读一个小配置文件：读不到 (不存在 / 没权限) 就当没有。
pub(crate) fn read_text(path: &Path) -> Option<String> {
    fs::read(path).ok().map(|raw| decode_text(&raw))
}

/// 从一份 `*.schema.yaml` 的文本里取顶层 `translator` 的 `dictionary`。
///
/// 只看顶层 `translator` 块里的那个键：`reverse_lookup` 一类的块里也有
/// `dictionary`，这里要的是译者用来查码表的那一张。支持行内写法
/// `translator: {dictionary: x}`，嵌套子块里的同名键不算。
pub fn dictionary_name(text: &str) -> Option<String> {
    let mut in_translator = false;
    let mut translator_indent = 0usize;
    for raw in text.lines() {
        let line = strip_yaml_comment(raw).trim_end();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed == "---" {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if indent == 0 {
            in_translator = false;
            // 顶层键：只有 `translator` 块里的 `dictionary` 才算数。
            let Some((key, value)) = trimmed.split_once(':') else {
                continue;
            };
            if key.trim() != "translator" {
                continue;
            }
            // 行内写法 `translator: {dictionary: x}`。
            let value = value.trim();
            if value.starts_with('{') && value.ends_with('}') {
                for pair in value[1..value.len() - 1].split(',') {
                    let Some((k, v)) = pair.split_once(':') else {
                        continue;
                    };
                    if k.trim() == "dictionary" {
                        let name = unquote(v.trim());
                        if !name.is_empty() {
                            return Some(name);
                        }
                    }
                }
                continue;
            }
            in_translator = true;
            translator_indent = indent;
            continue;
        }
        if !in_translator {
            continue;
        }
        // 嵌套子块里的 `dictionary` 不算：只认 translator 下第一层的。
        if indent > translator_indent + 2 {
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        if key.trim() != "dictionary" {
            continue;
        }
        let name = unquote(value.trim());
        if !name.is_empty() {
            return Some(name);
        }
    }
    None
}

/// 一份方案文件指向的码表：`<方案同目录>/<dictionary>.dict.yaml`，文件真在才返回。
///
/// librime 按方案文件所在目录找码表，`dictionary` 写的是名字 (也可能带子目录，
/// 例如 rime_frost 一系的 `cn_dicts/8105`)，所以一律交给 `join` 去拼。名字来自
/// 第三方方案包，必须先过 [`crate::fsutil::checked_join`]：绝对路径、`..` 与
/// UNC 前缀都会把路径拼到方案目录之外，探测 `is_file()` 甚至会出网。
pub fn dict_path_for_schema(schema_path: &Path) -> Option<PathBuf> {
    let text = read_text(schema_path)?;
    let name = dictionary_name(&text)?;
    let name = match name.strip_suffix(".dict.yaml") {
        Some(stem) => stem.to_string(),
        None => name,
    };
    let dir = schema_path.parent().unwrap_or(Path::new("."));
    let path = match crate::fsutil::checked_join(dir, &format!("{name}.dict.yaml")) {
        Ok(path) => path,
        Err(error) => {
            crate::applog::write(&format!(
                "[错误] 方案 {} 的 translator.dictionary {:?} 非法：{error}",
                schema_path.display(),
                name
            ));
            return None;
        }
    };
    path.is_file().then_some(path)
}

/// 在解压出来的方案包里挑出该载入的那张码表。
///
/// 三级，越靠前越准：
/// 1. 包自己的 `default.custom.yaml` 里 `schema_list` 排第一的方案 (方案包常常带着
///    它，用户在「输入法设定」里勾的就是它) —— 与自动探测那条链是同一个思路；
/// 2. 按文件名顺序试包里的每个 `*.schema.yaml`：一个包里常有好几份方案 (rime_frost
///    的双拼变体、本仓库测试用的 86 / 98 / 新世纪三套就是)，它们指的往往是同一张码表；
/// 3. 方案一个都推不出来时，退到「体积最大的 `*.dict.yaml`」。
pub fn find_dict_in(root: &Path) -> Option<PathBuf> {
    let files = files_under(root);
    // 包里的 `default.custom.yaml` 可能就在根上，也可能在包的顶层文件夹里 (方案包
    // 多是后者)，所以在整个解压目录里找 —— 路径已排序，找到的就是确定的那一份。
    let preferred = files
        .iter()
        .find(|path| is_named(path, "default.custom.yaml"))
        .and_then(|default| read_text(default))
        .and_then(|text| first_schema_id(&text))
        .and_then(|name| schema_file_named(&files, &name))
        .and_then(|schema| dict_path_for_schema(&schema));
    if preferred.is_some() {
        return preferred;
    }
    for schema in files.iter().filter(|path| is_schema_file(path)) {
        if let Some(dict) = dict_path_for_schema(schema) {
            return Some(dict);
        }
    }
    largest_dict_in_tree(root)
}

/// `default.custom.yaml` 里 `schema_list` 的第一个方案 id。
///
/// 小狼毫把它写在 `patch:` 下面 (用户在「输入法设定」里勾出来的就是这个形状)，
/// 也有人直接写顶层 —— 这里不看层级，只认 `schema_list` 后面的第一项，因为那一项
/// 才是用户在设定里选的方案。
pub fn first_schema_id(text: &str) -> Option<String> {
    // `schema_list` 那一行的缩进；块级列表的项跟在它后面。
    let mut list_indent: Option<usize> = None;
    for raw in text.lines() {
        let line = strip_yaml_comment(raw).trim_end();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed == "---" {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if let Some(key_indent) = list_indent {
            // `- schema: x` / `- {schema: x}` / `- x`，只认第一项 —— 首项写坏时
            // 不该静默落到第二项 (那可能装上用户没选的方案)。
            if let Some(item) = trimmed.strip_prefix("- ") {
                return schema_item(item);
            }
            // 又回到 `schema_list` 这一层，说明列表到此为止且没有可用项。
            if indent <= key_indent {
                return None;
            }
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        if key.trim() != "schema_list" {
            continue;
        }
        let value = value.trim();
        if value.is_empty() {
            list_indent = Some(indent);
        } else if let Some(inner) = value.strip_prefix('[') {
            // 行内列表 `schema_list: [{schema: wubi86}, …]`，同样只取第一项。
            let first = inner
                .trim_end_matches(']')
                .split(',')
                .next()
                .unwrap_or_default()
                .trim();
            if first.is_empty() {
                return None;
            }
            return schema_item(first);
        }
    }
    None
}

/// 列表项里的方案 id：`- schema: x`、`- {schema: x}` 或裸的 `- x`。
fn schema_item(item: &str) -> Option<String> {
    let item = item
        .trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .trim();
    let value = match item.split_once(':') {
        Some((key, value)) if key.trim() == "schema" => value,
        // 写了别的键 (例如 `- name: x`) 就不是方案项。
        Some(_) => return None,
        None => item,
    };
    let id = unquote(value.trim());
    (!id.is_empty()).then_some(id)
}

/// `files` 里名字是 `<方案>.schema.yaml` 的那一个。
fn schema_file_named(files: &[PathBuf], schema: &str) -> Option<PathBuf> {
    let want = format!("{}.schema.yaml", schema.to_lowercase());
    files
        .iter()
        .find(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().to_lowercase() == want)
        })
        .cloned()
}

/// 目录这一层里体积最大的 `*.dict.yaml` (不往下走子目录)。
pub fn largest_dict_in_dir(root: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(root).ok()?;
    largest(entries.flatten().map(|entry| {
        let path = entry.path();
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        (path, size)
    }))
}

/// 目录 (含子目录) 里体积最大的 `*.dict.yaml`。
pub fn largest_dict_in_tree(root: &Path) -> Option<PathBuf> {
    let sizes = files_under(root)
        .into_iter()
        .map(|path| {
            let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            (path, size)
        })
        .collect::<Vec<_>>();
    largest(sizes.into_iter())
}

/// 挑出体积最大的那张码表：`(路径, 体积)` 里认 `*.dict.yaml` 的那个，大的赢。
fn largest(entries: impl Iterator<Item = (PathBuf, u64)>) -> Option<PathBuf> {
    let mut best: Option<(PathBuf, u64)> = None;
    for (path, size) in entries {
        if !is_dict_file(&path) {
            continue;
        }
        if best.as_ref().is_none_or(|(_, best_size)| size > *best_size) {
            best = Some((path, size));
        }
    }
    best.map(|(path, _)| path)
}

/// 目录下的全部文件 (含子目录，路径已排序)。
///
/// 排序是为了让「取第一个能推出的方案」是确定的 —— 方案包的条目顺序取决于压缩
/// 时的写入顺序，不该由它决定载入哪张码表。
fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    collect_files(root, &mut out);
    out.sort();
    out
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// 文件名以 `.dict.yaml` 结尾 (大小写不敏感)。
fn is_dict_file(path: &Path) -> bool {
    has_suffix(path, ".dict.yaml")
}

/// 文件名以 `.schema.yaml` 结尾 (大小写不敏感)。
pub(crate) fn is_schema_file(path: &Path) -> bool {
    has_suffix(path, ".schema.yaml")
}

fn has_suffix(path: &Path, suffix: &str) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().to_lowercase().ends_with(suffix))
}

/// 文件名是不是 `name` (大小写不敏感)。
fn is_named(path: &Path, name: &str) -> bool {
    path.file_name()
        .is_some_and(|file| file.to_string_lossy().to_lowercase() == name.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 造一个临时的 Rime 目录：`target/test-rime-schema/<pid>` —— 真实的
    /// `%APPDATA%` 不碰 (与 `config` 那边的探测用例同一个套路)。
    fn scratch_dir(name: &str) -> PathBuf {
        let dir = PathBuf::from("target/test-rime-schema")
            .join(std::process::id().to_string())
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("建临时目录");
        dir
    }

    /// 自动探测第一步：`default.custom.yaml` 的 `schema_list` 只取第一项。
    ///
    /// 小狼毫在「输入法设定」里勾出来的就是 `patch:` 下面这个块级列表，第一项是当前
    /// 方案；行内列表与裸名字两种写法也一并认，省得用户手改过就找不到。
    #[test]
    fn schema_list_picks_the_first_schema() {
        let custom = "# 小狼毫的设定\npatch:\n  schema_list:\n    - schema: wubi_large\n    - schema: luna_pinyin\n  style/color_scheme: dark\n";
        assert_eq!(first_schema_id(custom).as_deref(), Some("wubi_large"));

        // 行内列表、带引号、裸名字、以及列表项比键还靠左 (YAML 允许) 的写法。
        assert_eq!(
            first_schema_id("patch:\n  schema_list: [{schema: rime_frost}, {schema: wubi86}]\n")
                .as_deref(),
            Some("rime_frost")
        );
        assert_eq!(
            first_schema_id("patch:\n  schema_list:\n    - schema: 'wubi86'  # 86 版\n").as_deref(),
            Some("wubi86")
        );
        assert_eq!(
            first_schema_id("patch:\n  schema_list:\n  - wubi86\n  - luna_pinyin\n").as_deref(),
            Some("wubi86")
        );
        // 注释里的 `schema_list` 不算，列表空着也不算；没有这个键同样没有结果。
        assert_eq!(first_schema_id("# schema_list:\n"), None);
        assert_eq!(first_schema_id("patch:\n  schema_list: []\n"), None);
        assert_eq!(
            first_schema_id("patch:\n  schema_list:\n  style/color_scheme: dark\n"),
            None
        );
        assert_eq!(
            first_schema_id("patch:\n  other_list:\n    - schema: x\n"),
            None
        );
    }

    /// `first_schema_id` 只认第一项 —— 首项写坏时不该静默落到第二项。
    #[test]
    fn schema_list_does_not_fall_through_a_broken_first_item() {
        // 第一项写坏 (`- name: x` 不是方案项)，第二项能解析 —— 仍应返回 None。
        assert_eq!(
            first_schema_id(
                "patch:\n  schema_list:\n    - name: not_a_schema\n    - schema: wubi86\n"
            ),
            None,
            "首项坏了就是 None，不落第二项"
        );
    }

    /// 只认顶层 `translator` 里的 `dictionary`：`reverse_lookup` 一类块里也有
    /// 同名的键 (反查用的笔画表)，抓错了就会去加载一张完全不相干的码表。
    #[test]
    fn schema_translator_names_the_dict_file() {
        let schema = "schema:\n  schema_id: wubi_large\n  name: 五笔大字库\ntranslator:\n  dictionary: wubi_large\n  prism: wubi_large\n";
        assert_eq!(dictionary_name(schema).as_deref(), Some("wubi_large"));

        let with_lookup =
            "translator:\n  dictionary: rime_frost\nreverse_lookup:\n  dictionary: stroke\n";
        assert_eq!(dictionary_name(with_lookup).as_deref(), Some("rime_frost"));
        assert_eq!(
            dictionary_name("reverse_lookup:\n  dictionary: stroke\n").as_deref(),
            None
        );
        assert_eq!(
            dictionary_name("translator:\n  dictionary: cn_dicts/8105\n").as_deref(),
            Some("cn_dicts/8105")
        );
        assert_eq!(
            dictionary_name("translator:\n  enable_completion: true\n"),
            None
        );
    }

    /// `dictionary_name` 认行内写法 `translator: {dictionary: x}`，嵌套子块里的
    /// 同名键不算。
    #[test]
    fn dictionary_name_handles_inline_and_nested_blocks() {
        // 行内写法。
        assert_eq!(
            dictionary_name("translator: {dictionary: wubi86}").as_deref(),
            Some("wubi86")
        );
        // 嵌套子块里的 `dictionary` 不算 (只认 translator 下第一层)。
        assert_eq!(
            dictionary_name(
                "translator:\n  enable_completion: true\n  nested:\n    dictionary: wrong\n"
            )
            .as_deref(),
            None
        );
        // 第一层的算数。
        assert_eq!(
            dictionary_name("translator:\n  dictionary: right\n  nested:\n    dictionary: wrong\n")
                .as_deref(),
            Some("right")
        );
    }

    /// 方案里的 `dictionary` 来自第三方包：绝对路径、`..` 与 UNC 前缀不能拼到目录外。
    #[test]
    fn schema_rejects_dictionary_names_outside_its_directory() {
        let dir = scratch_dir("escape-schema");
        for name in ["\\evil", "/evil", "\\\\srv\\share\\x", "..\\x", "a:b"] {
            let schema = dir.join("evil.schema.yaml");
            fs::write(&schema, format!("translator:\n  dictionary: {name}\n")).expect("写方案");
            assert_eq!(
                dict_path_for_schema(&schema),
                None,
                "{name:?} 不能被拼成码表路径"
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// 方案文件按自己的目录找码表，带子目录的名字也照拼；码表不在就不算找到。
    #[test]
    fn schema_points_at_the_dict_next_to_it() {
        let dir = scratch_dir("by-schema");
        fs::write(
            dir.join("wubi_test.schema.yaml"),
            "translator:\n  dictionary: wubi_test\n",
        )
        .expect("写方案");
        assert_eq!(
            dict_path_for_schema(&dir.join("wubi_test.schema.yaml")),
            None,
            "码表还没写，推不出来"
        );

        fs::write(
            dir.join("wubi_test.dict.yaml"),
            "---\nname: wubi_test\n...\n",
        )
        .expect("写码表");
        assert_eq!(
            dict_path_for_schema(&dir.join("wubi_test.schema.yaml")),
            Some(dir.join("wubi_test.dict.yaml"))
        );

        // 方案里已经写成带扩展名的名字也认。
        fs::write(
            dir.join("full.schema.yaml"),
            "translator:\n  dictionary: wubi_test.dict.yaml\n",
        )
        .expect("写方案");
        assert_eq!(
            dict_path_for_schema(&dir.join("full.schema.yaml")),
            Some(dir.join("wubi_test.dict.yaml"))
        );

        // 子目录里的码表照常认 (rime_frost 的 `cn_dicts/8105` 就是这种写法)。
        fs::create_dir_all(dir.join("cn_dicts")).expect("建码表子目录");
        fs::write(dir.join("cn_dicts/sub.dict.yaml"), "---\nname: sub\n...\n")
            .expect("写子目录码表");
        fs::write(
            dir.join("sub.schema.yaml"),
            "translator:\n  dictionary: cn_dicts/sub\n",
        )
        .expect("写方案");
        assert_eq!(
            dict_path_for_schema(&dir.join("sub.schema.yaml")),
            Some(dir.join("cn_dicts/sub.dict.yaml"))
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_the_dict_of_an_extracted_package() {
        let dir = scratch_dir("package");
        // 方案包常见的形状：一个顶层文件夹，里面是方案 + 码表 + 一堆别的方案。
        let pkg = dir.join("rime-wubi-large");
        fs::create_dir_all(pkg.join("cn_dicts")).expect("建子目录");
        fs::write(
            pkg.join("wubi_large.schema.yaml"),
            "translator:\n  dictionary: wubi_large\n",
        )
        .expect("写方案");
        fs::write(
            pkg.join("wubi_large.dict.yaml"),
            "---\nname: wubi_large\nimport_tables:\n  - cn_dicts/extra\n...\n",
        )
        .expect("写码表");
        fs::write(pkg.join("cn_dicts/extra.dict.yaml"), "x".repeat(4096)).expect("写被引用的码表");
        fs::write(dir.join("readme.txt"), "说明").expect("写说明");

        // 方案推得出来时以方案为准，不按体积挑 (被引用的那张比它大)。
        assert_eq!(find_dict_in(&dir), Some(pkg.join("wubi_large.dict.yaml")));

        // 方案推不出来 (方案里指的码表不在) 时退到体积最大的那张。
        fs::write(
            pkg.join("wubi_large.schema.yaml"),
            "translator:\n  dictionary: 没有了\n",
        )
        .expect("改写方案");
        assert_eq!(
            find_dict_in(&dir),
            Some(pkg.join("cn_dicts/extra.dict.yaml"))
        );

        let _ = fs::remove_dir_all(&dir);
    }

    /// 方案包自己带的 `default.custom.yaml` 说了用哪套方案时听它的 ——
    /// 包里常有好几套方案 (86 / 98 / 新世纪之类)，文件名的先后顺序不该决定装哪张码表。
    #[test]
    fn the_packages_own_default_wins() {
        let dir = scratch_dir("package-default");
        let pkg = dir.join("Rime-KeKeWubi");
        fs::create_dir_all(&pkg).expect("建顶层文件夹");
        // 文件名顺序会把 `aa` 排在前面，但包里指定的默认方案是 `zz`。
        for name in ["aa", "zz"] {
            fs::write(
                pkg.join(format!("{name}.schema.yaml")),
                format!("translator:\n  dictionary: {name}_common\n"),
            )
            .expect("写方案");
            fs::write(pkg.join(format!("{name}_common.dict.yaml")), "---\n...\n").expect("写码表");
        }
        fs::write(
            pkg.join("default.custom.yaml"),
            "patch:\n  schema_list:\n    - schema: zz\n    - schema: aa\n",
        )
        .expect("写 default.custom.yaml");

        assert_eq!(
            find_dict_in(&dir),
            Some(pkg.join("zz_common.dict.yaml")),
            "听包里 default.custom.yaml 的第一项"
        );

        // 包里指定的方案不在 (或它的码表推不出来) 时，回到按文件名顺序试。
        fs::write(
            pkg.join("default.custom.yaml"),
            "patch:\n  schema_list:\n    - schema: 没有了\n",
        )
        .expect("改写 default.custom.yaml");
        assert_eq!(find_dict_in(&dir), Some(pkg.join("aa_common.dict.yaml")));

        let _ = fs::remove_dir_all(&dir);
    }

    /// 兜底只看码表，不认其他文件；子目录里的也算。
    #[test]
    fn the_largest_dict_wins() {
        let dir = scratch_dir("largest");
        fs::write(dir.join("small.dict.yaml"), "x".repeat(16)).expect("写小码表");
        fs::write(dir.join("notes.txt"), "y".repeat(4096)).expect("写别的文件");
        assert_eq!(largest_dict_in_dir(&dir), Some(dir.join("small.dict.yaml")));

        fs::create_dir_all(dir.join("cn_dicts")).expect("建子目录");
        fs::write(dir.join("cn_dicts/big.dict.yaml"), "z".repeat(1024)).expect("写大码表");
        assert_eq!(
            largest_dict_in_dir(&dir),
            Some(dir.join("small.dict.yaml")),
            "只看这一层"
        );
        assert_eq!(
            largest_dict_in_tree(&dir),
            Some(dir.join("cn_dicts/big.dict.yaml")),
            "含子目录时大的赢"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
