//! 界面配色、字体链与主题切换。
//!
//! 所有颜色只从这里取：渲染处不再写十六进制散值。顶栏与状态栏挂着 Mica 时不铺底，
//! 其余区域自己铺不透明底 (见 [`Palette::body`] / [`Palette::panel`])。

use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
use gpui_kit::*;
use gpui_kit_skeuomorph::{brightness, foreground_on as contrast_on};

use crate::platform;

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
    /// 弱化文字 (标签、说明、未打到的字)。
    pub muted: Hsla,
    /// 更弱的一档：小节标题、列名。
    pub dim: Hsla,
    /// 弱底色 (悬停、次级面)。
    pub muted_bg: Hsla,
    /// 强调前景色：导航项悬停 / 选中时只换这个文字颜色。
    pub accent_foreground: Hsla,
    /// 强调色 (速度、进度条、编码提示)。
    pub accent: Hsla,
    pub correct: Hsla,
    pub wrong: Hsla,
    pub warn: Hsla,
    /// 当前单元的高亮底 / 字色 (按主题色 brightness(0.90) 推导)。
    pub cursor_bg: Hsla,
    pub cursor_fg: Hsla,
    /// 文章里还没打到的字的颜色：浅色 `#cecece`、深色 `#595959`。
    pub article_dim: Hsla,
    /// 录入区正文颜色：浅色 `#333333`、深色 `#fafafa`。
    pub input_text: Hsla,
    /// 状态栏正文。
    pub status_text: Hsla,
    pub radius: Pixels,
}

impl Palette {
    fn capture(cx: &App) -> Self {
        let theme = cx.theme();
        let dark = theme.mode.is_dark();
        // 当前单元的高亮底：主题色的 brightness(0.90)；字色按它的亮度二选一。
        let cursor_bg = brightness(theme.primary, 0.90);
        let cursor_fg: Hsla = if brightness_lightness(cursor_bg) < 0.2 {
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
            dim: theme.muted_foreground.opacity(0.72),
            muted_bg: theme.muted,
            accent_foreground: theme.accent_foreground,
            accent: theme.primary,
            correct: if dark {
                rgb(0x63d68a).into()
            } else {
                rgb(0x137a3a).into()
            },
            wrong: if dark {
                rgb(0xf07178).into()
            } else {
                rgb(0xc03535).into()
            },
            warn: if dark {
                rgb(0xe5c063).into()
            } else {
                rgb(0x9a6400).into()
            },
            cursor_bg,
            cursor_fg,
            article_dim: if dark {
                rgb(0x595959).into()
            } else {
                rgb(0xcecece).into()
            },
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
            radius: theme.radius,
        }
    }
}

/// 颜色的感知亮度，用来决定高亮上的字色 (用户口径：亮度 < 0.2 用白字)。
fn brightness_lightness(color: Hsla) -> f32 {
    // 与 skeuomorph 的 brightness() 同一套感知明度口径。
    let rgb = color.to_rgb();
    let r = rgb.r as f32;
    let g = rgb.g as f32;
    let b = rgb.b as f32;
    (0.299 * r + 0.587 * g + 0.114 * b).clamp(0.0, 1.0)
}

/// 切换深浅色，返回新的调色板。
///
/// 每次换模式都要重放主色与根表面处理：`Theme::change` 会把它们重置。
pub fn apply_mode(mode: ThemeMode, cx: &mut App) -> Palette {
    Theme::change(mode, None, cx);
    let dark = mode.is_dark();
    // 主题色取一档明确的应用强调蓝：gpui-component 默认的 `primary` 在深色下是
    // 近黑的中性色，拿它做当前字的高亮底看不出高亮，也当不了主按钮的渐变描边。
    let accent: Hsla = if dark {
        rgb(0x5b9cf8).into()
    } else {
        rgb(0x2563eb).into()
    };
    Theme::update(cx, |theme| {
        theme.font_family = primary_font().into();
        theme.colors.primary = accent;
        theme.colors.primary_hover = brightness(accent, 1.08);
        theme.colors.primary_active = brightness(accent, 0.86);
        theme.colors.primary_foreground = contrast_on(accent);
        theme.colors.table_active = accent.opacity(0.2);
        theme.colors.table_active_border = accent;
        theme.colors.list_active = accent.opacity(0.2);
        theme.colors.list_active_border = accent;
        theme.colors.selection = accent.opacity(0.3);
    });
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

/// 启动时按配置应用主题。要在 `open_window` 之前调用，免得先闪一帧默认浅色。
pub fn startup(mode: ThemeMode, cx: &mut App) -> Palette {
    apply_mode(mode, cx)
}

/// 深浅色对应的分段控件下标 (左边是浅色)。
pub fn mode_index(mode: ThemeMode) -> usize {
    if mode.is_dark() { 1 } else { 0 }
}

/// 把一个半透明填充按给定底色压成不透明色。
///
/// 顶栏挂着 Mica 时，半透明填充会把身后的材质放进来 (按钮会变成 mica 色)，
/// 所以按钮一类控件的填充都要先过这一道。
pub fn flatten(color: Hsla, background: Hsla) -> Hsla {
    let fg = color.to_rgb();
    let bg = background.to_rgb();
    let a = fg.a.clamp(0.0, 1.0);
    let r = fg.r * a + bg.r * (1.0 - a);
    let g = fg.g * a + bg.g * (1.0 - a);
    let b = fg.b * a + bg.b * (1.0 - a);
    rgb(u32::from((r * 255.0).round() as u8) << 16
        | u32::from((g * 255.0).round() as u8) << 8
        | u32::from((b * 255.0).round() as u8))
    .into()
}

/// 在给定底色上取一个反差字色 (供强调填充使用)。
pub fn foreground_on(color: Hsla) -> Hsla {
    contrast_on(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_chain_is_pinned() {
        assert_eq!(primary_font(), "Segoe UI");
        assert_eq!(FONT_FAMILIES[1], "Microsoft YaHei UI");
        assert_eq!(FONT_FAMILIES[4], "Noto Sans CJK SC");
    }

    #[test]
    fn flatten_removes_alpha() {
        let fg: Hsla = rgb(0xff0000).into();
        let bg: Hsla = rgb(0xffffff).into();
        let flat = flatten(fg.opacity(0.5), bg);
        assert!((flat.a - 1.0).abs() < 1e-4);
        assert_eq!(flat.to_rgb().r, 1.0);
    }
}
