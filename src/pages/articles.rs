//! 「文章」页：文章列表、文章编辑、AI 生成与码表生成。

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::input::{Input, InputState, Textarea};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::{AppView, DEFAULT_PROMPT};
use crate::article::{Article, ArticleSource, UNFAMILIAR_TITLE};
use crate::pages::{Nav, field_column, page_body, page_nav, section};
use crate::rime::analysis::{self, EntryShape};
use crate::theme::Palette;

const NAV: Nav = Nav::new(
    "articles-nav",
    "文章导航",
    &["文章列表", "文章编辑", "AI 生成", "码表生成"],
);

pub fn articles_page(app: &mut AppView, _window: &mut Window, cx: &mut Context<AppView>) -> AnyElement {
    let palette = app.palette;
    let show_nav = app.config.ui.show_left_panel;
    let mut page = h_flex().size_full().min_h(px(0.));
    if show_nav {
        let selected = app.article_sections.selected;
        page = page.child(page_nav(&NAV, selected, palette, cx, |this, index, cx| {
            this.article_sections.select(index, cx)
        }));
    }
    page.child(page_body(
        "articles-body",
        &app.article_sections,
        [
            article_list_section(app, cx),
            article_editor_section(app, palette, cx),
            ai_section(app, palette, cx),
            dict_section(app, palette, cx),
        ],
    ))
    .into_any_element()
}

// ---------------------------------------------------------------- 文章列表

fn article_list_section(app: &AppView, cx: &mut Context<AppView>) -> AnyElement {
    let palette = app.palette;
    let rows: Vec<(String, String, String, usize, String)> = app
        .repo
        .items()
        .iter()
        .map(|article| {
            (
                article.id.clone(),
                article.title.clone(),
                article.modified_display(),
                article.word_count(),
                article.best_display(),
            )
        })
        .collect();
    let weak = cx.entity().downgrade();
    let danger = palette.wrong;

    let table = v_flex()
        .w_full()
        .rounded(px(8.))
        .border_1()
        .border_color(palette.border)
        .overflow_hidden()
        .child(table_header(palette))
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            let (id, title, modified, words, best) = row;
            let weak = weak.clone();
            let id_for_menu = id.clone();
            let title_for_row = title.clone();
            let is_unfamiliar = title == UNFAMILIAR_TITLE;
            let row_id = ElementId::Name(format!("article-row-{index}").into());
            h_flex()
                .id(row_id)
                .w_full()
                .h(px(38.))
                .px(px(12.))
                .gap(px(8.))
                .items_center()
                .border_b_1()
                .border_color(palette.border)
                .text_sm()
                .cursor_pointer()
                .hover(|this| this.bg(palette.muted_bg))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .font_weight(if is_unfamiliar {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_unfamiliar { palette.accent } else { palette.text })
                        .child(title_for_row),
                )
                .child(
                    div()
                        .w(px(150.))
                        .flex_shrink_0()
                        .truncate()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(modified),
                )
                .child(
                    div()
                        .w(px(90.))
                        .flex_shrink_0()
                        .text_right()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(format!("{words}")),
                )
                .child(
                    div()
                        .w(px(120.))
                        .flex_shrink_0()
                        .text_right()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(best),
                )
                .context_menu(move |menu, _window, _cx| {
                    crate::app::row_menu(id_for_menu.clone(), menu, weak.clone(), danger)
                })
                .into_any_element()
        }));

    section(
        "文章列表",
        "支持拖入 .txt 或 .md 文件导入；右击一行可编辑、复制、重命名、导出或删除",
        palette,
    )
    .child(
        div()
            .id("article-table-drop")
            .w_full()
            .mt(px(8.))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.import_paths(paths.paths().to_vec(), window, cx);
            }))
            .when(app.repo.items().is_empty(), |this| {
                this.child(
                    div()
                        .w_full()
                        .h(px(80.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(palette.border)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .text_color(palette.muted)
                        .child("还没有文章：点「导入文章」，或把 .txt / .md 文件拖到这里"),
                )
            })
            .when(!app.repo.items().is_empty(), |this| this.child(table)),
    )
    .child(
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .mt(px(4.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(app.import_button.clone())
                    .child(app.restore_button.clone()),
            )
            .child(app.undo_button.clone()),
    )
    .into_any_element()
}

fn table_header(palette: Palette) -> AnyElement {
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
        .child(div().flex_1().min_w(px(0.)).child("文章名称"))
        .child(div().w(px(150.)).flex_shrink_0().child("修改时间"))
        .child(div().w(px(90.)).flex_shrink_0().text_right().child("字词数"))
        .child(div().w(px(120.)).flex_shrink_0().text_right().child("最佳记录"))
        .into_any_element()
}

// ---------------------------------------------------------------- 文章编辑

fn article_editor_section(
    app: &AppView,
    palette: Palette,
    cx: &mut Context<AppView>,
) -> AnyElement {
    let content = app.editor.content_text(cx);
    let stats = Article::new("预览", content, ArticleSource::Imported);
    let composition = stats.composition();
    section(
        "文章编辑",
        "保存时会校验标题；标题已存在会询问是否覆盖",
        palette,
    )
    .child(
        v_flex()
            .w_full()
            .mt(px(8.))
            .gap(px(4.))
            .child(label("文章标题", palette))
            .child(Input::new(&app.editor.title)),
    )
    .child(
        v_flex()
            .w_full()
            .gap(px(4.))
            .child(label("文章内容", palette))
            .child(Textarea::new(&app.editor.content).h(px(220.))),
    )
    .child(
        v_flex()
            .w_full()
            .gap(px(6.))
            .child(label("文章信息", palette))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(24.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(4.))
                            .child(stat_row("字符数", &stats.char_count().to_string(), palette))
                            .child(stat_row("字词数", &stats.word_count().to_string(), palette))
                            .child(stat_row("段数", &stats.paragraph_count().to_string(), palette)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(4.))
                            .child(stat_row("一级字表", &format!("{:.1}%", composition.percentages().0), palette))
                            .child(stat_row("二级字表", &format!("{:.1}%", composition.percentages().1), palette))
                            .child(stat_row("其他字符", &format!("{:.1}%", composition.percentages().2), palette)),
                    ),
            ),
    )
    .child(
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(app.save_button.clone())
                    .child(app.export_button.clone())
                    .child(app.fill_button.clone()),
            )
            .child(app.clear_button.clone()),
    )
    .into_any_element()
}

fn stat_row(label_text: &'static str, value: &str, palette: Palette) -> AnyElement {
    h_flex()
        .w_full()
        .justify_between()
        .text_sm()
        .child(div().text_color(palette.muted).child(label_text))
        .child(
            div()
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text)
                .child(value.to_string()),
        )
        .into_any_element()
}

fn label(text: &'static str, palette: Palette) -> AnyElement {
    div().text_sm().text_color(palette.text).child(text).into_any_element()
}

// ---------------------------------------------------------------- AI 生成

fn ai_section(app: &AppView, palette: Palette, cx: &mut Context<AppView>) -> AnyElement {
    let no_provider = app.ai.provider_names.is_empty();
    section(
        "AI 生成",
        "用「设置 → AI 配置」里配好的接口生成练习文章，结果会填入上方文章编辑",
        palette,
    )
    .child(
        h_flex()
            .w_full()
            .gap(px(16.))
            .mt(px(8.))
            .child(field_column(
                "AI 配置",
                palette,
                v_flex()
                    .gap(px(4.))
                    .child(app.ai.provider.clone())
                    .when(no_provider, |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(palette.warn)
                                .child("还没有 AI 配置，先到「设置 → AI 配置」新增一条"),
                        )
                    }),
            ))
            .child(field_column(
                "模型",
                palette,
                v_flex()
                    .gap(px(4.))
                    .child(
                        div()
                            .when(!app.ai.manual_model, |this| this.child(app.ai.model.clone()))
                            .when(app.ai.manual_model, |this| this.child(Input::new(&app.ai.model_input))),
                    )
                    .child(
                        Checkbox::new("ai-manual-model")
                            .checked(app.ai.manual_model)
                            .label("手动输入模型名称")
                            .on_click(cx.listener(|this, checked, window, cx| {
                        this.ai.manual_model = *checked;
                        this.config.ui.ai_manual_model = *checked;
                        if *checked {
                            let value = this
                                .ai
                                .model
                                .read(cx)
                                .selected_label()
                                .map(|label| label.to_string())
                                .unwrap_or_default();
                            this.ai
                                .model_input
                                .update(cx, |state, cx| state.set_value(value, window, cx));
                        }
                        this.save_config(cx);
                        cx.notify();
                    })),
                    ),
            ),
    ))
    .child(
        v_flex()
            .w_full()
            .gap(px(4.))
            .child(label("目标字词", palette))
            .child(Textarea::new(&app.ai.units).h(px(80.))),
    )
    .child(
        h_flex()
            .w_full()
            .items_center()
            .gap(px(12.))
            .child(
                Button::new("ai-tokenize")
                    .small()
                    .label("分词")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.tokenize_units(window, cx)
                    })),
            )
            .child(
                Checkbox::new("ai-keep-phrases")
                    .checked(app.ai.keep_phrases)
                    .label("保持整词")
                    .on_click(cx.listener(|this, checked, _, cx| {
                        this.ai.keep_phrases = *checked;
                        cx.notify();
                    })),
            ),
    )
    .child(
        h_flex()
            .w_full()
            .gap(px(16.))
            .child(field_column("覆盖要求", palette, app.ai.coverage.clone()))
            .child(field_column("思考强度", palette, app.ai.effort.clone())),
    )
    .child(
        v_flex()
            .w_full()
            .gap(px(4.))
            .child(label("主题", palette))
            .child(Input::new(&app.ai.topic)),
    )
    .child(
        v_flex()
            .w_full()
            .gap(px(4.))
            .child(label("提示词", palette))
            .child(Textarea::new(&app.ai.prompt).h(px(120.))),
    )
    .child(
        h_flex()
            .w_full()
            .items_center()
            .gap(px(12.))
            .child(app.generate_button.clone())
            .when(app.ai.generating, |this| {
                this.child(div().text_xs().text_color(palette.muted).child("正在生成…"))
            }),
    )
    .into_any_element()
}

// ---------------------------------------------------------------- 码表生成

fn dict_section(app: &AppView, palette: Palette, cx: &mut Context<AppView>) -> AnyElement {
    let buckets = app
        .dict
        .as_ref()
        .map(|dict| analysis::code_len_buckets(dict));
    let dict_name = app
        .dict
        .as_ref()
        .map(|dict| dict.stats().name)
        .unwrap_or_else(|| "未加载码表".into());
    let mut blocks = section(
        "码表生成",
        "把码表里的词条按码长机械拼成练习文章，生成后直接加入文章列表",
        palette,
    );
    blocks = blocks.child(
        v_flex()
            .w_full()
            .gap(px(6.))
            .child(label("码表情况", palette))
            .child(
                div()
                    .text_xs()
                    .text_color(palette.muted)
                    .child(format!("当前码表：{dict_name}")),
            )
            .when_some(buckets, |this, buckets| {
                let mut rows = Vec::new();
                for chunk in [0usize, 2, 4, 6, 8] {
                    let left = &buckets[chunk];
                    let right = &buckets[chunk + 1];
                    rows.push(
                        h_flex()
                            .w_full()
                            .gap(px(24.))
                            .child(bucket_row(
                                analysis::bucket_label(chunk),
                                *left,
                                palette,
                            ))
                            .child(bucket_row(
                                analysis::bucket_label(chunk + 1),
                                *right,
                                palette,
                            ))
                            .into_any_element(),
                    );
                }
                this.child(v_flex().w_full().gap(px(4.)).children(rows))
            }),
    );
    blocks = blocks.child(
        v_flex()
            .w_full()
            .gap(px(6.))
            .child(label("码长分析", palette))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(Input::new(&app.dict_panel.code_len).w(px(140.)))
                    .child(app.analyze_button.clone()),
            )
            .when_some(app.dict_panel.error.clone(), |this, error| {
                this.child(div().text_xs().text_color(palette.wrong).child(error))
            }),
    );
    if !app.dict_panel.rows.is_empty() {
        let code_len = app.dict_panel.analyser_len.unwrap_or_default();
        blocks = blocks
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text)
                    .child(format!("分析结果 ({} 码)", code_len)),
            )
            .child(analysis_table(app, palette, cx));
    }
    blocks.into_any_element()
}

fn bucket_row(label_text: &'static str, value: usize, palette: Palette) -> AnyElement {
    h_flex()
        .flex_1()
        .min_w(px(0.))
        .justify_between()
        .text_xs()
        .child(div().text_color(palette.muted).child(label_text))
        .child(
            div()
                .font_weight(FontWeight::BOLD)
                .text_color(palette.text)
                .child(format!("{value} 条")),
        )
        .into_any_element()
}

fn analysis_table(app: &AppView, palette: Palette, cx: &mut Context<AppView>) -> AnyElement {
    let mut table = v_flex()
        .w_full()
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
                .child(div().flex_1().min_w(px(0.)).child("词条字数类型"))
                .child(div().w(px(100.)).flex_shrink_0().text_right().child("字符数"))
                .child(div().w(px(120.)).flex_shrink_0().child("单篇拟定字符数"))
                .child(div().w(px(100.)).flex_shrink_0().child("拟定篇数"))
                .child(div().w(px(64.)).flex_shrink_0().text_center().child("操作")),
        );
    for (index, row) in app.dict_panel.rows.iter().enumerate() {
        let row_index = index;
        table = table.child(
            h_flex()
                .w_full()
                .h(px(42.))
                .px(px(12.))
                .gap(px(8.))
                .items_center()
                .border_b_1()
                .border_color(palette.border)
                .text_sm()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_color(palette.text)
                        .child(row.shape.label()),
                )
                .child(
                    div()
                        .w(px(100.))
                        .flex_shrink_0()
                        .text_right()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(format!("{}", row.chars)),
                )
                .child(
                    div()
                        .w(px(120.))
                        .flex_shrink_0()
                        .child(Input::new(&row.per_article).small()),
                )
                .child(
                    div()
                        .w(px(100.))
                        .flex_shrink_0()
                        .child(Input::new(&row.articles).small()),
                )
                .child(
                    div().w(px(64.)).flex_shrink_0().flex().justify_center().child(
                        Button::new(("dict-generate", row_index))
                            .small()
                            .label("生成")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.generate_dict_articles(row_index, cx);
                            })),
                    ),
                ),
        );
    }
    table.into_any_element()
}

// ---------------------------------------------------------------- 动作

/// 码长分析的一行结果。
pub struct AnalysisRow {
    pub shape: EntryShape,
    pub entries: Vec<String>,
    pub chars: usize,
    pub per_article: Entity<InputState>,
    pub articles: Entity<InputState>,
}

impl AppView {
    pub fn tokenize_units(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.ai.units.read(cx).value().to_string();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            self.set_status("目标字词为空，没有可分词的文字", cx);
            return;
        }
        let units = crate::cn_seg::segment(trimmed)
            .into_iter()
            .filter(|token| {
                !token.trim().is_empty()
                    && token.chars().any(|ch| {
                        crate::rime::analysis::is_han_kana_hangul(ch) || ch.is_alphanumeric()
                    })
            })
            .collect::<Vec<_>>()
            .join(" ");
        if units.is_empty() {
            self.set_status("没有切出可用的字词", cx);
            return;
        }
        let units = units.trim().to_string();
        self.ai
            .units
            .update(cx, |state, cx| state.set_value(units.clone(), window, cx));
        self.set_status("已按词典分词并替换目标字词", cx);
    }

    pub fn analyze_dict(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.dict_panel.code_len.read(cx).value().to_string();
        let Ok(code_len) = text.trim().parse::<usize>() else {
            self.dict_panel.error = Some("请填写一个正整数码长，例如 4".into());
            self.dict_panel.rows.clear();
            cx.notify();
            return;
        };
        if code_len == 0 {
            self.dict_panel.error = Some("码长要从 1 开始".into());
            self.dict_panel.rows.clear();
            cx.notify();
            return;
        }
        let Some(dict) = self.dict.clone() else {
            self.dict_panel.error = Some("还没有加载码表".into());
            self.dict_panel.rows.clear();
            cx.notify();
            return;
        };
        self.dict_panel.error = None;
        self.dict_panel.analyser_len = Some(code_len);
        let mut rows = Vec::new();
        for shape in EntryShape::ALL {
            let entries = analysis::entries_of(&dict, code_len, shape);
            if entries.is_empty() {
                continue;
            }
            let separator = analysis::entry_separator(shape);
            let chars: usize = analysis::pack_articles(&entries, 0, separator)
                .iter()
                .map(|article| article.chars().count())
                .sum();
            let default_per = 500usize;
            let default_count = chars.div_ceil(default_per).max(1).min(200);
            let per_article = cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(format!("{default_per}"), window, cx);
                state
            });
            let articles = cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(format!("{default_count}"), window, cx);
                state
            });
            rows.push(AnalysisRow {
                shape,
                entries,
                chars,
                per_article,
                articles,
            });
        }
        if rows.is_empty() {
            self.dict_panel.rows.clear();
            self.set_status(format!("{code_len} 码下没有任何词条"), cx);
        } else {
            self.dict_panel.rows = rows;
            self.set_status(format!("已分析 {code_len} 码的词条"), cx);
        }
        cx.notify();
    }

    pub fn generate_dict_articles(&mut self, row_index: usize, cx: &mut Context<Self>) {
        let Some(code_len) = self.dict_panel.analyser_len else {
            return;
        };
        let Some(row) = self.dict_panel.rows.get(row_index) else {
            return;
        };
        let per_text = row.per_article.read(cx).value().to_string();
        let count_text = row.articles.read(cx).value().to_string();
        let per = per_text.trim().parse::<usize>().unwrap_or(0);
        let wanted = count_text.trim().parse::<usize>().unwrap_or(0);
        if per == 0 && wanted == 0 {
            self.set_status("单篇拟定字符数与拟定篇数至少要填一个正整数", cx);
            return;
        }
        let (shape, entries) = (row.shape, row.entries.clone());
        let label = shape.label();
        let separator = analysis::entry_separator(shape);
        let mut packed = analysis::pack_articles(&entries, per, separator);
        if wanted > 0 && wanted < packed.len() {
            packed.truncate(wanted);
        }
        if packed.len() > 200 {
            packed.truncate(200);
        }
        if packed.is_empty() {
            self.set_status("没有可生成的词条", cx);
            return;
        }
        let total = packed.len();
        let mut saved = 0usize;
        let mut error: Option<String> = None;
        for (index, content) in packed.into_iter().enumerate() {
            let title = format!(
                "码表 {code_len} 码 {label} ({:02}/{total:02})",
                index + 1
            );
            if self.repo.save_by_title(&title, &content).is_err() {
                error = Some(format!("写入《{title}》失败"));
                break;
            }
            saved += 1;
        }
        match error {
            Some(message) => self.set_error(message, cx),
            None => self.set_status(
                format!("已生成 {saved} 篇 {code_len} 码「{label}」练习文章，可在文章列表里看到"),
                cx,
            ),
        }
        cx.notify();
    }

    pub fn generate_article(&mut self, cx: &mut Context<Self>) {
        if !self.editor.is_empty(cx) {
            self.set_status(
                "生成前请先清空「文章编辑」里的标题与内容，免得覆盖正在编辑的文章",
                cx,
            );
            return;
        }
        if self.ai.provider_names.is_empty() {
            self.set_error("还没有 AI 配置：先到「设置 → AI 配置」新增一条", cx);
            return;
        }
        let provider_name = self.ai.provider.read(cx).selected_label().map(|s| s.to_string());
        let Some(provider) = provider_name
            .as_deref()
            .and_then(|name| self.config.ai_provider(name))
            .cloned()
        else {
            self.set_error("选中的 AI 配置不存在，请重新选择", cx);
            return;
        };
        let model = if self.ai.manual_model {
            self.ai.model_input.read(cx).value().to_string()
        } else {
            self.ai
                .model
                .read(cx)
                .selected_label()
                .map(|s| s.to_string())
                .unwrap_or_default()
        };
        let units_text = self.ai.units.read(cx).value().to_string();
        let units = crate::ai::parse_units(&units_text, self.ai.keep_phrases);
        if units.is_empty() {
            self.set_error("目标字词不能为空", cx);
            return;
        }
        let coverage = self
            .ai
            .coverage
            .read(cx)
            .selected_label()
            .and_then(|label| crate::config::CoverageMode::from_label(&label))
            .unwrap_or_default();
        let effort = self
            .ai
            .effort
            .read(cx)
            .selected_label()
            .and_then(|label| crate::config::ReasoningEffort::from_label(&label))
            .unwrap_or_default();
        let topic = self.ai.topic.read(cx).value().to_string();
        let prompt = self.ai.prompt.read(cx).value().to_string();
        let prompt = if prompt.trim().is_empty() {
            DEFAULT_PROMPT.to_string()
        } else {
            prompt
        };
        self.ai.generating = true;
        self.set_status("正在请求 AI 生成文章…", cx);
        let request = crate::ai::Request {
            units,
            topic,
            coverage,
            effort,
            prompt,
        };
        self.run_background(
            cx,
            move || crate::ai::generate(&provider, &model, &request),
            move |this, result, window, cx| {
                this.ai.generating = false;
                match result {
                    Ok(generated) => {
                        this.editor
                            .title
                            .update(cx, |state, cx| {
                                state.set_value(generated.title.clone(), window, cx)
                            });
                        this.editor
                            .content
                            .update(cx, |state, cx| {
                                state.set_value(generated.content.clone(), window, cx)
                            });
                        this.editor.loaded_id = None;
                        this.article_sections.select(1, cx);
                        this.set_status("AI 已生成文章，正文已填入「文章编辑」", cx);
                    }
                    Err(error) => this.set_error(format!("生成失败：{error}"), cx),
                }
            },
        );
        cx.notify();
    }
}
