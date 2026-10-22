//! 三页的共用排版：顶栏页面切换、左侧导航、右栏滚动容器与每一节的骨架。
//!
//! 导航、右栏滚动容器与每一节「标题 + 说明 + 内容块」的结构都从视频工具箱沿用，
//! 三页的区别只剩各自的节数量与内容。

pub mod articles;
pub mod settings;
pub mod typing;

use crate::app::AppView;
use crate::theme::Palette;
use gpui_kit::component::v_flex;
use gpui_kit::*;

/// 启动时切到某一页，供截图核对构造确定的画面。
pub const PAGE_ENV: &str = "ITYPER2_PAGE";

/// 左侧导航宽度。
pub const NAV_WIDTH: f32 = 208.;
/// 内容区左内边距。
pub const CONTENT_PAD_LEFT: f32 = 20.;
/// 内容区右内边距。
pub const CONTENT_PAD_RIGHT: f32 = 16.;
pub const CONTENT_PAD_Y: f32 = 16.;
/// 相邻两节之间的留白。
pub const SECTION_GAP: f32 = 20.;
/// 一节内部：标题、说明与各内容块之间的留白。
pub const SECTION_ITEM_GAP: f32 = 6.;
/// 一节内部：新的一组内容的第一块留白 (与 `section` 的 6px gap 叠加后为 18px)。
pub const BLOCK_GAP_FIRST: f32 = 12.;
/// 一节内部：同组后续块，以及按钮 ↔ 表格 / 预览等强关联的留白 (叠加后为 12px)。
pub const BLOCK_GAP: f32 = 6.;
/// 等分一行的控件最窄宽度。
const MIN_COLUMN_WIDTH: f32 = 120.;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Typing,
    Articles,
    Settings,
}

impl Page {
    pub const ALL: [&'static str; 3] = ["打字", "文章", "设置"];

    pub fn index(self) -> usize {
        match self {
            Page::Typing => 0,
            Page::Articles => 1,
            Page::Settings => 2,
        }
    }

    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Page::Articles,
            2 => Page::Settings,
            _ => Page::Typing,
        }
    }

    pub fn from_env() -> Option<Self> {
        let key = std::env::var(PAGE_ENV).ok()?;
        match key.trim().to_ascii_lowercase().as_str() {
            "typing" | "打字" => Some(Page::Typing),
            "articles" | "article" | "文章" => Some(Page::Articles),
            "settings" | "设置" => Some(Page::Settings),
            _ => None,
        }
    }

    /// 这一页有没有左侧导航。
    pub fn has_nav(self) -> bool {
        matches!(self, Page::Articles | Page::Settings)
    }

    /// 这一页有没有右侧信息栏。
    pub fn has_right_panel(self) -> bool {
        matches!(self, Page::Typing)
    }
}

pub(crate) fn section_title(text: impl Into<SharedString>, palette: Palette) -> AnyElement {
    div()
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.text)
        .child(text.into())
        .into_any_element()
}

pub(crate) fn section_desc(text: impl Into<SharedString>, color: Hsla) -> AnyElement {
    div()
        .text_xs()
        .text_color(color)
        .child(text.into())
        .into_any_element()
}

/// 一节：标题 + 说明，说明色可按语义覆盖 (例如缺少配置时用 warning)。
pub(crate) fn section_with_desc_color(
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    desc_color: Hsla,
    palette: Palette,
) -> Div {
    v_flex()
        .w_full()
        .gap(px(SECTION_ITEM_GAP))
        .child(section_title(title, palette))
        .child(section_desc(desc, desc_color))
}

/// 一节：标题 + 说明，内容块由调用方接着 `.child` 上来。
pub(crate) fn section(
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    palette: Palette,
) -> Div {
    section_with_desc_color(title, desc, palette.muted, palette)
}

/// 标签在上、控件在下的输入列。
pub(crate) fn field_column(
    label: &'static str,
    palette: Palette,
    control: impl IntoElement,
) -> AnyElement {
    v_flex()
        .flex_1()
        .min_w(px(0.))
        .gap(px(4.))
        .child(div().text_sm().text_color(palette.text).child(label))
        .child(control)
        .into_any_element()
}

/// 右栏可用宽度：视口扣掉导航与左右内边距；导航收起时按 0 宽算。
pub(crate) fn content_width(window: &Window, nav_visible: bool) -> Pixels {
    let nav = if nav_visible { px(NAV_WIDTH) } else { px(0.) };
    window.viewport_size().width - nav - px(CONTENT_PAD_LEFT) - px(CONTENT_PAD_RIGHT)
}

/// 一行 `count` 个等分控件的宽度：可用宽度扣掉 `count - 1` 道 gap 再平分。
pub(crate) fn equal_column_width(
    window: &Window,
    nav_visible: bool,
    count: usize,
    gap: f32,
) -> Pixels {
    let gaps = px(gap * count.saturating_sub(1) as f32);
    ((content_width(window, nav_visible) - gaps) / count.max(1) as f32).max(px(MIN_COLUMN_WIDTH))
}

/// 带导航页面的右栏状态：滚动位置与当前选中节。
#[derive(Default)]
pub struct SectionScroll {
    pub handle: ScrollHandle,
    pub selected: usize,
}

impl SectionScroll {
    pub fn select(&mut self, index: usize, cx: &mut Context<AppView>) {
        self.selected = index;
        self.handle.scroll_to_top_of_item(index);
        cx.notify();
    }
}

/// 带导航页面的右栏：整高滚动容器，各节按顺序作为直接子元素排下去。
pub(crate) fn page_body(
    id: &'static str,
    sections: &SectionScroll,
    children: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    v_flex()
        .id(id)
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .overflow_y_scroll()
        .track_scroll(&sections.handle)
        .pl(px(CONTENT_PAD_LEFT))
        .pr(px(CONTENT_PAD_RIGHT))
        .py(px(CONTENT_PAD_Y))
        .gap(px(SECTION_GAP))
        .children(children)
        .into_any_element()
}

/// 带导航页面的左栏描述。
pub struct Nav {
    pub id: &'static str,
    pub title: &'static str,
    pub sections: &'static [&'static str],
}

impl Nav {
    pub const fn new(
        id: &'static str,
        title: &'static str,
        sections: &'static [&'static str],
    ) -> Self {
        Self {
            id,
            title,
            sections,
        }
    }
}

pub(crate) fn page_nav(
    nav: &Nav,
    selected: usize,
    palette: Palette,
    cx: &mut Context<AppView>,
    on_select: impl Fn(&mut AppView, usize, &mut Context<AppView>) + Clone + 'static,
) -> AnyElement {
    let entries = nav
        .sections
        .iter()
        .copied()
        .enumerate()
        .map(|(index, label)| {
            let on_select = on_select.clone();
            nav_entry(
                nav.id,
                index,
                label,
                palette,
                index == selected,
                cx,
                move |this, cx| on_select(this, index, cx),
            )
        })
        .collect::<Vec<_>>();
    side_nav(nav.title, palette, entries)
}

/// 左侧导航外壳：标题 + 若干条目。
pub(crate) fn side_nav(
    title: &'static str,
    palette: Palette,
    entries: Vec<AnyElement>,
) -> AnyElement {
    v_flex()
        .w(px(NAV_WIDTH))
        .h_full()
        .flex_shrink_0()
        .bg(palette.nav)
        .border_r_1()
        .border_color(palette.border)
        .child(
            div()
                .px(px(16.))
                .pt(px(16.))
                .pb(px(6.))
                .text_base()
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text)
                .child(title),
        )
        .child(
            v_flex()
                .flex_1()
                .px(px(8.))
                .pb(px(10.))
                .gap(px(2.))
                .children(entries),
        )
        .into_any_element()
}

/// 导航项：32px 高，未选中、悬停、选中都只换文字颜色。
pub(crate) fn nav_entry(
    id_name: &'static str,
    index: usize,
    label: &'static str,
    palette: Palette,
    selected: bool,
    cx: &mut Context<AppView>,
    on_click: impl Fn(&mut AppView, &mut Context<AppView>) + 'static,
) -> AnyElement {
    let accent_foreground = palette.accent_foreground;
    div()
        .id((id_name, index))
        .h(px(32.))
        .w_full()
        .flex()
        .items_center()
        .px(px(12.))
        .text_sm()
        .cursor_pointer()
        .text_color(if selected {
            accent_foreground
        } else {
            palette.muted
        })
        .hover(move |this| this.text_color(accent_foreground))
        .active(move |this| this.text_color(accent_foreground))
        .child(label)
        .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
        .into_any_element()
}
