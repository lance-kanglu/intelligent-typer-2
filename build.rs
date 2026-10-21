//! 构建脚本：把 `icon.ico` 当作图标资源编进可执行文件。
//!
//! Windows 上窗口图标不是代码里设置的：GPUI 建窗口类时用 `LoadImageW` 读可执行
//! 文件里的图标资源 (ID 1)，所以图标必须以资源形式嵌进 exe —— 标题栏、任务栏与
//! 桌面快捷方式 (指向 exe) 显示的都是它。资源编译要 `rc.exe`，随 MSVC 工具链提供。

fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=icon.ico");
        if let Err(err) = winresource::WindowsResource::new()
            .set_icon("icon.ico")
            .compile()
        {
            // 找不到 rc.exe 之类的问题不该让整个构建失败，但要喊出来，
            // 免得默默产出一个没有图标的 exe。
            println!("cargo:warning=编译图标资源失败 (exe 会没有图标): {err}");
        }
    }
}
