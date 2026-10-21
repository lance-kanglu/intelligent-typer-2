//! 启动主题、系统主题色与界面调色板。
//!
//! 三条硬约束，顺序错了就会闪一帧默认浅色：
//! 1. `Theme::change` 会按注册的主题重解析整份颜色，主题色必须排在它之后写；
//! 2. 根表面令牌 (gpui-component 根插件铺满整窗的那层底色) 也要在之后处理，不然重启一次就被覆盖；
//! 3. 调色板要在把根表面改成透明之前取下来 —— 内容区还要用它铺不透明底。

use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
use gpui_kit::*;
use gpui_kit_skeuomorph::{brightness, foreground_on, relative_luminance};

use crate::platform;

/// 启动时强制深浅色，供截图核对构造确定的画面 (light / dark)。
pub const THEME_ENV: &str = "ITYPER2_THEME";

/// 深色模式下导航栏 / 左右信息栏的底色：比主体区 `#0f0f0f` 亮一档。
pub const NAV_BG_DARK: u32 = 0x191919;
/// 深色模式下主体区底色。
pub const BODY_BG_DARK: u32 = 0x0f0f0f;

/// 界面字体链：拉丁与数字走 Segoe UI，中文落到第一个装了的字体。
pub const FONT_FAMILIES: [&str; 5] = [
    "Segoe UI",
    "Microsoft YaHei UI",
    "Microsoft YaHei",
    "Noto Sans SC",
    "Noto Sans CJK SC",
];

/// 主字体家族名。
pub fn primary_font() -> &'static str {
    FONT_FAMILIES[0]
}

/// 回退列表 (主字体之后的那几个)。
pub fn font_fallbacks() -> FontFallbacks {
    FontFallbacks::from_fonts(FONT_FAMILIES[1..].iter().map(|s| s.to_string()).collect())
}

/// 主字体 + 回退的完整链，挂在窗口根元素与录入框上。
pub fn font_chain() -> Font {
    Font {
        family: primary_font().into(),
        fallbacks: Some(font_fallbacks()),
        ..Default::default()
    }
}

/// 启动主题的解析结果：深浅色跟系统走，主色取系统主题色。
#[derive(Clone, Copy)]
pub struct StartupTheme {
    pub mode: ThemeMode,
    /// 系统主题色 (0xRRGGBB)；取不到时保留组件默认 primary。
    pub primary: Option<u32>,
    /// 由环境变量指定：等同用户已手动选过，运行中不再跟随系统。
    pub forced: bool,
}

impl StartupTheme {
    /// 读取系统深浅色与系统主题色。要在 `gpui_kit::init` 之后、开窗之前调用。
    pub fn resolve(cx: &App) -> Self {
        let forced = match std::env::var(THEME_ENV).ok().as_deref() {
            Some("dark") => Some(ThemeMode::Dark),
            Some("light") => Some(ThemeMode::Light),
            _ => None,
        };
        Self {
            mode: forced.unwrap_or_else(|| ThemeMode::from(cx.window_appearance())),
            primary: platform::system_accent(),
            forced: forced.is_some(),
        }
    }

    /// 应用启动主题，返回内容区要用的不透明调色板。
    pub fn apply(&self, cx: &mut App) -> Palette {
        apply_mode(self.mode, self.primary, cx)
    }
}

/// 界面各处的固定口径色值。`cx.theme()` 的借用会传染整段 render，所以一次取好、按值传。
#[derive(Clone, Copy)]
pub struct Palette {
    /// 内容区底色 (卡片 / 中间正文区)。
    pub panel: Hsla,
    /// 顶栏与状态栏之间的主体区底色。
    pub body: Hsla,
    /// 左侧导航与左右信息栏的底色 (与 video-toolbox 的导航栏同一档)。
    pub nav: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    /// 弱化文字 (标签、说明、未打到的字、导航未选中项)。
    pub muted: Hsla,
    /// 弱底色 (悬停、次级面)。
    pub muted_bg: Hsla,
    /// 强调前景色：导航项悬停 / 选中时只换这个文字颜色。
    pub accent_foreground: Hsla,
    /// 强调色 (主色)。
    pub accent: Hsla,
    /// 主色的 brightness(0.90)：速度、成分第一项这类要用主题色显示的数字。
    pub accent_bright: Hsla,
    /// 语义色：打对 / 正确率。
    pub success: Hsla,
    /// 语义色：警告。
    pub warning: Hsla,
    /// 语义色：打错 / 错误率。
    pub danger: Hsla,
    /// 当前单元的高亮底 / 字色 (按主题色 brightness(0.90) 推导)。
    pub cursor_bg: Hsla,
    pub cursor_fg: Hsla,
    /// 文章里还没打到的字的颜色：固定 `#a1a1a1`。
    pub article_dim: Hsla,
    /// 录入区正文颜色：浅色 `#333333`、深色 `#fafafa`。
    pub input_text: Hsla,
    /// 状态栏正文。
    pub status_text: Hsla,
}

impl Palette {
    fn capture(cx: &App) -> Self {
        let theme = cx.theme();
        let dark = theme.mode.is_dark();
        // 当前单元的高亮底：主题色的 brightness(0.90)；字色按它的亮度二选一。
        let cursor_bg = brightness(theme.primary, 0.90);
        // 「填充色亮度 < 0.2 用白字」按 WCAG 的相对亮度算：蓝色强调底 (约 0.12)
        // 落在白字这一档，浅黄这类底色才会落到深字。
        let cursor_fg: Hsla = if relative_luminance(cursor_bg.to_rgb()) < 0.2 {
            rgb(0xffffff).into()
        } else {
            rgb(0x1a1a1a).into()
        };
        Self {
            panel: theme.background,
            body: if dark {
                rgb(BODY_BG_DARK).into()
            } else {
                theme.background
            },
            nav: if dark {
                rgb(NAV_BG_DARK).into()
            } else {
                theme.muted
            },
            border: theme.border,
            text: theme.foreground,
            muted: theme.muted_foreground,
            muted_bg: theme.muted,
            accent_foreground: theme.accent_foreground,
            accent: theme.primary,
            accent_bright: cursor_bg,
            success: theme.success,
            warning: theme.warning,
            danger: theme.danger,
            cursor_bg,
            cursor_fg,
            article_dim: rgb(0xa1a1a1).into(),
            input_text: if dark {
                rgb(0xfafafa).into()
            } else {
                rgb(0x333333).into()
            },
            status_text: if dark {
                theme.foreground
            } else {
                rgb(0x333333).into()
            },
        }
    }
}

/// 切换深浅色并重放主题色与根表面处理，返回新的调色板。
///
/// 每次换模式都要重放后两步：`Theme::change` 会把它们重置回注册时的值。
pub fn apply_mode(mode: ThemeMode, primary: Option<u32>, cx: &mut App) -> Palette {
    Theme::change(mode, None, cx);
    apply_primary(primary, cx);
    // 必须在改成透明之前取：内容区要拿它铺不透明底。
    let palette = Palette::capture(cx);
    // 挂 Mica 时组件根插件那层铺满整窗的底色必须透明，否则顶栏与状态栏透不出来。
    if platform::mica_active() {
        Theme::update(cx, |theme| {
            let background = theme.colors.background;
            theme.colors.background = background.opacity(0.0);
        });
    }
    palette
}

/// 写入系统主题色，并让表格 / 列表的选中色跟着 primary 走。
///
/// `primary` 为 `None` (注册表里读不到系统主题色) 时退回一档明确的应用强调蓝：
/// gpui-component 深色主题自带的 primary 是近黑的中性色，拿它做当前字的高亮底
/// 看不出高亮，也当不了主按钮的渐变描边。
fn apply_primary(primary: Option<u32>, cx: &mut App) {
    Theme::update(cx, |theme| {
        theme.font_family = primary_font().into();
        let accent: Hsla = match primary {
            Some(hex) => rgb(hex).into(),
            None if theme.mode.is_dark() => rgb(0x5b9cf8).into(),
            None => rgb(0x2563eb).into(),
        };
        // 前景按 primary 的 WCAG 相对亮度二选一：黄色这类浅强调色配白字看不清。
        theme.colors.primary = accent;
        theme.colors.primary_hover = brightness(accent, 1.08);
        theme.colors.primary_active = brightness(accent, 0.86);
        theme.colors.primary_foreground = foreground_on(accent);

        // 选中底色取 20%、边框取主题色，与组件原先的透明度口径一致。
        theme.colors.table_active = accent.opacity(0.2);
        theme.colors.table_active_border = accent;
        theme.colors.list_active = accent.opacity(0.2);
        theme.colors.list_active_border = accent;
        theme.colors.selection = accent.opacity(0.3);
    });
}

/// 深浅色对应的分段控件下标 (左边是浅色)。
pub fn mode_index(mode: ThemeMode) -> usize {
    if mode.is_dark() { 1 } else { 0 }
}
