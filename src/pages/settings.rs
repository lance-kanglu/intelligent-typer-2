//! 「设置」页：路径、打字与 AI 配置。

use std::path::PathBuf;

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::AppView;
use crate::config::{FontTier, native_path};
use crate::pages::{Nav, field_column, page_body, page_nav, section};
use crate::theme::Palette;

const NAV: Nav = Nav::new("settings-nav", "设置导航", &["路径", "打字", "AI 配置"]);

/// 「新增配置」正在填写的那一行。
pub struct PendingAi {
    pub name: Entity<InputState>,
    pub base_url: Entity<InputState>,
    pub api_key: Entity<InputState>,
}

pub fn settings_page(app: &mut AppView, _window: &mut Window, cx: &mut Context<AppView>) -> AnyElement {
    let palette = app.palette;
    let show_nav = app.config.ui.show_left_panel;
    let mut page = h_flex().size_full().min_h(px(0.));
    if show_nav {
        let selected = app.settings_sections.selected;
        page = page.child(page_nav(&NAV, selected, palette, cx, |this, index, cx| {
            this.settings_sections.select(index, cx)
        }));
    }
    page.child(page_body(
        "settings-body",
        &app.settings_sections,
        [
            path_section(app, palette, cx),
            typing_section(app, palette),
            ai_config_section(app, palette, cx),
        ],
    ))
    .into_any_element()
}

fn path_section(app: &AppView, palette: Palette, cx: &mut Context<AppView>) -> AnyElement {
    section(
        "路径",
        "配置文件与文章目录由程序维护；码表可以是 .dict.yaml、.schema.yaml、方案 .zip 或 .txt 散表",
        palette,
    )
    .child(path_row(
        "配置文件",
        &app.settings.config_field,
        palette,
        vec![
            path_button("cfg-open", "打开", palette, cx, {
                let path = app.paths.config.clone();
                move |this, _window, cx| this.open_path(path.clone(), cx)
            }),
            path_button("cfg-copy", "复制", palette, cx, {
                let path = native_path(&app.paths.config);
                move |this, _window, cx| this.copy_text(path.clone(), "配置文件路径", cx)
            }),
        ],
    ))
    .child(path_row(
        "文章目录",
        &app.settings.articles_field,
        palette,
        vec![
            path_button("articles-open", "打开", palette, cx, {
                let path = app.paths.articles.clone();
                move |this, _window, cx| this.open_path(path.clone(), cx)
            }),
            path_button("articles-copy", "复制", palette, cx, {
                let path = native_path(&app.paths.articles);
                move |this, _window, cx| this.copy_text(path.clone(), "文章目录", cx)
            }),
        ],
    ))
    .child(path_row(
        "码表文件",
        &app.settings.dict_field,
        palette,
        vec![
            path_button("dict-browse", "浏览", palette, cx, |this, _window, cx| {
                this.browse_dict(cx)
            }),
            path_button("dict-reload", "刷新", palette, cx, |this, window, cx| {
                this.load_dict(window, cx)
            }),
        ],
    ))
    .into_any_element()
}

fn path_row(
    label: &'static str,
    state: &Entity<InputState>,
    palette: Palette,
    buttons: Vec<AnyElement>,
) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .gap(px(8.))
        .mt(px(4.))
        .child(
            div()
                .w(px(72.))
                .flex_shrink_0()
                .text_sm()
                .text_color(palette.text)
                .child(label),
        )
        .child(div().flex_1().min_w(px(0.)).child(Input::new(state).readonly(true)))
        .child(h_flex().flex_shrink_0().items_center().gap(px(8.)).children(buttons))
        .into_any_element()
}

fn path_button(
    id: &'static str,
    label: &'static str,
    _palette: Palette,
    cx: &mut Context<AppView>,
    action: impl Fn(&mut AppView, &mut Window, &mut Context<AppView>) + 'static,
) -> AnyElement {
    Button::new(id)
        .small()
        .label(label)
        .on_click(cx.listener(move |this, _, window, cx| action(this, window, cx)))
        .into_any_element()
}

fn typing_section(app: &AppView, palette: Palette) -> AnyElement {
    section(
        "打字",
        "文章区与录入区共用这个字号，两边永远保持一致",
        palette,
    )
    .child(
        h_flex()
            .w_full()
            .gap(px(16.))
            .mt(px(8.))
            .child(field_column("字号", palette, app.settings.font_select.clone()))
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(palette.muted)
                    .child(format!(
                        "当前 {} 号 ({}px)，小 / 标准 / 较大 / 大分别对应 text_sm / text_base / text_lg / text_xl",
                        app.config.ui.font_tier.label(),
                        app.config.ui.font_tier.px()
                    )),
            ),
    )
    .into_any_element()
}

// ---------------------------------------------------------------- AI 配置

fn ai_config_section(app: &AppView, palette: Palette, cx: &mut Context<AppView>) -> AnyElement {
    let weak = cx.entity().downgrade();
    let danger = palette.wrong;
    let providers = app.config.ai.clone();
    let mut table = v_flex()
        .w_full()
        .mt(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(palette.border)
        .overflow_hidden()
        .child(
            h_flex()
                .w_full()
                .h(px(34.))
                .px(px(12.))
                .gap(px(8.))
                .items_center()
                .bg(palette.muted_bg)
                .border_b_1()
                .border_color(palette.border)
                .text_xs()
                .text_color(palette.muted)
                .child(div().w(px(160.)).flex_shrink_0().child("配置名称"))
                .child(div().flex_1().min_w(px(0.)).child("接口地址"))
                .child(div().flex_1().min_w(px(0.)).child("API Key"))
                .child(div().w(px(96.)).flex_shrink_0().child("操作")),
        );
    for (index, provider) in providers.iter().enumerate() {
        let name = provider.name.clone();
        let base_url = provider.base_url.clone();
        let key_display = mask_key(&provider.api_key);
        let weak = weak.clone();
        let menu_name = name.clone();
        let menu_key = provider.api_key.clone();
        let menu_rename = name.clone();
        let menu_delete = name.clone();
        let row_id = ElementId::Name(format!("ai-config-row-{index}").into());
        table = table.child(
            h_flex()
                .id(row_id)
                .w_full()
                .h(px(40.))
                .px(px(12.))
                .gap(px(8.))
                .items_center()
                .border_b_1()
                .border_color(palette.border)
                .text_sm()
                .hover(|this| this.bg(palette.muted_bg))
                .child(
                    div()
                        .w(px(160.))
                        .flex_shrink_0()
                        .truncate()
                        .text_color(palette.text)
                        .child(name),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(base_url),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(key_display),
                )
                .child(
                    div()
                        .w(px(96.))
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(palette.muted)
                        .child("右击查看"),
                )
                .context_menu(move |menu, _window, _cx| {
                    let weak_copy = weak.clone();
                    let weak_rename = weak.clone();
                    let weak_delete = weak.clone();
                    let key = menu_key.clone();
                    let name_copy = menu_name.clone();
                    let name_rename = menu_rename.clone();
                    let name_delete = menu_delete.clone();
                    menu.item(PopupMenuItem::new("复制").on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(key.clone()));
                        weak_copy
                            .update(cx, |this, cx| {
                                this.set_status(
                                    format!("已复制「{}」的 API Key", name_copy),
                                    cx,
                                )
                            })
                            .ok();
                    }))
                    .item(PopupMenuItem::new("重命名").on_click(move |_, window, cx| {
                        weak_rename
                            .update(cx, |this, cx| {
                                this.rename_ai(&name_rename, window, cx)
                            })
                            .ok();
                    }))
                    .separator()
                    .item(
                        PopupMenuItem::element(move |_, _| {
                            div().text_color(danger).child("删除配置")
                        })
                        .on_click(move |_, _, cx| {
                            weak_delete
                                .update(cx, |this, cx| this.remove_ai(&name_delete, cx))
                                .ok();
                        }),
                    )
                }),
        );
    }
    table = table.child(match &app.settings.pending_ai {
        Some(pending) => h_flex()
            .w_full()
            .h(px(44.))
            .px(px(12.))
            .gap(px(8.))
            .items_center()
            .border_b_1()
            .border_color(palette.border)
            .child(div().w(px(160.)).flex_shrink_0().child(Input::new(&pending.name).small()))
            .child(div().flex_1().min_w(px(0.)).child(Input::new(&pending.base_url).small()))
            .child(div().flex_1().min_w(px(0.)).child(Input::new(&pending.api_key).small()))
            .child(
                h_flex()
                    .w(px(180.))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        Button::new("ai-test-add")
                            .small()
                            .label(if app.settings.testing_ai {
                                "测试中…"
                            } else {
                                "测试并添加"
                            })
                            .disabled(app.settings.testing_ai)
                            .on_click(cx.listener(|this, _, _, cx| this.test_and_add_ai(cx))),
                    )
                    .child(
                        Button::new("ai-cancel-add")
                            .small()
                            .label("取消")
                            .disabled(app.settings.testing_ai)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_add_ai(cx))),
                    ),
            )
            .into_any_element(),
        None => h_flex()
            .w_full()
            .h(px(36.))
            .px(px(12.))
            .items_center()
            .text_xs()
            .text_color(palette.muted)
            .child(if providers.is_empty() {
                "还没有配置：点下面的「新增配置」"
            } else {
                "右击一行可以复制 API Key、重命名或删除配置"
            })
            .into_any_element(),
    });

    section(
        "AI 配置",
        "一份配置对应一个接口地址与 API Key；「测试并添加」会先请求 /models 验证地址与密钥",
        palette,
    )
    .child(h_flex().w_full().items_center().mt(px(4.)).child(app.add_ai_button.clone()))
    .child(table)
    .into_any_element()
}

fn mask_key(key: &str) -> String {
    let key = key.trim();
    if key.is_empty() {
        return "—".into();
    }
    let count = key.chars().count();
    if count <= 8 {
        return "•".repeat(count);
    }
    let head: String = key.chars().take(4).collect();
    let tail: String = key.chars().skip(count - 4).collect();
    format!("{head}{}{tail}", "•".repeat(8))
}

// ---------------------------------------------------------------- 动作

impl AppView {
    pub fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !path.exists() {
            self.set_error(format!("路径不存在：{}", path.display()), cx);
            return;
        }
        cx.open_with_system(&path);
        self.set_status(format!("已打开 {}", path.display()), cx);
    }

    pub fn copy_text(&mut self, text: String, what: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.set_status(format!("已复制{what}"), cx);
    }

    pub fn browse_dict(&mut self, cx: &mut Context<Self>) {
        // 文件对话框会跑自己的模态消息循环，必须在专用线程上弹。
        self.run_background(
            cx,
            || {
                // 传 0 当 owner：没有宿主窗口时对话框仍能弹出来。
                crate::platform::open_dict_dialog(0)
            },
            |this, path, window, cx| {
                if let Some(path) = path {
                    this.config.dict_path = native_path(&path);
                    this.load_dict(window, cx);
                }
            },
        );
    }
}
