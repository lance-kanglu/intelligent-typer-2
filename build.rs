//! 构建脚本：把 `icon.ico` 当作图标资源编进可执行文件，并写入版本资源信息。
//!
//! Windows 上窗口图标不是代码里设置的：GPUI 建窗口类时用 `LoadImageW` 读可执行
//! 文件里的图标资源 (ID 1)，所以图标必须以资源形式嵌进 exe —— 标题栏、任务栏与
//! 桌面快捷方式 (指向 exe) 显示的都是它。资源编译要 `rc.exe`，随 MSVC 工具链提供。
//!
//! 版本资源决定右键属性 → 详细信息里看到的产品名、文件说明、公司与版本号；
//! 版本号取自 `Cargo.toml`，不在这里另写一份。

fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=icon.ico");
        // 版本号变了要重新生成资源，否则 exe 里还是上一版的版本信息。
        println!("cargo:rerun-if-changed=Cargo.toml");
        let version = env!("CARGO_PKG_VERSION");
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("icon.ico")
            .set("ProductName", "智能跟打器")
            .set("FileDescription", "智能跟打器 v2")
            .set("CompanyName", "Lance Kànglù")
            .set("LegalCopyright", "Copyright (c) 2026 Lance Kànglù")
            .set("FileVersion", version)
            .set("ProductVersion", version)
            .set("OriginalFilename", "IntelligentTyper2.exe")
            .set("InternalName", "IntelligentTyper2")
            .set_version_info(
                winresource::VersionInfo::FILEVERSION,
                version_words(version),
            )
            .set_version_info(
                winresource::VersionInfo::PRODUCTVERSION,
                version_words(version),
            );
        if let Err(err) = resource.compile() {
            // 找不到 rc.exe 之类的问题不该让整个构建失败，但要喊出来，
            // 免得默默产出一个没有图标、也没有版本信息的 exe。
            println!("cargo:warning=编译资源失败 (exe 会没有图标与版本信息): {err}");
        }
    }
}

/// `2.1.0` → `0x0002_0001_0000_0000`：版本资源要的是四段 16 位整数。
#[cfg(windows)]
fn version_words(version: &str) -> u64 {
    let mut parts = version
        .split(['.', '-', '+'])
        .filter_map(|part| part.parse::<u64>().ok());
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    let patch = parts.next().unwrap_or(0);
    let build = parts.next().unwrap_or(0);
    (major << 48) | (minor << 32) | (patch << 16) | build
}
