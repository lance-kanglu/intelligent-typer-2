//! 「打字」页：左信息栏、中间文章与录入区、右实时数据。

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::base::{ResizeHandleContext, resizable_panel, v_resizable};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::ThemeStyled as _;
use gpui_kit::component::input::Editor;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_kit_skeuomorph::ChoiceRadioGroup;

use crate::app::{AppView, ScrollKey};
use crate::config::{CurrentWordStyle, InputHeightMode};
use crate::pages::Page;
use crate::panels::OnlineStatus;
use crate::theme::Palette;
use crate::typing::CharState;
use crate::ui::layout;

/// 「快捷设置」面板的宽度：三组单选并排成三列，最长的「仅分词乱序时开启」也放得下。
const QUICK_SETTINGS_WIDTH: f32 = 360.;
/// 面板顶边相对页面顶边的位置：顶栏 48 高 (含下边框 1px，内容区 47)，按钮 34 高且
/// 居中，按钮底边在页面顶边上方 7.5px；面板光环画在版面盒外 1px，取 -4.5 时画出来
/// 正好隔 2px，与下拉框到弹出菜单的间距一致。
const QUICK_SETTINGS_TOP: f32 = -4.5;

/// 「当前字词显示 → 下划线」那条线的粗细，以及相对内置下划线位置的向下偏移
/// (都是逻辑像素)。内置下划线画在哪由字体度量决定、挪不动，所以这条线是自绘的。
const CURRENT_WORD_UNDERLINE_THICKNESS: f32 = 2.;
const CURRENT_WORD_UNDERLINE_OFFSET: f32 = 1.;

/// 默认录入区高度：窗口高度的 34%，夹在 150~320px 之间。
const INPUT_HEIGHT_RATIO: f32 = 0.34;
const INPUT_DEFAULT_MIN_HEIGHT: f32 = 150.;
const INPUT_DEFAULT_MAX_HEIGHT: f32 = 320.;
/// 自定义模式下录入区本身的高度下限与上限。
const INPUT_MIN_HEIGHT: f32 = 120.;
const INPUT_MAX_HEIGHT: f32 = 600.;
/// 自定义模式下文章区的高度上限：只作拖拽范围的天花板。
const ARTICLE_PANEL_MAX_HEIGHT: f32 = 2000.;

pub fn typing_page(
    app: &mut AppView,
    window: &mut Window,
    cx: &mut Context<AppView>,
) -> AnyElement {
    app.follow_article_scroll(window);
    app.ensure_capture_scroll(window, cx);
    // 窄窗口自动收栏后的最终显隐：用户手动选的先，自动收起的后。
    let left = app.left_visible(window);
    let right = app.right_visible(window);

    let mut page = h_flex().relative().size_full().min_h(px(0.));
    if left {
        page = page.child(left_column(app));
    }
    page = page.child(center_column(app, window, cx));
    if right {
        page = page.child(right_column(app, cx));
    }
    page.into_any_element()
}

// ---------------------------------------------------------------- 左栏

fn left_column(app: &AppView) -> AnyElement {
    let palette = app.palette;
    v_flex()
        .id("typing-left")
        .w(px(layout::LEFT_PANEL_WIDTH))
        .h_full()
        .flex_shrink_0()
        .bg(palette.nav)
        .border_r_1()
        .border_color(palette.border)
        .child(article_info_section(app, palette))
        .child(prompt_section(app))
        .child(unfamiliar_section(app))
        .into_any_element()
}

fn panel_title(text: &'static str, palette: Palette) -> AnyElement {
    div()
        .text_sm()
        .font_weight(FontWeight::BOLD)
        .text_color(palette.text)
        .child(text)
        .into_any_element()
}

fn info_row(label: &'static str, value: String, palette: Palette, wrap: bool) -> AnyElement {
    h_flex()
        .w_full()
        .items_start()
        .justify_between()
        .gap(px(8.))
        .text_xs()
        .child(div().flex_shrink_0().text_color(palette.muted).child(label))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_right()
                .when(!wrap, |this| this.truncate())
                .font_weight(FontWeight::BOLD)
                .text_color(palette.muted)
                .child(value),
        )
        .into_any_element()
}

/// 「成分」那一行：只剩三个百分数，按一级 / 二级 / 其他汉字分别用主题色、success、warning。
fn composition_row(composition: crate::article::Composition, palette: Palette) -> AnyElement {
    let (level1, level2, other) = composition.percentages();
    h_flex()
        .w_full()
        .items_start()
        .justify_between()
        .gap(px(8.))
        .text_xs()
        .child(
            div()
                .flex_shrink_0()
                .text_color(palette.muted)
                .child("成分"),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w(px(0.))
                .justify_end()
                .gap(px(4.))
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .text_color(palette.accent_bright)
                        .child(format!("{level1:.1}%")),
                )
                .child(div().text_color(palette.muted).child("·"))
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .text_color(palette.success)
                        .child(format!("{level2:.1}%")),
                )
                .child(div().text_color(palette.muted).child("·"))
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .text_color(palette.warning)
                        .child(format!("{other:.1}%")),
                ),
        )
        .into_any_element()
}

fn article_info_section(app: &AppView, palette: Palette) -> AnyElement {
    let Some(article) = &app.article else {
        return v_flex()
            .w_full()
            .px(px(12.))
            .py(px(12.))
            .gap(px(6.))
            .child(panel_title("文章信息", palette))
            .child(
                div()
                    .text_xs()
                    .text_color(palette.muted)
                    .child("还没有载入文章"),
            )
            .into_any_element();
    };
    // 统计在会话重建时算好 (见 ArticleStats)：render 只读缓存，不再扫全篇。
    let stats = app
        .article_stats
        .unwrap_or_else(|| crate::article::ArticleStats::compute(article));
    v_flex()
        .w_full()
        .flex_shrink_0()
        .px(px(12.))
        .py(px(12.))
        .gap(px(6.))
        .child(panel_title("文章信息", palette))
        .child(info_row("标题", article.title.clone(), palette, false))
        .child(info_row(
            "字符数 (可打)",
            format!("{}", stats.chars),
            palette,
            false,
        ))
        .child(info_row(
            "字词数",
            format!("{}", stats.words),
            palette,
            false,
        ))
        .child(info_row(
            "段数",
            format!("{}", stats.paragraphs),
            palette,
            false,
        ))
        .child(composition_row(stats.composition, palette))
        .into_any_element()
}

fn prompt_section(app: &AppView) -> AnyElement {
    let palette = app.palette;
    let hint = app
        .session
        .as_ref()
        .and_then(|session| session.current_hint(app.hint_mode()));
    let current = hint
        .as_ref()
        .map(|hint| hint.text.clone())
        .unwrap_or_default();
    let codes = hint
        .as_ref()
        .map(|hint| hint.codes.join(" "))
        .unwrap_or_default();
    let others = hint
        .as_ref()
        .map(|hint| hint.others.join(" "))
        .unwrap_or_default();
    v_flex()
        .w_full()
        .flex_shrink_0()
        .border_t_1()
        .border_color(palette.border)
        .px(px(12.))
        .py(px(12.))
        .gap(px(6.))
        .child(panel_title("提示信息", palette))
        // 当前字词与编码、重码是同一组信息，用同一套排版，不再单独放大。
        .child(info_row("当前", current, palette, true))
        .child(info_row("编码", codes, palette, true))
        .child(info_row("重码", others, palette, true))
        .into_any_element()
}

/// 次级正文统一灰色 (#737373)：在线解释正文、不熟字词里本次没打错的词。
const SUBTLE_TEXT: u32 = 0x737373;

/// 「不熟字词」与「在线解释」共用的小字卡底色：比侧栏底色略深 / 略浅，不抢文字。
fn soft_chip_bg(app: &AppView) -> Hsla {
    if app.mode.is_dark() {
        rgb(0x151515).into()
    } else {
        rgb(0xfbfbfb).into()
    }
}

fn unfamiliar_section(app: &AppView) -> AnyElement {
    let palette = app.palette;
    // 最新加入的排在最前；只改显示顺序，文章里仍按追加顺序存。
    let words: Vec<&str> = app
        .repo
        .items()
        .iter()
        .find(|article| {
            article.title == crate::article::UNFAMILIAR_TITLE || article.is_unfamiliar()
        })
        .map(|article| article.content.split_whitespace().collect())
        .unwrap_or_default();
    // 本次会话里打错过的词用 danger，其余累积下来的用次级灰。
    let subtle_text: Hsla = rgb(SUBTLE_TEXT).into();
    let word_color = |word: &str| {
        if app.typing.noted_errors.contains(word) {
            palette.danger
        } else {
            subtle_text
        }
    };
    let chip_bg = soft_chip_bg(app);
    v_flex()
        .w_full()
        .flex_1()
        .min_h(px(0.))
        .border_t_1()
        .border_color(palette.border)
        .child(
            div()
                .w_full()
                .flex_shrink_0()
                .px(px(12.))
                .pt(px(10.))
                .pb(px(6.))
                .child(panel_title("不熟字词", palette)),
        )
        .child(
            h_flex()
                .w_full()
                .flex_1()
                .min_h(px(0.))
                .flex_wrap()
                .items_start()
                .content_start()
                .gap(px(4.))
                .px(px(12.))
                .pb(px(8.))
                // 放不下的词 (包括只露出一半的) 直接裁掉，等窗口变大再显示。
                .overflow_hidden()
                .children(words.into_iter().rev().map(|word| {
                    div()
                        .px(px(4.))
                        .py(px(1.))
                        .rounded(px(2.))
                        .bg(chip_bg)
                        .text_xs()
                        .text_color(word_color(word))
                        .child(word.to_string())
                        .into_any_element()
                })),
        )
        .into_any_element()
}

// ---------------------------------------------------------------- 快捷设置

/// 快捷设置的点击遮罩：盖住整页内容，点空白处收起面板；面板本身用 `occlude` 挡开这一层。
///
/// 这一层挂在根视图上、不在页面容器里：页面容器为了裁掉窄窗口溢出的侧栏开了
/// `overflow_hidden`，面板要往上探进顶栏、与按钮只留 2px，挂在里面会被裁掉顶边。
pub fn quick_settings_overlay(app: &AppView, cx: &mut Context<AppView>) -> AnyElement {
    let palette = app.palette;
    div()
        .id("quick-settings-overlay")
        .absolute()
        .left_0()
        .right_0()
        .top(px(layout::TOP_BAR_HEIGHT))
        .bottom(px(layout::STATUS_BAR_HEIGHT))
        .occlude()
        .on_any_mouse_down(cx.listener(|this, _, _, cx| this.close_quick_settings(cx)))
        .child(quick_settings_panel(app, palette, cx))
        .into_any_element()
}

/// 面板本体：三组单选，对应设置页「打字」里的文章字词、高亮字词与自动空格。
fn quick_settings_panel(app: &AppView, palette: Palette, cx: &mut Context<AppView>) -> AnyElement {
    app.quick_settings.sync(&app.config.ui, cx);
    h_flex()
        .id("quick-settings-panel")
        .absolute()
        .top(px(QUICK_SETTINGS_TOP))
        .right(px(16.))
        .w(px(QUICK_SETTINGS_WIDTH))
        .items_start()
        .gap(px(16.))
        // 与下拉菜单、弹出菜单同一种表面：主题的 popover 底色 + 外圈描边与阴影。
        .popover_style(cx)
        .p(px(16.))
        // 挡住遮罩层：点面板里的空白或单选框都不该收起面板。
        .occlude()
        .child(quick_group(
            "文章字词",
            palette,
            app.quick_settings.order.clone(),
        ))
        .child(quick_group(
            "高亮字词",
            palette,
            app.quick_settings.hint.clone(),
        ))
        .child(quick_group(
            "自动空格",
            palette,
            app.quick_settings.auto_space.clone(),
        ))
        .into_any_element()
}

/// 一组：小标题 + 一列单选；三组在面板里并排成三列。
fn quick_group(
    title: &'static str,
    palette: Palette,
    group: Entity<ChoiceRadioGroup>,
) -> AnyElement {
    v_flex()
        .flex_shrink_0()
        .gap(px(6.))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text)
                .child(title),
        )
        .child(div().text_sm().child(group))
        .into_any_element()
}

// ---------------------------------------------------------------- 中间

/// 打字页文章 / 录入区的分隔条：按下只把线加粗到 3px，不换颜色；松开恢复 1px。
fn split_handle(
    ctx: &ResizeHandleContext,
    _window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    if !matches!(ctx.axis(), Axis::Vertical) {
        return None;
    }
    // 始终用常态边框色，按下时不再切到 active_handle。
    let color = cx.theme().border;
    let active = ctx.state().is_active();
    Some(
        div()
            .w_full()
            .h(if active { px(3.) } else { px(1.) })
            // 3px 以原来 1px 的线为中心，向上下各溢出 1px。
            .when(active, |this| this.relative().top(-px(1.)))
            .bg(color)
            .into_any_element(),
    )
}

fn center_column(app: &mut AppView, window: &mut Window, cx: &mut Context<AppView>) -> AnyElement {
    let palette = app.palette;
    let viewport_h = window.viewport_size().height.as_f32();
    // 默认高度：按窗口高度的固定比例；自定义模式换成拖动记住的高度。
    let default_h =
        (viewport_h * INPUT_HEIGHT_RATIO).clamp(INPUT_DEFAULT_MIN_HEIGHT, INPUT_DEFAULT_MAX_HEIGHT);
    if app.config.ui.input_height_mode != InputHeightMode::Custom {
        return v_flex()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .child(article_panel(app, window, cx))
            // 分隔线由录入区自己的上边框提供；这里不再补一条，否则会叠成双线。
            .child(
                div()
                    .w_full()
                    .h(px(default_h))
                    .flex_shrink_0()
                    .child(input_panel(app, palette, cx, default_h, window)),
            )
            .into_any_element();
    }

    // 自定义上限跟着窗口走：扣掉顶栏与状态栏后，给文章区留出至少 120px，最高 600px。
    // 窗口再矮也不能让上限低于录入区自己的 120px 下限，否则 clamp 会把文章区吃光。
    let center_h = (viewport_h - layout::TOP_BAR_HEIGHT - layout::STATUS_BAR_HEIGHT).max(0.0);
    let min_center_h = INPUT_MIN_HEIGHT + layout::ARTICLE_MIN_HEIGHT;
    if center_h < min_center_h {
        // 窗口矮到连两块的最小高度都放不下：整块按最小高度排版，外层自己裁切；
        // 不再用 clamp 算出一个小于下限的「可用高度」把文章区压没。
        return v_flex()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .min_h(px(min_center_h))
            .child(article_panel(app, window, cx))
            .child(
                div()
                    .w_full()
                    .h(px(INPUT_MIN_HEIGHT))
                    .flex_shrink_0()
                    .child(input_panel(app, palette, cx, INPUT_MIN_HEIGHT, window)),
            )
            .into_any_element();
    }
    let max_input_h =
        (center_h - layout::ARTICLE_MIN_HEIGHT).clamp(INPUT_MIN_HEIGHT, INPUT_MAX_HEIGHT);
    let saved = if app.config.ui.input_height > 0.0 {
        app.config
            .ui
            .input_height
            .clamp(INPUT_MIN_HEIGHT, max_input_h)
    } else {
        default_h
    };
    let weak = cx.entity().downgrade();
    v_flex()
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .child(
            v_resizable("typing-center-split")
                .with_handle_appearance(Rc::new(split_handle))
                .on_resize(move |state, _window, cx| {
                    let height = state
                        .read(cx)
                        .sizes()
                        .get(1)
                        .map(|size| size.as_f32())
                        .unwrap_or(0.0);
                    if height <= 0.0 {
                        return;
                    }
                    weak.update(cx, |this, cx| {
                        if (this.config.ui.input_height - height).abs() > 0.5 {
                            this.config.ui.input_height = height;
                            // 拖拽期间只记内存：松手 700ms 后由防抖合并成一次写盘。
                            this.schedule_config_save(cx);
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .child(
                    resizable_panel()
                        .size_range(px(INPUT_MIN_HEIGHT)..px(ARTICLE_PANEL_MAX_HEIGHT))
                        .child(article_panel(app, window, cx)),
                )
                .child(
                    resizable_panel()
                        .size(px(saved))
                        .size_range(px(INPUT_MIN_HEIGHT)..px(max_input_h))
                        .child(input_panel(app, palette, cx, saved, window)),
                ),
        )
        .into_any_element()
}

fn article_panel(app: &AppView, window: &mut Window, _cx: &mut Context<AppView>) -> AnyElement {
    let palette = app.palette;
    let Some((_article, session)) = app.article.as_ref().zip(app.session.as_ref()) else {
        return v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .items_center()
            .justify_center()
            .bg(palette.panel)
            .child(
                div()
                    .text_sm()
                    .text_color(palette.muted)
                    .child("到「文章」页导入、生成或选择一篇文章，然后回到这里开始打字"),
            )
            .into_any_element();
    };
    let unit_len = session
        .current_hint(app.hint_mode())
        .map(|hint| hint.char_len())
        .unwrap_or(1);
    div()
        .relative()
        .flex_1()
        .min_h(px(0.))
        .w_full()
        .bg(palette.panel)
        .child(
            div()
                .id("article-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&app.typing.article_scroll)
                .px(px(layout::ARTICLE_PAD_X))
                .py(px(layout::ARTICLE_PAD_Y))
                .child(article_text(app, session, &palette, unit_len, window)),
        )
        .child(
            div().absolute().inset_0().child(
                Scrollbar::vertical(&app.typing.article_scroll)
                    .id("article-scrollbar")
                    .viewport_from_layout(),
            ),
        )
        .into_any_element()
}

fn article_text(
    app: &AppView,
    session: &crate::typing::Session,
    palette: &Palette,
    unit_len: usize,
    window: &Window,
) -> AnyElement {
    let size = app.font_size();
    let text = session.text.clone();
    let byte_of = &session.byte_of;
    let finished = session.is_finished();
    let current_word = app.config.ui.current_word;
    let unit = session.pos..(session.pos + unit_len).min(session.target.len());
    let style_of = |index: usize| -> HighlightStyle {
        if !finished && unit.contains(&index) {
            return match current_word {
                CurrentWordStyle::Highlight => HighlightStyle {
                    color: Some(palette.cursor_fg),
                    background_color: Some(palette.cursor_bg),
                    ..Default::default()
                },
                // 下划线：字色与未打到的字一致；线在下面单独画 (要再低 1 逻辑像素，
                // 内置的 underline 位置由字体度量决定、动不了)。
                CurrentWordStyle::Underline => HighlightStyle {
                    color: Some(palette.article_dim),
                    ..Default::default()
                },
            };
        }
        // 打过且打对的用 success，打过但打错的用 danger，还没打到的用调色板的 article_dim。
        let color = match session.states[index] {
            CharState::Correct => palette.success,
            CharState::Wrong => palette.danger,
            CharState::Pending => palette.article_dim,
        };
        HighlightStyle {
            color: Some(color),
            ..Default::default()
        }
    };

    let n = session.target.len();
    let mut ranges: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut index = 0usize;
    while index < n {
        let style = style_of(index);
        let start = byte_of[index];
        let mut end = start + session.target[index].len_utf8();
        let mut next = index + 1;
        while next < n && byte_of[next] == end && style_of(next) == style {
            end += session.target[next].len_utf8();
            next += 1;
        }
        ranges.push((start..end, style));
        index = next;
    }

    let base = TextStyle {
        color: palette.article_dim,
        font_size: px(size).into(),
        line_height: relative(layout::ARTICLE_LINE_HEIGHT),
        ..Default::default()
    };
    let mut container = div()
        .relative()
        .w_full()
        .text_size(px(size))
        .line_height(relative(layout::ARTICLE_LINE_HEIGHT))
        .child(StyledText::new(text.clone()).with_default_highlights(&base, ranges));
    // 下划线模式的线是自绘的：位置从缓存的折行表算 (与自动滚动同一份 shaping
    // 结果)，不再每帧对全文重新排版，再比内置下划线位置低 1 像素。
    if current_word == CurrentWordStyle::Underline && !finished && !unit.is_empty() {
        let first = session.byte_of[unit.start];
        let last = unit.end - 1;
        let end = session.byte_of[last] + session.target[last].len_utf8();
        let wrap_width =
            app.typing.article_scroll.bounds().size.width.as_f32() - layout::ARTICLE_PAD_X * 2.0;
        // 折行表由 follow_article_scroll 按 (text, 字号, 宽度) 建好；对不上说明
        // 这一帧还没有缓存 (首次渲染、刚切到打字页)，下面临时排一次。
        let table_matches = app.typing.row_text == text
            && (app.typing.row_font - size).abs() <= f32::EPSILON
            && (app.typing.row_width - wrap_width).abs() <= 0.5;
        let segments = if table_matches {
            underline_segments(&app.typing.row_table, first..end)
        } else if wrap_width > 0.0 {
            // 第一次渲染或刚切到打字页时折行表还没建好：这一帧临时排一次，
            // 下一帧 follow_article_scroll 就会把表建好，之后一律走缓存。
            shape_row_table(window, &text, size, wrap_width)
                .map(|table| underline_segments(&table, first..end))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        for (x, y, width) in segments {
            container = container.child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(width.max(1.0)))
                    .h(px(CURRENT_WORD_UNDERLINE_THICKNESS))
                    .bg(palette.article_dim),
            );
        }
    }
    container.into_any_element()
}

/// 下划线模式下当前字词的线：按缓存的折行表切成若干段，返回每段的 `(x, y, 宽)`。
///
/// 这里不再调用 `shape_text`：折行与字形 x 都由 [`layout::RowTable`] 缓存，与自动
/// 滚动共用同一份结果；y 取内置下划线的基线位置再向下 [`CURRENT_WORD_UNDERLINE_OFFSET`]。
fn underline_segments(table: &layout::RowTable, bytes: Range<usize>) -> Vec<(f32, f32, f32)> {
    if bytes.start >= bytes.end {
        return Vec::new();
    }
    let mut segments = Vec::new();
    let mut row_index = 0usize;
    'paragraphs: for paragraph in &table.paragraphs {
        for row in &paragraph.rows {
            let row_start = paragraph.start + row.start;
            let row_end = paragraph.start + row.end;
            if row_end <= bytes.start {
                row_index += 1;
                continue;
            }
            if row_start >= bytes.end {
                break 'paragraphs;
            }
            let seg_start = bytes.start.max(row_start);
            let seg_end = bytes.end.min(row_end);
            if seg_start < seg_end {
                let x0 = row.x_at(seg_start - row_start);
                let x1 = row.x_at(seg_end - row_start);
                segments.push((
                    x0,
                    row_index as f32 * table.line_height
                        + row.underline_y
                        + CURRENT_WORD_UNDERLINE_OFFSET,
                    x1 - x0,
                ));
            }
            row_index += 1;
        }
    }
    segments
}

fn input_panel(
    app: &AppView,
    palette: Palette,
    cx: &mut Context<AppView>,
    panel_height: f32,
    window: &mut Window,
) -> AnyElement {
    let size = app.font_size();
    // 编辑器的上下内边距共 16px；把它的滚动视口取整到整行，超量滚动到底时末行才能正好
    // 顶到第一行，不会在它上面露出上一行的半截。余数留在面板底部（与编辑区同色，看不出来）。
    let line_h = line_height(window, size);
    let extra = if line_h > 0.0 {
        (panel_height - 1.0 - 2.0 * layout::CAPTURE_BUILTIN_PAD_Y - layout::CAPTURE_PAD_Y)
            .rem_euclid(line_h)
    } else {
        0.0
    };
    div()
        .id("input-panel")
        .relative()
        .w_full()
        .h_full()
        .min_h(px(0.))
        .overflow_hidden()
        .border_t_1()
        .border_color(palette.border)
        .bg(palette.panel)
        .pl(px(layout::CAPTURE_PAD_X))
        .pr(px(layout::CAPTURE_PAD_RIGHT))
        .pt(px(0.))
        .pb(px(layout::CAPTURE_PAD_Y + extra))
        .child(
            Editor::new(&app.typing.capture)
                .appearance(false)
                .bordered(false)
                .h_full()
                .font_family(cx.theme().font_family.clone())
                .text_size(px(size))
                .line_height(relative(layout::ARTICLE_LINE_HEIGHT))
                .text_color(palette.input_text),
        )
        .into_any_element()
}

// ---------------------------------------------------------------- 右栏

fn right_column(app: &mut AppView, cx: &mut Context<AppView>) -> AnyElement {
    let palette = app.palette;
    let metrics = app.session.as_ref().map(|session| session.metrics(app.now));
    let mut rows: Vec<(&'static str, String, Hsla)> = Vec::new();
    if let Some(m) = metrics {
        rows.push(("速度", format!("{:.1} 字/分", m.cpm), palette.accent_bright));
        rows.push(("击键", format!("{:.1} 键/分", m.kpm), palette.muted));
        rows.push(("码长", format!("{:.2}", m.code_len), palette.muted));
        rows.push((
            "正确率",
            format!("{:.1}%", m.accuracy * 100.0),
            palette.success,
        ));
        rows.push(("正确次数", format!("{}", m.correct_chars), palette.success));
        rows.push((
            "错误率",
            format!("{:.1}%", m.error_rate * 100.0),
            palette.danger,
        ));
        rows.push(("错误次数", format!("{}", m.error_keys), palette.danger));
        rows.push(("退格", format!("{}", m.backspaces), palette.muted));
        rows.push(("总击键", format!("{}", m.keystrokes), palette.muted));
        rows.push((
            "用时",
            crate::typing::format_duration(m.elapsed),
            palette.muted,
        ));
    }
    // 进度不走文字行，交给库里的 6px 进度条；没开始打字时停在 0%。
    let percent = metrics.map(|m| m.progress * 100.0).unwrap_or(0.0);
    app.progress
        .update(cx, |bar, cx| bar.set_value(percent, cx));
    v_flex()
        .id("typing-right")
        .w(px(layout::RIGHT_PANEL_WIDTH))
        .h_full()
        .flex_shrink_0()
        .bg(palette.nav)
        .border_l_1()
        .border_color(palette.border)
        .pt(px(12.))
        .child(
            v_flex()
                .w_full()
                .flex_shrink_0()
                .px(px(12.))
                .pb(px(10.))
                .gap(px(8.))
                .child(panel_title("实时数据", palette))
                .when(rows.is_empty(), |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(palette.muted)
                            .child("开始打字后这里显示统计数据"),
                    )
                })
                .children(rows.into_iter().map(|(label, value, color)| {
                    h_flex()
                        .w_full()
                        .justify_between()
                        .text_xs()
                        .child(div().text_color(palette.muted).child(label))
                        .child(
                            div()
                                .font_weight(FontWeight::BOLD)
                                .text_color(color)
                                .child(value),
                        )
                        .into_any_element()
                }))
                .when_some(metrics, |this, _| {
                    this.child(
                        v_flex()
                            .w_full()
                            .gap(px(8.))
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .text_xs()
                                    .child(div().text_color(palette.muted).child("进度"))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(palette.accent_bright)
                                            .child(format!("{percent:.1}%")),
                                    ),
                            )
                            .child(app.progress.clone()),
                    )
                }),
        )
        .child(online_explanation_section(app, palette, cx))
        .into_any_element()
}

// ---------------------------------------------------------------- 在线解释

fn online_explanation_section(
    app: &AppView,
    palette: Palette,
    cx: &mut Context<AppView>,
) -> AnyElement {
    let chip_bg = soft_chip_bg(app);
    let text_color: Hsla = rgb(SUBTLE_TEXT).into();
    let mut body = v_flex()
        .id("online-explanation-body")
        .w_full()
        .flex_1()
        .min_h(px(0.))
        .gap(px(6.))
        .px(px(12.))
        .pb(px(12.))
        .overflow_y_scroll()
        .track_scroll(&app.online.scroll);
    match &app.online.status {
        OnlineStatus::Idle => {
            body = body.child(online_hint("打字时这里显示当前字词的解释", text_color));
        }
        OnlineStatus::Loading => {
            body = body.child(online_hint("正在查询…", text_color));
        }
        OnlineStatus::Error(reason) => {
            body = body
                .child(online_hint("查询失败", palette.danger))
                .child(
                    div()
                        .w_full()
                        .text_xs()
                        .text_color(text_color)
                        .child(reason.clone()),
                )
                .child(
                    div()
                        .id("online-retry")
                        .text_xs()
                        .text_color(palette.accent_bright)
                        .child("重试")
                        .on_click(cx.listener(|this, _, _, cx| this.retry_online(cx))),
                );
        }
        OnlineStatus::Ready => match &app.online.entry {
            Some(entry) if !entry.readings.is_empty() => {
                for reading in &entry.readings {
                    if reading.pinyin.is_empty() && reading.explanation.is_empty() {
                        continue;
                    }
                    body = body.child(online_reading_block(
                        &reading.pinyin,
                        &reading.explanation,
                        chip_bg,
                        palette.accent_bright,
                        text_color,
                    ));
                }
            }
            _ => {
                body = body.child(online_hint("暂无释义", text_color));
            }
        },
    }

    let mut section = v_flex()
        .id("online-explanation")
        .w_full()
        .flex_1()
        .min_h(px(0.))
        .border_t_1()
        .border_color(palette.border)
        .child(
            div()
                .w_full()
                .px(px(12.))
                .pt(px(10.))
                .pb(px(6.))
                .child(panel_title("在线解释", palette)),
        )
        .child(body);
    if let Some(url) = app
        .online
        .entry
        .as_ref()
        .and_then(|entry| entry.source_url.clone())
    {
        // 双击仍然打开来源页，但悬停时保持普通箭头，不换成手形。
        section = section.on_click(cx.listener(move |_this, event: &ClickEvent, _window, cx| {
            if event.click_count() == 2 {
                cx.open_url(&url);
            }
        }));
    }
    section.into_any_element()
}

fn online_hint(text: &'static str, color: Hsla) -> AnyElement {
    div()
        .w_full()
        .text_xs()
        .text_color(color)
        .child(text)
        .into_any_element()
}

/// 一条读音：「音 + 拼音」一行，「释 + 解释」另起一行；多条读音各自成块。
fn online_reading_block(
    pinyin: &str,
    explanation: &str,
    chip_bg: Hsla,
    accent: Hsla,
    text_color: Hsla,
) -> AnyElement {
    let mut block = v_flex().w_full().items_start().gap(px(2.));
    if !pinyin.is_empty() {
        block = block.child(online_reading_line(
            "音", pinyin, chip_bg, accent, text_color, false,
        ));
    }
    if !explanation.is_empty() {
        block = block.child(online_reading_line(
            "释",
            explanation,
            chip_bg,
            accent,
            text_color,
            true,
        ));
    }
    block.into_any_element()
}

fn online_reading_line(
    label: &'static str,
    value: &str,
    chip_bg: Hsla,
    accent: Hsla,
    text_color: Hsla,
    grow: bool,
) -> AnyElement {
    let content = div()
        .min_w(px(0.))
        .text_xs()
        .text_color(text_color)
        .child(value.to_string());
    let content = if grow {
        content.flex_1()
    } else {
        content.flex_shrink_0()
    };
    h_flex()
        .w_full()
        .items_start()
        .gap(px(4.))
        .child(online_chip(label, chip_bg, accent))
        .child(content)
        .into_any_element()
}

fn online_chip(label: &'static str, background: Hsla, color: Hsla) -> AnyElement {
    div()
        .flex_shrink_0()
        .px(px(4.))
        .py(px(1.))
        .rounded(px(2.))
        .bg(background)
        .text_xs()
        .text_color(color)
        .child(label)
        .into_any_element()
}

// ---------------------------------------------------------------- 自动滚动与超量滚动

impl AppView {
    /// 当前单元不在视口里时，滚最小的一段让它完整显示。
    pub fn follow_article_scroll(&mut self, window: &Window) {
        if self.page != Page::Typing {
            return;
        }
        let Some(session) = self.session.as_ref() else {
            return;
        };
        if session.pos >= session.target.len() {
            return;
        }
        let unit_len = session
            .current_hint(self.hint_mode())
            .map(|hint| hint.char_len())
            .unwrap_or(1);
        let last = (session.pos + unit_len - 1).min(session.target.len() - 1);
        let (byte_first, byte_last) = (session.byte_of[session.pos], session.byte_of[last]);
        let font_size = self.font_size();
        let container = self.typing.article_scroll.bounds();
        let viewport_h = container.size.height.as_f32();
        let wrap_width = container.size.width.as_f32() - layout::ARTICLE_PAD_X * 2.0;
        let key = ScrollKey {
            pos: session.pos,
            unit_len,
            font_size,
            viewport_h,
            wrap_width,
        };
        if self.typing.scroll_key == Some(key) || viewport_h <= 0.0 || wrap_width <= 0.0 {
            return;
        }
        let text = session.text.clone();
        if self.typing.row_text != text
            || (self.typing.row_font - font_size).abs() > f32::EPSILON
            || (self.typing.row_width - wrap_width).abs() > 0.5
        {
            let Some(table) = shape_row_table(window, &text, font_size, wrap_width) else {
                return;
            };
            self.typing.row_text = text;
            self.typing.row_font = font_size;
            self.typing.row_width = wrap_width;
            self.typing.row_table = table;
        }
        let Some((row_first, row_last)) = self.typing.row_table.rows_of(byte_first, byte_last)
        else {
            return;
        };
        let line_h = self.typing.row_table.line_height;
        let unit_top = layout::ARTICLE_PAD_Y + row_first as f32 * line_h;
        let unit_bottom = layout::ARTICLE_PAD_Y + (row_last as f32 + 1.0) * line_h;
        let offset_y = self.typing.article_scroll.offset().y.as_f32();
        let max_scroll = self.typing.article_scroll.max_offset().y.as_f32();
        if let Some(next) =
            layout::follow_scroll_offset(unit_top, unit_bottom, offset_y, viewport_h, max_scroll)
        {
            self.typing
                .article_scroll
                .set_offset(point(px(0.), px(next)));
        }
        self.typing.scroll_key = Some(key);
    }

    /// 录入区只要内容超过一行就开启超量滚动：把末行顶到第一行。
    pub fn ensure_capture_scroll(&mut self, window: &mut Window, cx: &mut Context<AppView>) {
        let rows = {
            let state = self.typing.capture.read(cx);
            // 内容还没溢出过时不凭空造出可滚的空白；一旦滚过，就补足到「末行能顶到
            // 第一行」的行数 —— 与 v1 的口径一致。
            if state.scroll_offset().y >= px(-0.5) {
                0
            } else {
                let viewport = state.input_bounds().size.height.as_f32();
                let line_h = state.line_height().map(|h| h.as_f32()).unwrap_or(0.0);
                layout::capture_overscroll_rows(viewport, line_h)
            }
        };
        if rows != self.typing.overscroll_rows {
            self.typing.overscroll_rows = rows;
            let capture = self.typing.capture.clone();
            capture.update(cx, |state, cx| {
                state.set_scroll_beyond_last_line(Some(rows), window, cx)
            });
        }
    }
}

/// 文章区与录入框共用的行高：字号乘行高倍数后再像素对齐。
fn line_height(window: &Window, font_size: f32) -> f32 {
    let style = TextStyle {
        font_size: px(font_size).into(),
        line_height: relative(layout::ARTICLE_LINE_HEIGHT),
        ..Default::default()
    };
    let size = style.font_size.to_pixels(window.rem_size());
    window
        .pixel_snap(style.line_height.to_pixels(size.into(), window.rem_size()))
        .as_f32()
}

fn shape_row_table(
    window: &Window,
    text: &str,
    font_size: f32,
    wrap_width: f32,
) -> Option<layout::RowTable> {
    let style = TextStyle {
        font_size: px(font_size).into(),
        line_height: relative(layout::ARTICLE_LINE_HEIGHT),
        ..Default::default()
    };
    let size = style.font_size.to_pixels(window.rem_size());
    let line_h = line_height(window, font_size);
    let runs = [style.to_run(text.len())];
    let lines = window
        .text_system()
        .shape_text(text.into(), size, &runs, Some(px(wrap_width)), None)
        .ok()?;

    let mut line_start = 0usize;
    let mut paragraphs = Vec::with_capacity(lines.len());
    for line in &lines {
        let len = line.len();
        let unwrapped = &line.unwrapped_layout;
        let mut row_starts: Vec<usize> = line
            .wrap_boundaries()
            .iter()
            .map(|boundary| unwrapped.runs[boundary.run_ix].glyphs[boundary.glyph_ix].index)
            .collect();
        row_starts.insert(0, 0);
        let underline_y =
            underline_y_offset(px(line_h), unwrapped.ascent, unwrapped.descent).as_f32();
        let mut rows = Vec::with_capacity(row_starts.len());
        for (index, &start) in row_starts.iter().enumerate() {
            let end = row_starts.get(index + 1).copied().unwrap_or(len);
            // `x_for_index` 取「第一个 index >= 目标的字形位置」，越过行尾给行宽；
            // 先记下每一行的字形位置，下划线就不用每帧再问 layout 一次。
            let x_start = unwrapped.x_for_index(start);
            let width = (unwrapped.x_for_index(end) - x_start).as_f32();
            let mut columns: Vec<(usize, f32)> = Vec::new();
            for run in &unwrapped.runs {
                for glyph in &run.glyphs {
                    if glyph.index >= start && glyph.index < end {
                        columns.push((glyph.index - start, (glyph.position.x - x_start).as_f32()));
                    }
                }
            }
            rows.push(layout::RowMetrics {
                start,
                end,
                columns,
                width,
                underline_y,
            });
        }
        paragraphs.push(layout::ParagraphRows {
            start: line_start,
            len,
            rows,
        });
        line_start += len + 1;
    }
    Some(layout::RowTable {
        paragraphs,
        line_height: line_h,
    })
}

#[cfg(test)]
mod tests {
    // 不用 `use super::*`：父模块 glob 进来的 `gpui_kit::*` 里也有个 `test` 宏，
    // 会把 `#[test]` 抢过去，展开到递归上限。
    use super::{CURRENT_WORD_UNDERLINE_OFFSET, underline_segments};
    use crate::ui::layout;

    fn row(start: usize, end: usize) -> layout::RowMetrics {
        layout::RowMetrics {
            start,
            end,
            // 每个行内字符宽 10：三个字排成 0 / 10 / 20。
            columns: vec![(0, 0.0), (3, 10.0), (6, 20.0)],
            width: 30.0,
            underline_y: 5.0,
        }
    }

    /// 当前字词跨了两行时，下划线切成两段，y 按「全局行号 × 行高 + 下划线基线」算。
    #[test]
    fn underline_segments_split_across_rows() {
        let table = layout::RowTable {
            paragraphs: vec![layout::ParagraphRows {
                start: 0,
                len: 18,
                rows: vec![row(0, 9), row(9, 18)],
            }],
            line_height: 20.0,
        };

        // 第二个字 (3..6) 与下一行的第一个字 (9..12)，中间跨行。
        let segments = underline_segments(&table, 3..12);
        assert_eq!(segments.len(), 2, "{segments:?}");
        assert_eq!(
            segments[0],
            (10.0, 5.0 + CURRENT_WORD_UNDERLINE_OFFSET, 20.0)
        );
        assert_eq!(
            segments[1],
            (0.0, 20.0 + 5.0 + CURRENT_WORD_UNDERLINE_OFFSET, 10.0)
        );

        // 完全落在同一行里：只有一段，宽度是两个字的位置差。
        let segments = underline_segments(&table, 3..9);
        assert_eq!(
            segments,
            vec![(10.0, 5.0 + CURRENT_WORD_UNDERLINE_OFFSET, 20.0)]
        );

        // 空区间不画线。
        assert!(underline_segments(&table, 3..3).is_empty());
    }
}
