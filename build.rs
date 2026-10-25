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
        // 用运行时环境变量而不是 `env!`：Cargo.toml 版本变了，Cargo 只会重跑
        // 构建脚本、未必重编译它；`env!` 会把上一次编译时的旧版本烧进 build.exe。
        let version =
            std::env::var("CARGO_PKG_VERSION").expect("Cargo 会为构建脚本注入 CARGO_PKG_VERSION");
        // 文件说明跟着主版本走 (智能跟打器 v2)，升到 3.x 时不用再回来改常量。
        let major = version.split('.').next().unwrap_or("0");
        let description = format!("智能跟打器 v{major}");
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("icon.ico")
            .set("ProductName", "智能跟打器")
            .set("FileDescription", &description)
            .set("CompanyName", "Lance Kànglù")
            .set("LegalCopyright", "Copyright (c) 2026 Lance Kànglù")
            .set("FileVersion", &version)
            .set("ProductVersion", &version)
            .set("OriginalFilename", "IntelligentTyper2.exe")
            .set("InternalName", "IntelligentTyper2")
            .set_version_info(
                winresource::VersionInfo::FILEVERSION,
                version_words(&version),
            )
            .set_version_info(
                winresource::VersionInfo::PRODUCTVERSION,
                version_words(&version),
            );
        if let Err(err) = resource.compile() {
            // 资源编译失败必须让构建失败：静默产出没有图标与版本信息的 exe，
            // 只有双击看标题栏、或右键属性时才暴露，比构建失败难查得多。
            // 最常见的原因是当前工具链没有 MSVC 的 rc.exe。
            panic!(
                "编译 Windows 资源失败：{err}\n\
                 资源编译需要 MSVC 工具链的 rc.exe (GNU 工具链没有它)，\
                 请改用 MSVC 工具链构建，或用 utils\\build.ps1 走带自检的发布流程。"
            );
        }
    }
}

/// `2.2.0` → `0x0002_0002_0000_0000`：版本资源要的是四段 16 位整数。
///
/// 预发布与构建元数据 (`2.2.0-beta.1` / `2.2.0+abc`) 不参与：版本资源没有这种字段，
/// 只取点分的前三段，第四段留给 `2.2.0.1` 这类真正的四段版本号。
#[cfg(windows)]
fn version_words(version: &str) -> u64 {
    let core = version.split(['-', '+']).next().unwrap_or(version);
    let mut parts = core.split('.').filter_map(|part| part.parse::<u64>().ok());
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    let patch = parts.next().unwrap_or(0);
    let build = parts.next().unwrap_or(0);
    (major << 48) | (minor << 32) | (patch << 16) | build
}
