//! 极简 ZIP 读取：只实现「从压缩包里取出码表文件」这一件事。
//!
//! Rime 的方案包 (例如小狼毫的 `rime-wubi-large-schemas.zip`) 里只有一个
//! `*.dict.yaml` 加一个 `*.schema.yaml`，用不着完整的 ZIP 库。这里按
//! End Of Central Directory → Central Directory → Local File Header 的顺序
//! 手工解析，压缩方式支持 stored (0) 与 deflate (8)。

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};

/// 压缩包里的一个文件。
#[derive(Clone, Debug)]
pub struct ZipEntry {
    pub name: String,
    pub data: Vec<u8>,
}

const SIG_EOCD: u32 = 0x0605_4b50;
const SIG_CENTRAL: u32 = 0x0201_4b50;
const SIG_LOCAL: u32 = 0x0403_4b50;

fn u16_at(data: &[u8], at: usize) -> Result<u16> {
    let slice = data
        .get(at..at + 2)
        .ok_or_else(|| anyhow!("ZIP 数据在偏移 {at} 处被截断"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn u32_at(data: &[u8], at: usize) -> Result<u32> {
    let slice = data
        .get(at..at + 4)
        .ok_or_else(|| anyhow!("ZIP 数据在偏移 {at} 处被截断"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// 读出压缩包里的全部文件。
///
/// 两道防线 (防 zip 炸弹把内存吃光)：deflate 解压只信中央目录声明的大小
/// (见 [`read_local`])，全部条目解压后的总量也有 [`EXTRACT_LIMIT`] 上限。
pub fn read_zip(bytes: &[u8]) -> Result<Vec<ZipEntry>> {
    let eocd =
        find_eocd(bytes).ok_or_else(|| anyhow!("不是有效的 ZIP 文件：找不到中央目录结尾"))?;
    let count = u16_at(bytes, eocd + 10)? as usize;
    let cd_offset = u32_at(bytes, eocd + 16)? as usize;
    if count == 0xFFFF || cd_offset == 0xFFFF_FFFF {
        bail!("暂不支持 ZIP64 压缩包，请先手动解压");
    }

    let mut out = Vec::with_capacity(count);
    let mut total = 0usize;
    // 先按中央目录声明的大小做累计预算：真去解压之前就挡住 zip 炸弹，
    // 而不是每条解压完再拿实际大小检查 (单条就可能先分配 EXTRACT_LIMIT 量级内存)。
    let mut declared_total = 0usize;
    let mut cursor = cd_offset;
    for _ in 0..count {
        if u32_at(bytes, cursor)? != SIG_CENTRAL {
            bail!("中央目录结构损坏 (偏移 {cursor})");
        }
        let method = u16_at(bytes, cursor + 10)?;
        let crc_expected = u32_at(bytes, cursor + 16)?;
        let comp_size = u32_at(bytes, cursor + 20)? as usize;
        let uncomp_size = u32_at(bytes, cursor + 24)? as usize;
        let name_len = u16_at(bytes, cursor + 28)? as usize;
        let extra_len = u16_at(bytes, cursor + 30)? as usize;
        let comment_len = u16_at(bytes, cursor + 32)? as usize;
        let local_offset = u32_at(bytes, cursor + 42)? as usize;
        let name = read_name(bytes, cursor + 46, name_len)?;
        cursor += 46 + name_len + extra_len + comment_len;

        if name.ends_with('/') {
            continue; // 目录项
        }
        declared_total = declared_total.saturating_add(uncomp_size);
        if declared_total > EXTRACT_LIMIT {
            bail!(
                "压缩包声明解压后超过 {} MB，已中止",
                EXTRACT_LIMIT / 1024 / 1024
            );
        }
        let data = read_local(bytes, local_offset, comp_size, uncomp_size, method)
            .map_err(|err| anyhow!("解压 {name} 失败: {err}"))?;
        verify_checksum(&data, crc_expected, uncomp_size)
            .map_err(|err| anyhow!("解压 {name} 失败: {err}"))?;
        total += data.len();
        if total > EXTRACT_LIMIT {
            bail!(
                "压缩包解压后超过 {} MB，已中止",
                EXTRACT_LIMIT / 1024 / 1024
            );
        }
        out.push(ZipEntry { name, data });
    }
    Ok(out)
}

fn read_name(bytes: &[u8], at: usize, len: usize) -> Result<String> {
    let slice = bytes
        .get(at..at + len)
        .ok_or_else(|| anyhow!("ZIP 文件名被截断"))?;
    Ok(String::from_utf8_lossy(slice).into_owned())
}

fn read_local(
    bytes: &[u8],
    offset: usize,
    comp_size: usize,
    uncomp_size: usize,
    method: u16,
) -> Result<Vec<u8>> {
    if u32_at(bytes, offset)? != SIG_LOCAL {
        bail!("本地文件头签名不匹配");
    }
    let name_len = u16_at(bytes, offset + 26)? as usize;
    let extra_len = u16_at(bytes, offset + 28)? as usize;
    let start = offset + 30 + name_len + extra_len;
    let raw = bytes
        .get(start..start + comp_size)
        .ok_or_else(|| anyhow!("压缩数据被截断"))?;
    match method {
        0 => Ok(raw.to_vec()),
        8 => {
            // 解压只信中央目录声明的大小，多读一字节就停 —— 一条几 KB 的
            // deflate 流能解出 GB 级全零数据，无上限的 `read_to_end` 会先 OOM。
            // 上限取「声明大小 + 1」与全局解压上限的较小者：声明得离谱 (4 GB)
            // 也不会真去分配，交由长度校验报「与声明不一致」。
            let cap = uncomp_size.min(EXTRACT_LIMIT) + 1;
            let mut out = Vec::new();
            flate2::read::DeflateDecoder::new(raw)
                .take(cap as u64)
                .read_to_end(&mut out)
                .map_err(|err| anyhow!("deflate 解压失败: {err}"))?;
            if out.len() > uncomp_size {
                bail!("解压出 {} 字节，超过声明的 {}", out.len(), uncomp_size);
            }
            Ok(out)
        }
        other => bail!("不支持的压缩方式 {other}"),
    }
}

/// 校验解压结果：长度与 CRC32 都要与中央目录声明的一致，损坏的压缩包在这里
/// 报错，而不是把乱码当码表喂下去。
fn verify_checksum(data: &[u8], expected_crc: u32, expected_len: usize) -> Result<()> {
    if data.len() != expected_len {
        bail!(
            "解压后得到 {} 字节，与声明的 {} 不一致",
            data.len(),
            expected_len
        );
    }
    let mut crc = flate2::Crc::new();
    crc.update(data);
    if crc.sum() != expected_crc {
        bail!("CRC32 校验失败，压缩包可能已损坏");
    }
    Ok(())
}

fn find_eocd(bytes: &[u8]) -> Option<usize> {
    let tail_len = bytes.len().min(65_557);
    let start = bytes.len() - tail_len;
    (start..bytes.len().saturating_sub(3)).rev().find(|&i| {
        if bytes[i..i + 4] != SIG_EOCD.to_le_bytes() {
            return false;
        }
        // 归档注释里可能藏着 `PK\x05\x06`，校验 comment_len 与剩余字节吻合。
        let comment_len = u16::from_le_bytes([bytes[i + 20], bytes[i + 21]]) as usize;
        i + 22 + comment_len == bytes.len()
    })
}

/// 完整解压到一个目录里 (方案包里的码表可能 `import_tables` 引用同包的别的文件，
/// 只留一张码表是打不开的)。
///
/// 每个条目的相对路径都原样保留 (压缩包里的顶层文件夹也照建)，父目录按需创建。
/// 两道防线：条目名不许带 `..` / 盘符 / 前导斜杠 (防 zip slip)，解压总量有上限
/// (防 zip 炸弹把盘写满)。
pub fn extract_all(entries: &[ZipEntry], dest: &Path) -> Result<()> {
    fs::create_dir_all(dest).with_context(|| format!("创建解压目录失败: {}", dest.display()))?;
    let mut total = 0usize;
    for entry in entries {
        let Some(relative) = safe_relative_path(&entry.name)? else {
            continue;
        };
        total += entry.data.len();
        if total > EXTRACT_LIMIT {
            bail!(
                "压缩包解压后超过 {} MB，已中止",
                EXTRACT_LIMIT / 1024 / 1024
            );
        }
        let path = dest.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("创建目录失败: {}", parent.display()))?;
        }
        fs::write(&path, &entry.data).with_context(|| format!("写入 {} 失败", path.display()))?;
    }
    Ok(())
}

/// 解压总量的上限 (未压缩字节数)：方案包通常只有几 MB，到几百 MB 就不是方案包了。
const EXTRACT_LIMIT: usize = 256 * 1024 * 1024;

/// 把条目名变成一个安全的相对路径：目录项与空名跳过 (`None`)，带 `..` / 盘符的
/// 直接报错 —— 不能让压缩包把文件写到目标目录外面去。Windows 保留设备名
/// (`CON` / `NUL` / `COM1`…) 也挡掉，否则 `fs::write` 会打到设备上。
fn safe_relative_path(name: &str) -> Result<Option<PathBuf>> {
    let normalized = name.replace('\\', "/");
    if normalized.ends_with('/') {
        return Ok(None); // 目录项：目录按需创建
    }
    if normalized.trim().is_empty() {
        return Ok(None);
    }
    let mut out = PathBuf::new();
    // 不要对整段名字做 `trim()`：尾随空格在 Windows 上会被文件名 API 吃掉，
    // `NUL ` 会变成设备名 `NUL`、`a.` 会撞上 `a`，必须按原样看见再拒绝。
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            bail!("压缩包里的路径不合法: {name}");
        }
        if part.ends_with([' ', '.']) {
            bail!("压缩包条目名 {name} 的路径段以空格或点结尾，Windows 上会撞名");
        }
        if is_reserved_device_name(part) {
            bail!("压缩包条目名 {name} 使用了 Windows 保留设备名");
        }
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        return Ok(None);
    }
    Ok(Some(out))
}

/// Windows 保留设备名：`CON` / `NUL` / `PRN` / `AUX` / `COM1`–`COM9` / `LPT1`–`LPT9`。
/// 条目名撞上这些会让 `fs::write` 打到设备上而不是普通文件。
fn is_reserved_device_name(part: &str) -> bool {
    // Windows 会吃掉名字里的尾随空格与点：`NUL .dict.yaml` 的主名仍是 `NUL`，
    // 所以先规整再比，不能只看原始段名。
    let stem = part
        .split('.')
        .next()
        .unwrap_or(part)
        .trim_end_matches([' ', '.']);
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "NUL" | "PRN" | "AUX")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper[3..].bytes().all(|b| b.is_ascii_digit())
            && upper.as_bytes()[3] != b'0')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 造一个只含 stored 条目的最小 ZIP，用于验证解析逻辑。CRC32 按真实算法
    /// 写入，与正常压缩工具一致。
    fn build_stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::new();
        let mut offsets: Vec<u32> = Vec::new();
        for (name, data) in files {
            offsets.push(out.len() as u32);
            out.extend_from_slice(&SIG_LOCAL.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes()); // version
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&0u16.to_le_bytes()); // method = stored
            out.extend_from_slice(&0u16.to_le_bytes()); // time
            out.extend_from_slice(&0u16.to_le_bytes()); // date
            out.extend_from_slice(&crc32(data).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(data);
        }
        let cd_offset = out.len() as u32;
        for ((name, data), offset) in files.iter().zip(offsets.iter()) {
            out.extend_from_slice(&SIG_CENTRAL.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc32(data).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&offset.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
        }
        let cd_size = out.len() as u32 - cd_offset;
        out.extend_from_slice(&SIG_EOCD.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn reads_stored_entries_and_ignores_directories() {
        let zip = build_stored_zip(&[
            ("输入方案/", b""),
            ("输入方案/wubi_large.schema.yaml", b"schema: x"),
            (
                "输入方案/wubi_large.dict.yaml",
                "---\nname: wubi\n...\na\t工\n".as_bytes(),
            ),
        ]);
        let entries = read_zip(&zip).expect("解析成功");
        assert_eq!(entries.len(), 2, "目录项不算文件");

        // 完整解压：条目里的相对路径与顶层文件夹都照建 (方案包里的码表会
        // `import_tables` 引用同包的别的文件，只留一张是打不开的)。
        let dest = PathBuf::from("target/test-zip-extract").join(std::process::id().to_string());
        let _ = fs::remove_dir_all(&dest);
        extract_all(&entries, &dest).expect("解压成功");
        assert_eq!(
            fs::read_to_string(dest.join("输入方案/wubi_large.dict.yaml")).expect("读回码表"),
            "---\nname: wubi\n...\na\t工\n"
        );
        assert!(dest.join("输入方案/wubi_large.schema.yaml").is_file());
        let _ = fs::remove_dir_all(&dest);
    }

    /// 压缩包里的路径不许跑出目标目录 (zip slip)：`..` 与盘符一律报错，
    /// 空名与目录名跳过。
    #[test]
    fn extraction_refuses_paths_outside_the_target() {
        assert!(safe_relative_path("../evil.dict.yaml").is_err());
        assert!(safe_relative_path("a/../../evil.dict.yaml").is_err());
        assert!(safe_relative_path("C:/windows/evil.dict.yaml").is_err());
        assert!(safe_relative_path(r"..\evil.dict.yaml").is_err());
        assert_eq!(safe_relative_path("输入方案/").expect("目录项"), None);
        assert_eq!(safe_relative_path("").expect("空名"), None);
        assert_eq!(
            safe_relative_path("./a//b/c.dict.yaml").expect("合法路径"),
            Some(PathBuf::from("a").join("b").join("c.dict.yaml"))
        );
    }

    /// Windows 保留设备名 (`CON` / `NUL` / `COM1`…) 不许当文件名 —— `fs::write`
    /// 会打到设备上。
    #[test]
    fn reserved_device_names_are_rejected() {
        assert!(safe_relative_path("CON.dict.yaml").is_err());
        assert!(safe_relative_path("NUL").is_err());
        assert!(safe_relative_path("COM1.yaml").is_err());
        assert!(safe_relative_path("LPT9.txt").is_err());
        // 尾随空格 / 点会被 Windows 吃掉，`NUL .yaml` 仍然是设备名。
        assert!(safe_relative_path("NUL .dict.yaml").is_err());
        assert!(safe_relative_path("CON .txt").is_err());
        assert!(safe_relative_path("a./b.dict.yaml").is_err());
        assert!(safe_relative_path("目录 /b.dict.yaml").is_err());
        // 正常名字不受影响。
        assert!(safe_relative_path("COM10.yaml").is_ok(), "COM10 不是保留名");
        assert!(safe_relative_path("console.yaml").is_ok(), "小写不撞保留名");
        assert!(
            safe_relative_path("输入 方案/a.dict.yaml").is_ok(),
            "中间的空格不是尾随空格"
        );
    }

    #[test]
    fn rejects_non_zip_input() {
        assert!(read_zip(b"definitely not a zip file").is_err());
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = flate2::Crc::new();
        crc.update(data);
        crc.sum()
    }

    #[test]
    fn rejects_corrupted_payload() {
        // 单文件 stored：本地头 30 字节 + 文件名，之后就是数据区。
        let name = "a.dict.yaml";
        let mut zip = build_stored_zip(&[(name, b"a\tgong\n")]);
        let data_at = 30 + name.len();
        zip[data_at] ^= 0xFF;
        let err = read_zip(&zip).expect_err("CRC 对不上应当报错");
        assert!(err.to_string().contains("CRC32"), "实际报错：{err}");
    }

    #[test]
    fn checksum_rejects_wrong_length_and_crc() {
        let data = b"a\tgong\n";
        let err =
            verify_checksum(data, crc32(data), data.len() + 1).expect_err("长度与声明不符应当报错");
        assert!(err.to_string().contains("字节"), "实际报错：{err}");
        let err = verify_checksum(data, crc32(b"other"), data.len()).expect_err("CRC 不符应当报错");
        assert!(err.to_string().contains("CRC32"), "实际报错：{err}");
        assert!(verify_checksum(data, crc32(data), data.len()).is_ok());
    }

    /// 造一个只含 deflate 条目的最小 ZIP：`declared` 写进两个头当「解压后大小」，
    /// 允许与数据实际长度不符 (炸弹用例用它造假)。CRC32 按**解压后**的数据算，
    /// 与正常压缩工具一致。
    fn build_deflated_zip(name: &str, data: &[u8], declared: usize) -> Vec<u8> {
        use std::io::Write;
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).expect("压进内存不会失败");
        let payload = encoder.finish().expect("收尾不会失败");

        let mut out: Vec<u8> = Vec::new();
        out.extend_from_slice(&SIG_LOCAL.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&8u16.to_le_bytes()); // method = deflate
        out.extend_from_slice(&0u16.to_le_bytes()); // time
        out.extend_from_slice(&0u16.to_le_bytes()); // date
        out.extend_from_slice(&crc32(data).to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(declared as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&payload);

        let cd_offset = out.len() as u32;
        out.extend_from_slice(&SIG_CENTRAL.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&8u16.to_le_bytes()); // method
        out.extend_from_slice(&0u16.to_le_bytes()); // time
        out.extend_from_slice(&0u16.to_le_bytes()); // date
        out.extend_from_slice(&crc32(data).to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(declared as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // local header offset = 0
        out.extend_from_slice(name.as_bytes());

        let cd_size = out.len() as u32 - cd_offset;
        out.extend_from_slice(&SIG_EOCD.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    /// 真实压缩工具产出的 deflate 条目要解得回来 (方案包几乎全是 deflate，
    /// 这条路径原先零测试)。
    #[test]
    fn deflate_entries_round_trip() {
        let text = "---\nname: wubi\n...\n".to_string() + &"aaad\t工\n".repeat(200);
        let zip = build_deflated_zip("wubi.dict.yaml", text.as_bytes(), text.len());
        let entries = read_zip(&zip).expect("解析成功");
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].data,
            text.as_bytes(),
            "deflate 载荷解出来应当与原文一致"
        );
    }

    /// 解压大小只信声明值，流里多出来的部分截断后按「超过声明」报错 ——
    /// 一条 1 MB 的全零数据压成几百字节，骗人的声明骗得过头却骗不过这里。
    #[test]
    fn deflate_output_is_bounded_by_the_declared_size() {
        let bomb = vec![0u8; 1024 * 1024];
        let zip = build_deflated_zip("bomb.dict.yaml", &bomb, 16);
        let err = read_zip(&zip).expect_err("解压超出声明大小应当报错");
        assert!(err.to_string().contains("超过声明"), "实际报错：{err}");
    }

    /// 声明得离谱 (几 GB) 也不许真去分配那么多内存：中央目录的累计预算在
    /// 解压之前就把它挡住。
    #[test]
    fn huge_declared_sizes_do_not_allocate() {
        let data = b"a\tgong\n".repeat(100);
        let zip = build_deflated_zip("huge.dict.yaml", &data, u32::MAX as usize);
        let err = read_zip(&zip).expect_err("声明大小超过解压上限应当报错");
        assert!(err.to_string().contains("超过"), "实际报错：{err}");
        assert!(err.to_string().contains("MB"), "实际报错：{err}");
    }
}
