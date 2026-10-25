//! 智能跟打器 v2：由 Rime 码表驱动的打字练习程序。
//!
//! 模块划分：
//! - [`rime`]：Rime / 通用码表的读取与索引
//! - [`typing`]：跟打状态机、按键分类与统计
//! - [`article`]：练习文章的导入、统计、持久化与「不熟字词」
//! - [`cn_seg`]：中文分词，供「分词」按钮使用
//! - [`ai`]：调用 OpenAI 兼容接口生成练习文章
//! - [`ai_config`]：AI 配置的增删改与 `/models` 缓存
//! - [`import`]：多文件导入的批次状态机
//! - [`online`]：调用本地词典服务查询当前字词的解释
//! - [`config`]：配置、数据目录与 AI 配置
//! - [`app`] / [`pages`] / [`theme`]：GPUI 界面
//! - [`applog`]：写入 `%APPDATA%\intelligent-typer-2\app.log` 的运行日志

// Windows 下 release 不弹控制台；debug 保留控制台，方便看 panic 回溯与日志。
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

// 仅支持 Windows target：platform 模块直接调用 Win32 API (DWM、键盘钩子、文件对话框)。
#[cfg(not(windows))]
compile_error!("智能跟打器只支持 Windows target：src/platform.rs 直接调用 Win32 API。");

mod ai;
mod ai_config;
mod app;
mod applog;
mod article;
mod cn_seg;
mod config;
mod fsutil;
mod icon_toggle;
mod import;
mod online;
mod pages;
mod panels;
mod platform;
mod rime;
mod theme;
mod typing;
mod ui;

use gpui_kit::*;

fn main() {
    // 数据目录只在这里解析一次，失败就明确报错：没有可用目录时继续跑，
    // 配置、文章与缓存会散落到当前工作目录里，比直接退出更难排查。
    let paths = match config::Paths::resolve() {
        Ok(paths) => paths,
        Err(error) => {
            let message = format!("无法准备数据目录：{error}");
            eprintln!("{message}");
            platform::show_error_dialog("智能跟打器", &message);
            std::process::exit(1);
        }
    };
    // 日志要抢在任何可能 panic 的代码之前就位。
    applog::init(paths.root.join("app.log"));
    applog::install_panic_hook();
    applog::write(&format!(
        "应用启动：v{}，{}",
        env!("CARGO_PKG_VERSION"),
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    ));

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            // 组件内置文案 (文本编辑右键菜单、表格菜单等) 默认是英文，统一切成中文。
            gpui_kit::component::set_locale("zh-CN");

            // 启动主题要在开窗之前算好：第一帧就是对的，不会先闪一帧默认浅色。
            let startup = theme::StartupTheme::resolve(cx);
            let mut want = size(px(1200.), px(640.));
            if let Some(display) = cx.primary_display() {
                let area = display.visible_bounds();
                want.width = want.width.min(area.size.width - px(16.));
                want.height = want.height.min(area.size.height - px(48.));
            }
            let bounds = Bounds::centered(None, want, cx);
            // 已确认保留 Mica：代价是非不透明合成会关掉整窗 ClearType，正文锐度略降。
            // 这是拿 48px 顶栏与状态栏的材质换来的，不打算改回不透明背景。
            let window_background = if platform::mica_supported() {
                WindowBackgroundAppearance::MicaBackdrop
            } else {
                WindowBackgroundAppearance::default()
            };
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(600.), px(400.))),
                window_background,
                titlebar: Some(TitlebarOptions {
                    title: Some(platform::window_title().into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let opened = gpui_kit::open_window(options, cx, |window, cx| {
                // 挂材质要排在界面之前：主题同步要按 mica_active 决定根表面透不透明。
                platform::apply_mica(window);
                // 主题 + 系统主题色 + 根表面处理；返回内容区要用的不透明调色板。
                let palette = startup.apply(cx);
                cx.new(|cx| {
                    app::AppView::new(
                        startup.mode,
                        startup.primary,
                        startup.forced,
                        palette,
                        paths,
                        window,
                        cx,
                    )
                })
            });
            if let Err(error) = opened {
                let message = format!(
                    r"智能跟打器启动失败：{error}

日志：%APPDATA%\intelligent-typer-2\app.log"
                );
                applog::write(&format!("[错误] 打开主窗口失败：{error}"));
                platform::show_error_dialog("智能跟打器", &message);
                std::process::exit(1);
            }
        });
}
