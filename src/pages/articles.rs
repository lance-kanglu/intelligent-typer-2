//! 「文章」页：文章列表、文章编辑、AI 生成与码表生成。

use std::sync::atomic::Ordering;

use gpui_kit::component::input::InputEvent;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::table::{Column, ColumnSort, DataTable, TableDelegate, TableState};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_kit_skeuomorph::brightness;

use crate::app::AppView;
use crate::article::{Article, ArticleRepo};
use crate::pages::{
    BLOCK_GAP, BLOCK_GAP_FIRST, Nav, equal_column_width, field_column, page_body, page_nav,
    section, section_with_desc_color,
};
use crate::panels::DEFAULT_TOKENIZE_LIMIT;
use crate::rime::analysis::{self, EntryShape};
use crate::theme::Palette;
use crate::ui::layout;
use crate::ui::text_menu::{input_context_menu, menu_target};
use crate::ui::widgets::CellTextField;

const NAV: Nav = Nav::new(
    "articles-nav",
    "文章导航",
    &["文章列表", "文章编辑", "AI 生成", "码表生成"],
);

/// 文章列表最多铺到这么高；再多的行在表格内部滚动。
const ARTICLES_TABLE_MAX_HEIGHT: f32 = 320.;
/// 空列表留两行：空状态图标要放得下。
const ARTICLES_TABLE_EMPTY_ROWS: usize = 2;

/// 「码表生成」里「单篇拟定字符数」的默认值。
const DEFAULT_ARTICLES_PER: usize = 500;
/// 一次「码表生成」最多写多少篇，避免把几千条词条全塞进文章库。
const MAX_GENERATED_ARTICLES: usize = 200;

/// 文章列表的一行：只留展示与排序要用的字段，避免每帧重新统计字数。
#[derive(Clone)]
pub struct ArticleRow {
    id: String,
    title: String,
    modified: String,
    words: usize,
    best: String,
    best_cpm: Option<f32>,
    unfamiliar: bool,
}

impl ArticleRow {
    fn from_article(article: &Article) -> Self {
        Self {
            id: article.id.clone(),
            title: article.title.clone(),
            modified: article.modified_display(),
            words: article.word_count(),
            best: article.best_display(),
            best_cpm: article.best_cpm,
            unfamiliar: article.is_unfamiliar(),
        }
    }
}

/// 文章列表表格的委托：文章库版本一变就重建快照，排序状态留在本地。
pub struct ArticlesTable {
    rows: Vec<ArticleRow>,
    revision: u64,
    sort: Option<(usize, ColumnSort)>,
    view: WeakEntity<AppView>,
}

impl ArticlesTable {
    pub fn new(view: WeakEntity<AppView>) -> Self {
        Self {
            rows: Vec::new(),
            // 初值取不到的数，第一次渲染一定会同步一次。
            revision: u64::MAX,
            sort: None,
            view,
        }
    }

    /// 文章库版本变了就重建快照，返回是否重建。
    pub fn sync(&mut self, repo: &ArticleRepo) -> bool {
        if self.revision == repo.revision() {
            return false;
        }
        self.rows = repo.items().iter().map(ArticleRow::from_article).collect();
        self.revision = repo.revision();
        self.sort_rows();
        true
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 当前表格的显示顺序：按列排序之后就是排好的顺序，没排序时是文章库默认顺序。
    pub fn ordered_ids(&self) -> Vec<String> {
        self.rows.iter().map(|row| row.id.clone()).collect()
    }

    fn sort_rows(&mut self) {
        let Some((col_ix, sort)) = self.sort else {
            return;
        };
        match sort {
            ColumnSort::Ascending => self.rows.sort_by(|a, b| compare_rows(a, b, col_ix)),
            ColumnSort::Descending => self.rows.sort_by(|a, b| compare_rows(b, a, col_ix)),
            ColumnSort::Default => {}
        }
    }
}

/// 一列参与排序的比较口径。
fn compare_rows(a: &ArticleRow, b: &ArticleRow, col_ix: usize) -> std::cmp::Ordering {
    match col_ix {
        0 => a.title.cmp(&b.title),
        1 => a.modified.cmp(&b.modified),
        2 => a.words.cmp(&b.words),
        _ => a
            .best_cpm
            .unwrap_or(f32::MIN)
            .total_cmp(&b.best_cpm.unwrap_or(f32::MIN)),
    }
}

/// 最佳记录的显示档位：≥120 用 success 色、≥60 用 warning 色，其余与普通数字同色。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BestTone {
    Normal,
    Warning,
    Success,
}

fn best_tone(cpm: Option<f32>) -> BestTone {
    match cpm {
        Some(cpm) if cpm >= 120.0 => BestTone::Success,
        Some(cpm) if cpm >= 60.0 => BestTone::Warning,
        _ => BestTone::Normal,
    }
}

fn text_cell(text: String, color: Hsla) -> AnyElement {
    div()
        .w_full()
        .truncate()
        .text_color(color)
        .child(text)
        .into_any_element()
}

fn right_cell(text: String, color: Hsla) -> AnyElement {
    div()
        .w_full()
        .truncate()
        .text_right()
        .text_color(color)
        .child(text)
        .into_any_element()
}

/// 表格单元格里的输入框 / 按钮：整高居中，和转换页输入表格同一口径。
fn control_cell(control: impl IntoElement) -> AnyElement {
    div()
        .h_full()
        .w_full()
        .flex()
        .items_center()
        .child(control)
        .into_any_element()
}

impl TableDelegate for ArticlesTable {
    fn columns_count(&self, _: &App) -> usize {
        4
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let column = match col_ix {
            0 => Column::new("title", "文章名称").width(px(420.)),
            1 => Column::new("modified", "修改时间").width(px(160.)),
            2 => Column::new("words", "字词数").width(px(100.)),
            _ => Column::new("best", "最佳记录").width(px(140.)),
        };
        let column = column.resizable(true).movable(false).sortable();
        match self.sort {
            Some((active_col, sort)) if active_col == col_ix => column.sort(sort),
            _ => column,
        }
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.sort = match sort {
            ColumnSort::Default => None,
            _ => Some((col_ix, sort)),
        };
        // 回到默认顺序要重新按文章库的原始顺序铺一遍。
        if let Some(view) = self.view.upgrade() {
            let app = view.read(cx);
            self.rows = app
                .repo
                .items()
                .iter()
                .map(ArticleRow::from_article)
                .collect();
            self.revision = app.repo.revision();
        }
        self.sort_rows();
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let name = self.column(col_ix, cx).name.clone();
        div()
            .size_full()
            .flex()
            .items_center()
            .when(matches!(col_ix, 2 | 3), |this| this.justify_end())
            .child(name)
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(row) = self.rows.get(row_ix) else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        match col_ix {
            0 => div()
                .w_full()
                .truncate()
                .text_color(if row.unfamiliar {
                    brightness(theme.primary, 0.90)
                } else {
                    theme.foreground
                })
                .child(row.title.clone())
                .into_any_element(),
            1 => text_cell(row.modified.clone(), theme.muted_foreground),
            2 => right_cell(row.words.to_string(), theme.muted_foreground),
            _ => {
                let color = match best_tone(row.best_cpm) {
                    BestTone::Success => theme.success,
                    BestTone::Warning => theme.warning,
                    BestTone::Normal => theme.muted_foreground,
                };
                right_cell(row.best.clone(), color)
            }
        }
    }

    fn context_menu(
        &mut self,
        row_ix: usize,
        menu: PopupMenu,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let Some(row) = self.rows.get(row_ix) else {
            return menu;
        };
        let id = row.id.clone();
        let danger = cx.theme().danger;
        crate::app::row_menu(id, menu, self.view.clone(), danger)
    }

    fn render_empty(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        // 与「AI 配置」表格同一种空状态：只画占位图标，不写任何说明文字。
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .text_color(cx.theme().muted_foreground.opacity(0.6))
            .child(Icon::new(IconName::Inbox).size_12())
    }
}

pub fn articles_page(
    app: &mut AppView,
    window: &mut Window,
    cx: &mut Context<AppView>,
) -> AnyElement {
    sync_article_table(app, cx);
    sync_analysis_table(app, cx);
    let palette = app.palette;
    let show_nav = app.left_visible(window);
    // AI 生成里的四个控件各占一行的四分之一，宽度按右栏可用宽度算。
    let quarter = equal_column_width(window, show_nav, 4, 16.);
    for select in [
        &app.ai.provider,
        &app.ai.model,
        &app.ai.coverage,
        &app.ai.effort,
    ] {
        select.update(cx, |select, cx| select.set_width(quarter, cx));
    }
    // AI 配置没有选中具体条目时，配置与模型下拉、手动输入复选框都切到禁用态；
    // 模型名单要等接口返回，拿到之前下拉也先禁用。
    let has_provider = app.ai.provider.read(cx).selected_label().is_some();
    let has_models = !app.ai.model_options.is_empty();
    app.ai
        .provider
        .update(cx, |select, cx| select.set_disabled(!has_provider, cx));
    app.ai.model.update(cx, |select, cx| {
        select.set_disabled(!has_provider || !has_models, cx)
    });
    app.ai
        .model_input
        .field
        .update(cx, |field, cx| field.set_disabled(!has_provider, cx));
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
            article_editor_section(app, palette),
            ai_section(app, palette, quarter, has_provider),
            dict_section(app, palette, quarter, cx),
        ],
    ))
    .into_any_element()
}

// ---------------------------------------------------------------- 文章列表

fn article_list_section(app: &AppView, cx: &mut Context<AppView>) -> AnyElement {
    let palette = app.palette;
    // 行少时按行数定高，只有两行也不会铺满整屏空条纹；行多时到上限再内部滚动。
    let rows = app.article_table.read(cx).delegate().rows_count(cx);
    section(
        "文章列表",
        "支持拖入 .txt 或 .md 文件导入，右击执行更多操作",
        palette,
    )
    .child(
        div()
            .id("article-table-drop")
            .w_full()
            .h(px(layout::table_height(
                rows,
                ARTICLES_TABLE_EMPTY_ROWS,
                ARTICLES_TABLE_MAX_HEIGHT,
            )))
            .mt(px(BLOCK_GAP_FIRST))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.import_paths(paths.paths().to_vec(), window, cx);
            }))
            .child(
                DataTable::new(&app.article_table)
                    .stripe(true)
                    .bordered(true),
            ),
    )
    .child(
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .mt(px(BLOCK_GAP))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(app.import_button.clone())
                    .child(app.restore_button.clone()),
            )
            .child(if app.repo.can_undo() {
                app.undo_button.clone()
            } else {
                app.undo_button_disabled.clone()
            }),
    )
    .into_any_element()
}

/// 文章库版本变了就把表格快照换成新的；版本没变时什么都不做。
/// 码长分析结果的行数缓存：分析、清空或换码表后都要重新同步。
fn sync_analysis_table(app: &mut AppView, cx: &mut Context<AppView>) {
    let rows = app.dict_panel.rows.len();
    let table = app.analysis_table.clone();
    table.update(cx, |table, tcx| {
        if table.delegate().rows() != rows {
            table.delegate_mut().set_rows(rows);
            tcx.notify();
        }
    });
}

pub(crate) fn sync_article_table(app: &mut AppView, cx: &mut Context<AppView>) {
    let revision = app.repo.revision();
    if app.article_table.read(cx).delegate().revision() == revision {
        return;
    }
    let table = app.article_table.clone();
    table.update(cx, |table, tcx| {
        if table.delegate_mut().sync(&app.repo) {
            tcx.notify();
        }
    });
}

// ---------------------------------------------------------------- 文章编辑

fn article_editor_section(app: &AppView, palette: Palette) -> AnyElement {
    // 统计是编辑器在正文变化时算好的快照：这一节每帧只读。
    let stats = app.editor.stats();
    section(
        "文章编辑",
        "保存时会校验标题，若要另存为请修改标题",
        palette,
    )
    .child(
        v_flex()
            .w_full()
            .mt(px(BLOCK_GAP_FIRST))
            .gap(px(4.))
            .child(label("文章标题", palette))
            .child(app.editor.title.field.clone()),
    )
    .child(
        v_flex()
            .w_full()
            .mt(px(BLOCK_GAP))
            .gap(px(4.))
            .child(label("文章内容", palette))
            .child(app.editor.content.field.clone()),
    )
    .child(
        v_flex()
            .w_full()
            .mt(px(BLOCK_GAP))
            .gap(px(6.))
            .child(label("文章信息", palette))
            .child(
                v_flex()
                    .w_full()
                    .gap(px(4.))
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(24.))
                            .child(stat_row(
                                "字符数",
                                &stats.chars.to_string(),
                                palette.text,
                                palette,
                            ))
                            .child(stat_row(
                                "字词数",
                                &stats.words.to_string(),
                                palette.text,
                                palette,
                            ))
                            .child(stat_row(
                                "段数",
                                &stats.paragraphs.to_string(),
                                palette.text,
                                palette,
                            )),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(24.))
                            .child(stat_row(
                                "一级字表",
                                &format!("{:.1}%", stats.percentages.0),
                                palette.accent_bright,
                                palette,
                            ))
                            .child(stat_row(
                                "二级字表",
                                &format!("{:.1}%", stats.percentages.1),
                                palette.success,
                                palette,
                            ))
                            .child(stat_row(
                                "其他汉字",
                                &format!("{:.1}%", stats.percentages.2),
                                palette.warning,
                                palette,
                            )),
                    ),
            ),
    )
    .child(
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .mt(px(BLOCK_GAP))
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

fn stat_row(
    label_text: &'static str,
    value: &str,
    value_color: Hsla,
    palette: Palette,
) -> AnyElement {
    h_flex()
        .flex_1()
        .min_w(px(0.))
        .gap(px(10.))
        .text_xs()
        .child(div().text_color(palette.muted).child(label_text))
        .child(
            div()
                .font_weight(FontWeight::BOLD)
                .text_color(value_color)
                .child(value.to_string()),
        )
        .into_any_element()
}

fn label(text: &'static str, palette: Palette) -> AnyElement {
    div()
        .text_sm()
        .text_color(palette.text)
        .child(text)
        .into_any_element()
}

// ---------------------------------------------------------------- AI 生成

fn ai_section(app: &AppView, palette: Palette, quarter: Pixels, has_provider: bool) -> AnyElement {
    let no_provider = !has_provider;
    let desc = if no_provider {
        "还没有 AI 配置，先到「设置」→「AI 配置」里新增一条"
    } else {
        "使用「设置」→「AI 配置」里配好的接口生成练习文章，结果会填入上方的文章编辑处"
    };
    let desc_color = if no_provider {
        palette.warning
    } else {
        palette.muted
    };
    let model_control = div()
        .when(!app.ai.manual_model, |this| {
            this.child(app.ai.model.clone())
        })
        .when(app.ai.manual_model, |this| {
            this.child(app.ai.model_input.field.clone())
        });
    // 生成期间「生成」不可用，右侧的「中止」换成启用版；结束后两者都回默认。
    let generate = if has_provider && !app.ai.generating {
        app.generate_button.clone()
    } else {
        app.generate_button_disabled.clone()
    };
    let abort = if app.ai.generating {
        app.abort_button.clone()
    } else {
        app.abort_button_disabled.clone()
    };
    let manual_check = if has_provider {
        app.ai.manual_check.clone()
    } else {
        app.ai.manual_check_disabled.clone()
    };
    section_with_desc_color("AI 生成", desc, desc_color, palette)
        .child(
            h_flex()
                .w_full()
                .items_end()
                .gap(px(16.))
                .mt(px(BLOCK_GAP_FIRST))
                .child(div().w(quarter).child(field_column(
                    "AI 配置",
                    palette,
                    app.ai.provider.clone(),
                )))
                .child(
                    div()
                        .w(quarter)
                        .child(field_column("模型", palette, model_control)),
                )
                .child(
                    // 「获取」与「手动输入模型名称」并排放在剩下的区域里：
                    // 下拉自己独占四分之一，不必再为按钮让宽度。
                    h_flex()
                        .flex_1()
                        .min_w(px(0.))
                        .h(px(34.))
                        .items_center()
                        .gap(px(12.))
                        .when(has_provider && !app.ai.manual_model, |this| {
                            this.child(app.ai.refresh_button.clone())
                        })
                        .child(div().text_sm().child(manual_check)),
                )
                .child(div().w(quarter).child(field_column(
                    "分词上限",
                    palette,
                    app.ai.tokenize_limit.field.clone(),
                ))),
        )
        .child(
            v_flex()
                .w_full()
                .mt(px(BLOCK_GAP))
                .gap(px(4.))
                .child(label("目标字词", palette))
                .child(app.ai.units.field.clone()),
        )
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(12.))
                .mt(px(BLOCK_GAP))
                .child(app.ai.tokenize_button.clone())
                .child(div().text_sm().child(app.ai.keep_check.clone())),
        )
        .child(
            h_flex()
                .w_full()
                .items_end()
                .gap(px(16.))
                .mt(px(BLOCK_GAP))
                .child(div().w(quarter).child(field_column(
                    "覆盖要求",
                    palette,
                    app.ai.coverage.clone(),
                )))
                .child(div().w(quarter).child(field_column(
                    "思考强度",
                    palette,
                    app.ai.effort.clone(),
                ))),
        )
        .child(
            v_flex()
                .w_full()
                .mt(px(BLOCK_GAP))
                .gap(px(4.))
                .child(label("主题", palette))
                .child(app.ai.topic.field.clone()),
        )
        .child(
            v_flex()
                .w_full()
                .mt(px(BLOCK_GAP))
                .gap(px(4.))
                .child(label("提示词", palette))
                .child(app.ai.prompt.field.clone()),
        )
        .child(
            // 「生成」贴左缘、「中止」贴右缘，中间留白由 justify_between 撑开。
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .mt(px(BLOCK_GAP))
                .child(generate)
                .child(abort),
        )
        .into_any_element()
}

// ---------------------------------------------------------------- 码表生成

fn dict_section(
    app: &AppView,
    palette: Palette,
    quarter: Pixels,
    cx: &mut Context<AppView>,
) -> AnyElement {
    // 码长分布是加载码表时算好的缓存：这里每帧只读，8 万条的码表也不会卡输入。
    let buckets = app.dict_buckets;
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
            .mt(px(BLOCK_GAP_FIRST))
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
                            .gap(px(64.))
                            .child(bucket_row(analysis::bucket_label(chunk), *left, palette))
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
            .mt(px(BLOCK_GAP))
            .gap(px(6.))
            .child(label("码长分析", palette))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .w(quarter)
                            .child(app.dict_panel.code_len.field.clone()),
                    )
                    .child(app.analyze_button.clone()),
            )
            .when_some(app.dict_panel.error.clone(), |this, error| {
                this.child(div().text_xs().text_color(palette.danger).child(error))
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
                    .mt(px(BLOCK_GAP))
                    .child(format!("分析结果 ({} 码)", code_len)),
            )
            .child(analysis_table(app, cx));
    }
    blocks.into_any_element()
}

fn bucket_row(label_text: &'static str, value: usize, palette: Palette) -> AnyElement {
    h_flex()
        .flex_1()
        .min_w(px(0.))
        .gap(px(10.))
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

fn analysis_table(app: &AppView, cx: &mut Context<AppView>) -> AnyElement {
    // 表头与每条结果各占 DataTable 的行高，再加上下边框；结果最多 4 条，
    // 按内容定高，不像参考页那样固定 300px 留一片空斑马纹。
    let rows = app.analysis_table.read(cx).delegate().rows_count(cx);
    let height = layout::content_table_height(rows);
    div()
        .w_full()
        .h(px(height))
        .mt(px(BLOCK_GAP))
        .child(
            DataTable::new(&app.analysis_table)
                .stripe(true)
                .bordered(true),
        )
        .into_any_element()
}

// ---------------------------------------------------------------- 动作

/// 码长分析的一行结果。
pub struct AnalysisRow {
    pub shape: EntryShape,
    pub entries: Vec<String>,
    pub chars: usize,
    pub per_article: CellTextField,
    pub articles: CellTextField,
    pub generate: Entity<gpui_kit_skeuomorph::GradientButton>,
    /// 「单篇拟定字符数」联动与「拟定篇数」失焦校正的订阅。
    _subs: Vec<Subscription>,
}

/// 按每篇字符数算自动拟定篇数：向上取整，至少 1 篇，最多 [`MAX_GENERATED_ARTICLES`] 篇。
fn auto_article_count(chars: usize, per: usize) -> Option<usize> {
    (per > 0).then(|| chars.div_ceil(per).clamp(1, MAX_GENERATED_ARTICLES))
}

/// 用户填的拟定篇数：0、解析失败或超过自动篇数时都视同自动篇数。
fn resolve_article_count(chars: usize, per: usize, raw: usize) -> usize {
    match auto_article_count(chars, per) {
        Some(auto) if raw == 0 || raw > auto => auto,
        _ => raw,
    }
}

/// 码长分析结果表格的委托：行直接读分析结果。
pub struct AnalysisTable {
    view: WeakEntity<AppView>,
    /// 行数缓存：渲染期间从表格里问行数时不再读 AppView，避免重入 panic。
    rows: usize,
}

impl AnalysisTable {
    pub fn new(view: WeakEntity<AppView>) -> Self {
        Self { view, rows: 0 }
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn set_rows(&mut self, rows: usize) {
        self.rows = rows;
    }
}

impl TableDelegate for AnalysisTable {
    fn columns_count(&self, _: &App) -> usize {
        5
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let column = match col_ix {
            0 => Column::new("shape", "词条字数类型").width(px(380.)),
            1 => Column::new("chars", "字符数").width(px(110.)),
            2 => Column::new("per_article", "单篇拟定字符数").width(px(180.)),
            3 => Column::new("articles", "拟定篇数").width(px(140.)),
            _ => Column::new("actions", "操作").width(px(100.)),
        };
        column.resizable(true).movable(false)
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let name = self.column(col_ix, cx).name.clone();
        div()
            .size_full()
            .flex()
            .items_center()
            .when(col_ix == 1, |this| this.justify_end())
            .child(name)
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(view) = self.view.upgrade() else {
            return div().into_any_element();
        };
        let app = view.read(cx);
        let Some(row) = app.dict_panel.rows.get(row_ix) else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        match col_ix {
            0 => div()
                .w_full()
                .truncate()
                .text_color(theme.foreground)
                .child(row.shape.label())
                .into_any_element(),
            1 => right_cell(row.chars.to_string(), theme.muted_foreground),
            2 => control_cell(row.per_article.cell.clone()),
            3 => control_cell(row.articles.cell.clone()),
            _ => control_cell(row.generate.clone()),
        }
    }

    fn context_menu(
        &mut self,
        row_ix: usize,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let Some(view) = self.view.upgrade() else {
            return menu;
        };
        let states = view
            .read(cx)
            .dict_panel
            .rows
            .get(row_ix)
            .map(|row| [row.per_article.state.clone(), row.articles.state.clone()]);
        let position = window.mouse_position();
        match menu_target(states.into_iter().flatten(), position, cx) {
            Some(state) => input_context_menu(menu, &state, cx),
            None => menu,
        }
    }
}

impl AppView {
    pub fn tokenize_units(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.ai.units.text(cx);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            self.set_status("目标字词为空，没有可分词的文字", cx);
            return;
        }
        let limit = self
            .ai
            .tokenize_limit
            .text(cx)
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|limit| *limit > 0)
            .unwrap_or(DEFAULT_TOKENIZE_LIMIT);
        // 复用「分词乱序」的分组与切词口径，只是不打乱：最后去重并截到上限。
        let words = crate::article::scramble::unique_words(trimmed, limit);
        if words.is_empty() {
            self.set_status("没有切出可用的字词", cx);
            return;
        }
        let count = words.len();
        self.ai.units.set(words.join(" "), window, cx);
        self.set_status(format!("已按词典分词：{count} 个字词"), cx);
    }

    pub fn analyze_dict(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.dict_panel.code_len.text(cx);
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
            let default_per = DEFAULT_ARTICLES_PER;
            let default_count = auto_article_count(chars, default_per).unwrap_or(1);
            let per_article =
                CellTextField::small(window, cx, format!("{default_per}"), "每篇字符数");
            let articles = CellTextField::small(window, cx, format!("{default_count}"), "篇数");
            let row_index = rows.len();
            // 改「单篇拟定字符数」→ 重算并写回「拟定篇数」。
            let per_state = per_article.state.clone();
            let articles_field = articles.clone();
            let per_sub = cx.subscribe_in(
                &per_state,
                window,
                move |_this, state, event, window, cx| {
                    if !matches!(event, InputEvent::Change) {
                        return;
                    }
                    let text = state.read(cx).value().to_string();
                    let per = text.trim().parse::<usize>().unwrap_or(0);
                    if let Some(auto) = auto_article_count(chars, per) {
                        let auto_text = auto.to_string();
                        if articles_field.text(cx) != auto_text {
                            articles_field.set(auto_text, window, cx);
                        }
                    }
                },
            );
            // 「拟定篇数」失焦时，把越界值恢复成自动篇数；输入过程中不干预。
            let articles_state = articles.state.clone();
            let per_state_for_blur = per_article.state.clone();
            let articles_sub = cx.subscribe_in(
                &articles_state,
                window,
                move |_this, state, event, window, cx| {
                    if !matches!(event, InputEvent::Blur) {
                        return;
                    }
                    let per = per_state_for_blur
                        .read(cx)
                        .value()
                        .trim()
                        .parse::<usize>()
                        .unwrap_or(0);
                    let Some(auto) = auto_article_count(chars, per) else {
                        return;
                    };
                    let text = state.read(cx).value().to_string();
                    let valid = text
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .is_some_and(|wanted| wanted > 0 && wanted <= auto);
                    if !valid {
                        let auto_text = auto.to_string();
                        state.update(cx, |state, cx| state.set_value(auto_text, window, cx));
                    }
                },
            );
            let weak = cx.entity().downgrade();
            let generate = cx.new(|_| {
                use gpui_kit::component::Size;
                gpui_kit_skeuomorph::GradientButton::new()
                    .with_size(Size::Small)
                    .label("生成")
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |this, cx| this.generate_dict_articles(row_index, cx))
                            .ok();
                    })
            });
            rows.push(AnalysisRow {
                shape,
                entries,
                chars,
                per_article,
                articles,
                generate,
                _subs: vec![per_sub, articles_sub],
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
        let per_text = row.per_article.text(cx);
        let count_text = row.articles.text(cx);
        let per = per_text.trim().parse::<usize>().unwrap_or(0);
        let raw_wanted = count_text.trim().parse::<usize>().unwrap_or(0);
        // 越界 (0、负数解析失败、超过自动篇数) 一律按自动篇数处理。
        let wanted = resolve_article_count(row.chars, per, raw_wanted);
        if per == 0 && wanted == 0 {
            self.set_status("单篇拟定字符数与拟定篇数至少要填一个正整数", cx);
            return;
        }
        let (shape, entries) = (row.shape, row.entries.clone());
        let label = shape.label();
        let separator = analysis::entry_separator(shape);
        // 只填了「拟定篇数」时按篇数反推每篇字符数，免得几千条词条全塞进一篇。
        let per = if per == 0 {
            row.chars.div_ceil(wanted.max(1)).max(1)
        } else {
            per
        };
        let mut packed = analysis::pack_articles(&entries, per, separator);
        if wanted > 0 && wanted < packed.len() {
            packed.truncate(wanted);
        }
        if packed.len() > MAX_GENERATED_ARTICLES {
            packed.truncate(MAX_GENERATED_ARTICLES);
        }
        if packed.is_empty() {
            self.set_status("没有可生成的词条", cx);
            return;
        }
        let total = packed.len();
        let mut saved = 0usize;
        let mut error: Option<String> = None;
        for (index, content) in packed.into_iter().enumerate() {
            let title = format!("码表 {code_len} 码 {label} ({:02}/{total:02})", index + 1);
            if let Err(save_error) = self.repo.save_by_title(&title, &content) {
                error = Some(format!("写入《{title}》失败：{save_error}"));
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
        if self.ai.generating {
            return;
        }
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
        let provider_name = self
            .ai
            .provider
            .read(cx)
            .selected_label()
            .map(|s| s.to_string());
        let Some(provider) = provider_name
            .as_deref()
            .and_then(|name| self.config.ai_provider(name))
            .cloned()
        else {
            self.set_error("选中的 AI 配置不存在，请重新选择", cx);
            return;
        };
        // 启动不再自动拉模型：名单为空时先请用户刷新或改用手动输入，别拿空模型名去请求。
        if !self.ai.manual_model && self.ai.model_options.is_empty() {
            self.set_error(
                "还没有模型列表：点「获取」获取，或勾选「手动输入模型名称」",
                cx,
            );
            return;
        }
        let model = if self.ai.manual_model {
            self.ai.model_input.text(cx)
        } else {
            self.ai
                .model
                .read(cx)
                .selected_label()
                .map(|s| s.to_string())
                .unwrap_or_default()
        };
        let units_text = self.ai.units.text(cx);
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
            .and_then(|label| crate::config::CoverageMode::from_label(label))
            .unwrap_or_default();
        let effort = self
            .ai
            .effort
            .read(cx)
            .selected_label()
            .and_then(|label| crate::config::ReasoningEffort::from_label(label))
            .unwrap_or_default();
        let topic = self.ai.topic.text(cx);
        let prompt = self.ai.prompt.text(cx);
        let prompt = if prompt.trim().is_empty() {
            self.config.ui.default_prompt.clone()
        } else {
            prompt
        };
        self.ai.generating = true;
        self.ai.cancel_requested = false;
        self.ai_cancel.store(false, Ordering::Relaxed);
        self.set_status("正在请求 AI 生成文章…", cx);
        let request = crate::ai::Request {
            units,
            topic,
            coverage,
            effort,
            prompt,
        };
        let cancel = self.ai_cancel.clone();
        self.run_background(
            cx,
            move || crate::ai::generate_cancellable(provider, model, request, cancel),
            move |this, result, window, cx| {
                this.ai.generating = false;
                let cancelled = std::mem::take(&mut this.ai.cancel_requested);
                match result {
                    Ok(generated) if !cancelled => {
                        this.editor.title.set(generated.title.clone(), window, cx);
                        this.editor
                            .content
                            .set(generated.content.clone(), window, cx);
                        this.editor.loaded_id = None;
                        this.article_sections.select(1, cx);
                        this.set_status("AI 已生成文章，正文已填入「文章编辑」", cx);
                    }
                    Ok(_) => this.set_status("已取消 AI 生成", cx),
                    Err(error) if error.downcast_ref::<crate::ai::Cancelled>().is_some() => {
                        this.set_status("已取消 AI 生成", cx)
                    }
                    Err(error) => this.set_error(format!("生成失败：{error}"), cx),
                }
            },
        );
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ArticleRow, ArticlesTable, BestTone, auto_article_count, best_tone, compare_rows,
        resolve_article_count,
    };
    use gpui_kit::WeakEntity;

    fn row(title: &str, modified: &str, words: usize, best_cpm: Option<f32>) -> ArticleRow {
        ArticleRow {
            id: title.to_string(),
            title: title.to_string(),
            modified: modified.to_string(),
            words,
            best: best_cpm
                .map(|cpm| format!("{cpm:.1} 字/分"))
                .unwrap_or_default(),
            best_cpm,
            unfamiliar: false,
        }
    }

    #[test]
    fn auto_article_count_rounds_up_and_caps() {
        assert_eq!(auto_article_count(0, 500), Some(1));
        assert_eq!(auto_article_count(501, 500), Some(2));
        assert_eq!(auto_article_count(1000, 500), Some(2));
        assert_eq!(auto_article_count(1000, 0), None);
        assert_eq!(auto_article_count(1_000_000, 1), Some(200));
    }

    #[test]
    fn article_count_falls_back_to_auto_when_out_of_range() {
        assert_eq!(resolve_article_count(1000, 500, 0), 2);
        assert_eq!(resolve_article_count(1000, 500, 9), 2);
        assert_eq!(resolve_article_count(1000, 500, 1), 1);
        assert_eq!(resolve_article_count(1000, 0, 5), 5);
    }

    #[test]
    fn rows_sort_by_title_time_words_and_best_record() {
        let mut rows = [
            row("B", "2026-10-21 10:00", 20, None),
            row("A", "2026-10-22 09:00", 9, Some(88.0)),
        ];

        rows.sort_by(|a, b| compare_rows(a, b, 0));
        assert_eq!(rows[0].title, "A", "名称按字典序");

        rows.sort_by(|a, b| compare_rows(a, b, 1));
        assert_eq!(rows[0].title, "B", "修改时间按时间串比较");

        rows.sort_by(|a, b| compare_rows(a, b, 2));
        assert_eq!(rows[0].title, "A", "字词数按数字比较，不是按字符串");

        // 没有最佳记录的行排在最后，对应 `None` 取 `f32::MIN`。
        rows.sort_by(|a, b| compare_rows(a, b, 3));
        assert_eq!(rows[0].title, "B");
    }

    /// 表格的显示顺序就是 rows 的顺序：排过序之后按排好的来；没排序时 rows 本身
    /// 就是文章库默认顺序，所以 Tab 切换直接用这个结果即可。
    #[test]
    fn ordered_ids_follows_the_rows_order() {
        let mut table = ArticlesTable::new(WeakEntity::new_invalid());
        table.rows = vec![
            row("B", "2026-10-21 10:00", 20, None),
            row("A", "2026-10-22 09:00", 9, Some(88.0)),
        ];
        assert_eq!(table.ordered_ids(), ["B", "A"], "顺序就是 rows 的当前顺序");
    }

    /// 最佳记录的颜色档位：60 起 warning，120 起 success，没有记录时按普通色。
    #[test]
    fn best_record_colors_follow_the_thresholds() {
        assert_eq!(best_tone(None), BestTone::Normal);
        assert_eq!(best_tone(Some(0.0)), BestTone::Normal);
        assert_eq!(best_tone(Some(59.9)), BestTone::Normal);
        assert_eq!(best_tone(Some(60.0)), BestTone::Warning);
        assert_eq!(best_tone(Some(119.9)), BestTone::Warning);
        assert_eq!(best_tone(Some(120.0)), BestTone::Success);
        assert_eq!(best_tone(Some(300.0)), BestTone::Success);
    }
}
