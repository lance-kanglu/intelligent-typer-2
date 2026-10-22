//! 「打字」页：左信息栏、中间文章与录入区、右实时数据。

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::base::{ResizeHandleContext, resizable_panel, v_resizable};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::ThemeStyled as _;
use gpui_kit::component::input::Editor;
use gpui_kit::component::radio::Radio;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::{AppView, ScrollKey};
use crate::article::OrderMode;
use crate::config::{AutoSpaceMode, FontTier, InputHeightMode};
use crate::pages::Page;
use crate::theme::Palette;
use crate::typing::{CharState, HintMode};
use crate::ui::layout;

/// 「快捷设置」面板的宽度：五组单选框排在一列，最长的「仅分词乱序时开启」也放得下。
const QUICK_SETTINGS_WIDTH: f32 = 360.;

pub fn typing_page(
    app: &mut AppView,
    window: &mut Window,
    cx: &mut Context<AppView>,
) -> AnyElement {
    app.follow_article_scroll(window);
    app.ensure_capture_scroll(window, cx);
    let left = app.config.ui.show_left_panel;
    let right = app.config.ui.show_right_panel;

    let mut page = h_flex().relative().size_full().min_h(px(0.));
    if left {
        page = page.child(left_column(app, cx));
    }
    page = page.child(center_column(app, window, cx));
    if right {
        page = page.child(right_column(app, cx));
    }
    // 快捷设置盖在整页内容上：点面板外面收起，面板本身挡住这些点击。
    if app.quick_settings_open {
        page = page.child(quick_settings_overlay(app, cx));
    }
    page.into_any_element()
}

// ---------------------------------------------------------------- 左栏

fn left_column(app: &AppView, cx: &mut Context<AppView>) -> AnyElement {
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
        .child(prompt_section(app, cx))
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

/// 「成分」那一行：只剩三个百分数，按一级 / 二级 / 其他分别用主题色、success、warning。
fn composition_row(article: &crate::article::Article, palette: Palette) -> AnyElement {
    let (level1, level2, other) = article.composition().percentages();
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
    v_flex()
        .w_full()
        .flex_shrink_0()
        .px(px(12.))
        .py(px(12.))
        .gap(px(6.))
        .child(panel_title("文章信息", palette))
        .child(info_row("标题", article.title.clone(), palette, false))
        .child(info_row(
            "字符数 (换行除外)",
            format!("{}", article.char_count_without_newlines()),
            palette,
            false,
        ))
        .child(info_row(
            "字词数",
            format!("{}", article.word_count()),
            palette,
            false,
        ))
        .child(info_row(
            "段数",
            format!("{}", article.paragraph_count()),
            palette,
            false,
        ))
        .child(composition_row(article, palette))
        .into_any_element()
}

fn prompt_section(app: &AppView, cx: &App) -> AnyElement {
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
    let _ = cx;
    v_flex()
        .w_full()
        .flex_shrink_0()
        .border_t_1()
        .border_color(palette.border)
        .px(px(12.))
        .py(px(12.))
        .gap(px(6.))
        .child(panel_title("提示信息", palette))
        // 当前字词与下面的编码、重码用同一种颜色：三行是一组信息，不该有一行更抢眼。
        .child(div().text_xl().text_color(palette.muted).child(current))
        .child(info_row("编码", codes, palette, true))
        .child(info_row("重码", others, palette, true))
        .into_any_element()
}

fn unfamiliar_section(app: &AppView) -> AnyElement {
    let palette = app.palette;
    v_flex()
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
                .child(panel_title("不熟字词", palette)),
        )
        .child(
            div()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .px(px(8.))
                .pb(px(8.))
                // 不熟字词是只读的展示框，右击不该弹出剪切 / 粘贴那一套；
                // 输入框自带的菜单挂在它的外层元素上，只能在这一层捕获阶段拦掉。
                .capture_any_mouse_down(|event, _, cx| {
                    if event.button == MouseButton::Right {
                        cx.stop_propagation();
                    }
                })
                .child(app.unfamiliar_field.clone()),
        )
        .into_any_element()
}

// ---------------------------------------------------------------- 快捷设置

/// 快捷设置的点击遮罩：盖住整页内容，点空白处收起面板；面板本身用 `occlude` 挡开这一层。
fn quick_settings_overlay(app: &AppView, cx: &mut Context<AppView>) -> AnyElement {
    let palette = app.palette;
    div()
        .id("quick-settings-overlay")
        .absolute()
        .inset_0()
        .occlude()
        .on_any_mouse_down(cx.listener(|this, _, _, cx| this.close_quick_settings(cx)))
        .child(quick_settings_panel(app, palette, cx))
        .into_any_element()
}

/// 面板本体：五组单选框，分别对应设置页「打字」的五个下拉菜单。
fn quick_settings_panel(app: &AppView, palette: Palette, cx: &mut Context<AppView>) -> AnyElement {
    let weak = cx.entity().downgrade();
    let ui = &app.config.ui;

    let font_options = FontTier::all()
        .into_iter()
        .enumerate()
        .map(|(index, tier)| {
            let weak = weak.clone();
            quick_radio(
                ("quick-font", index),
                tier.label(),
                ui.font_tier == tier,
                move |_window, cx| {
                    weak.update(cx, |this, cx| this.set_font_tier(tier, cx))
                        .ok();
                },
            )
        })
        .collect::<Vec<_>>();

    let order_options = OrderMode::all()
        .into_iter()
        .enumerate()
        .map(|(index, mode)| {
            let weak = weak.clone();
            quick_radio(
                ("quick-order", index),
                mode.label(),
                ui.order_mode == mode,
                move |window, cx| {
                    weak.update(cx, |this, cx| this.set_order_mode(mode, window, cx))
                        .ok();
                },
            )
        })
        .collect::<Vec<_>>();

    let hint_options = HintMode::all()
        .into_iter()
        .enumerate()
        .map(|(index, mode)| {
            let weak = weak.clone();
            quick_radio(
                ("quick-hint", index),
                mode.label(),
                ui.hint_mode == mode,
                move |_window, cx| {
                    weak.update(cx, |this, cx| this.set_hint_mode(mode, cx))
                        .ok();
                },
            )
        })
        .collect::<Vec<_>>();

    let auto_space_options = AutoSpaceMode::all()
        .into_iter()
        .enumerate()
        .map(|(index, mode)| {
            let weak = weak.clone();
            quick_radio(
                ("quick-auto-space", index),
                mode.label(),
                ui.auto_space == mode,
                move |window, cx| {
                    weak.update(cx, |this, cx| this.set_auto_space(mode, window, cx))
                        .ok();
                },
            )
        })
        .collect::<Vec<_>>();

    let input_height_options = InputHeightMode::all()
        .into_iter()
        .enumerate()
        .map(|(index, mode)| {
            let weak = weak.clone();
            quick_radio(
                ("quick-input-height", index),
                mode.label(),
                ui.input_height_mode == mode,
                move |_window, cx| {
                    weak.update(cx, |this, cx| this.set_input_height_mode(mode, cx))
                        .ok();
                },
            )
        })
        .collect::<Vec<_>>();

    v_flex()
        .id("quick-settings-panel")
        .absolute()
        .top(px(8.))
        .right(px(16.))
        .w(px(QUICK_SETTINGS_WIDTH))
        // 与下拉菜单、弹出菜单同一种表面：主题的 popover 底色 + 外圈描边与阴影。
        .popover_style(cx)
        .p(px(16.))
        .gap(px(14.))
        // 挡住遮罩层：点面板里的空白或单选框都不该收起面板。
        .occlude()
        .child(quick_group("字号", palette, font_options))
        .child(quick_group("文章字词", palette, order_options))
        .child(quick_group("高亮字词", palette, hint_options))
        .child(quick_group("自动空格", palette, auto_space_options))
        .child(quick_group("录入区高度", palette, input_height_options))
        .into_any_element()
}

/// 一组：小标题 + 若干单选框，放不下时整行换行。
fn quick_group(title: &'static str, palette: Palette, options: Vec<AnyElement>) -> AnyElement {
    v_flex()
        .w_full()
        .gap(px(6.))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text)
                .child(title),
        )
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap(px(10.))
                .children(options),
        )
        .into_any_element()
}

/// 一枚单选框：标签字号统一用 `text_sm()`。
fn quick_radio(
    id: (&'static str, usize),
    label: &'static str,
    checked: bool,
    on_pick: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    Radio::new(id)
        .label(label)
        .checked(checked)
        .text_sm()
        .on_change(move |_, window, cx| on_pick(window, cx))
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
    let default_h = (viewport_h * 0.34).clamp(150., 320.);
    if app.config.ui.input_height_mode != InputHeightMode::Custom {
        return v_flex()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .child(article_panel(app, window, cx)),
            )
            // 静态分隔线：默认模式保留这条线，但不接拖动。
            .child(div().w_full().h(px(1.)).flex_shrink_0().bg(palette.border))
            .child(
                div()
                    .w_full()
                    .h(px(default_h))
                    .flex_shrink_0()
                    .child(input_panel(app, palette, cx)),
            )
            .into_any_element();
    }

    let saved = if app.config.ui.input_height > 0.0 {
        app.config.ui.input_height.clamp(120., 400.)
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
                            this.save_config(cx);
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .child(
                    resizable_panel()
                        .size_range(px(120.)..px(2000.))
                        .child(article_panel(app, window, cx)),
                )
                .child(
                    resizable_panel()
                        .size(px(saved))
                        .size_range(px(120.)..px(400.))
                        .child(input_panel(app, palette, cx)),
                ),
        )
        .into_any_element()
}

fn article_panel(app: &AppView, _window: &mut Window, _cx: &mut Context<AppView>) -> AnyElement {
    let palette = app.palette;
    let Some((article, session)) = app.article.as_ref().zip(app.session.as_ref()) else {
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
    let _ = article;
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
                .child(article_text(app, session, &palette, unit_len)),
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
) -> AnyElement {
    let size = app.font_size();
    let text = session.text.clone();
    let byte_of = &session.byte_of;
    let finished = session.is_finished();
    let unit = session.pos..(session.pos + unit_len).min(session.target.len());
    let style_of = |index: usize| -> HighlightStyle {
        if !finished && unit.contains(&index) {
            return HighlightStyle {
                color: Some(palette.cursor_fg),
                background_color: Some(palette.cursor_bg),
                ..Default::default()
            };
        }
        // 打过且打对的用 success，打过但打错的用 danger，还没打到的固定 `#a1a1a1`。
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
    div()
        .w_full()
        .text_size(px(size))
        .line_height(relative(layout::ARTICLE_LINE_HEIGHT))
        .child(StyledText::new(text).with_default_highlights(&base, ranges))
        .into_any_element()
}

fn input_panel(app: &AppView, palette: Palette, cx: &mut Context<AppView>) -> AnyElement {
    let size = app.font_size();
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
        // 上边框占掉的 1px 从外层内边距里扣掉：文章区没有这条边框，
        // 这样两边的第一行文字才落在同一条基线上。
        .pt(px(layout::CAPTURE_PAD_Y - 1.0))
        .pb(px(layout::CAPTURE_PAD_Y))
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
        .px(px(12.))
        .py(px(12.))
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
        })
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
    let line_height = window
        .pixel_snap(style.line_height.to_pixels(size.into(), window.rem_size()))
        .as_f32();
    let runs = [style.to_run(text.len())];
    let lines = window
        .text_system()
        .shape_text(text.into(), size, &runs, Some(px(wrap_width)), None)
        .ok()?;

    let mut line_start = 0usize;
    let mut paragraphs = Vec::with_capacity(lines.len());
    for line in &lines {
        let len = line.len();
        let row_starts: Vec<usize> = line
            .wrap_boundaries()
            .iter()
            .map(|boundary| line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index)
            .collect();
        paragraphs.push((line_start, len, row_starts));
        line_start += len + 1;
    }
    Some(layout::RowTable {
        paragraphs,
        line_height,
    })
}
