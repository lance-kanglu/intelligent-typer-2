//! 「设置」页：路径、打字与 AI 配置。

use std::path::PathBuf;

use gpui_kit::component::input::{Copy, Cut, InputState, Paste, SelectAll};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::{AppView, ConfirmAction};
use crate::article::OrderMode;
use crate::config::{AutoSpaceMode, CurrentWordStyle, FontTier, InputHeightMode, native_path};
use crate::pages::{
    BLOCK_GAP, BLOCK_GAP_FIRST, Nav, equal_column_width, field_column, page_body, page_nav, section,
};
use crate::theme::Palette;
use crate::typing::HintMode;
use crate::ui::layout;

const NAV: Nav = Nav::new(
    "settings-nav",
    "设置导航",
    &["路径", "打字", "AI 配置", "提示词"],
);

/// 「AI 配置」表格最多铺到这么高；配置多了在表格内部滚动。
const AI_TABLE_MAX_HEIGHT: f32 = 300.;
/// 没有配置时只留一行：不放占位图标，空表与只有一条配置时一样高。
const AI_TABLE_EMPTY_ROWS: usize = 1;

/// 「新增配置」正在填写的那一行。
pub struct PendingAi {
    /// 这一行的会话号：测试回调只认发起测试的那一行，期间取消或新开一行都会让它过期。
    pub session: u64,
    pub name: crate::ui::widgets::CellTextField,
    pub base_url: crate::ui::widgets::CellTextField,
    pub api_key: crate::ui::widgets::CellTextField,
    pub test_button: Entity<gpui_kit_skeuomorph::GradientButton>,
    /// 跳过 `/models` 测试，只校验三个字段后直接保存。
    pub save_button: Entity<gpui_kit_skeuomorph::GradientButton>,
    pub cancel_button: Entity<gpui_kit_skeuomorph::GradientButton>,
}

/// 「AI 配置」表格的委托：行直接读配置与正在填写的新增行。
pub struct AiConfigTable {
    view: WeakEntity<AppView>,
    /// 行数缓存：渲染期间从表格里问行数时不再读 AppView，避免重入 panic。
    rows: usize,
}

impl AiConfigTable {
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

impl TableDelegate for AiConfigTable {
    fn columns_count(&self, _: &App) -> usize {
        4
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let column = match col_ix {
            0 => Column::new("name", "配置名称").width(px(160.)),
            1 => Column::new("base_url", "接口地址").width(px(320.)),
            2 => Column::new("api_key", "API Key").width(px(290.)),
            _ => Column::new("actions", "操作").width(px(210.)),
        };
        column.resizable(true).movable(false)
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
        let theme = cx.theme();
        if let Some(provider) = app.config.ai.get(row_ix) {
            return match col_ix {
                0 => div()
                    .w_full()
                    .truncate()
                    .text_color(theme.foreground)
                    .child(provider.name.clone())
                    .into_any_element(),
                1 => div()
                    .w_full()
                    .truncate()
                    .text_color(theme.muted_foreground)
                    .child(provider.base_url.clone())
                    .into_any_element(),
                2 => div()
                    .w_full()
                    .truncate()
                    .text_color(theme.muted_foreground)
                    .child(mask_key(&provider.api_key))
                    .into_any_element(),
                _ => div()
                    .w_full()
                    .truncate()
                    .text_color(theme.muted_foreground)
                    .child("右击查看")
                    .into_any_element(),
            };
        }
        let Some(pending) = app.settings.pending_ai.as_ref() else {
            return div().into_any_element();
        };
        // 新增行不用 `DoubleBorderInput`：它自带一层 GPUI 右键菜单，而表格自己的
        // 右键菜单先展开并拿走焦点，那层菜单随后才建，解析不到目标输入框，剪切 /
        // 复制 / 粘贴 / 全选就全部失效。这里只画同一套双层边框、用裸 `Input`，
        // 右键菜单交给表格这一层统一弹出 (见 `context_menu`)。
        let field_cell = |field: &crate::ui::widgets::CellTextField| {
            div()
                .h_full()
                .w_full()
                .flex()
                .items_center()
                .child(field.cell.clone())
                .into_any_element()
        };
        match col_ix {
            0 => field_cell(&pending.name),
            1 => field_cell(&pending.base_url),
            2 => field_cell(&pending.api_key),
            _ => div()
                .h_full()
                .w_full()
                .flex()
                .items_center()
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.))
                        .child(pending.test_button.clone())
                        .child(pending.save_button.clone())
                        .child(pending.cancel_button.clone()),
                )
                .into_any_element(),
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
        let (provider, pending_states) = {
            let app = view.read(cx);
            let pending_states = app.settings.pending_ai.as_ref().map(|pending| {
                [
                    pending.name.state.clone(),
                    pending.base_url.state.clone(),
                    pending.api_key.state.clone(),
                ]
            });
            (app.config.ai.get(row_ix).cloned(), pending_states)
        };
        let Some(provider) = provider else {
            // 正在填写的新增行：输入框的右键菜单由表格菜单代劳。
            let position = window.mouse_position();
            let Some(target) = pending_states
                .into_iter()
                .flatten()
                .find(|state| state.read(cx).input_bounds().contains(&position))
            else {
                return menu;
            };
            return pending_input_menu(menu, &target, cx);
        };
        let danger = cx.theme().danger;
        let name_copy = provider.name.clone();
        let name_rename = provider.name.clone();
        let name_delete = provider.name;
        let weak_copy = self.view.clone();
        let weak_rename = self.view.clone();
        let weak_delete = self.view.clone();
        menu.item(PopupMenuItem::new("复制").on_click(move |_, window, cx| {
            weak_copy
                .update(cx, |this, cx| this.duplicate_ai(&name_copy, window, cx))
                .ok();
        }))
        .item(PopupMenuItem::new("重命名").on_click(move |_, window, cx| {
            weak_rename
                .update(cx, |this, cx| this.rename_ai(&name_rename, window, cx))
                .ok();
        }))
        .separator()
        .item(
            PopupMenuItem::element(move |_, _| div().text_color(danger).child("删除配置"))
                .on_click(move |_, _, cx| {
                    weak_delete
                        .update(cx, |this, cx| this.remove_ai(&name_delete, cx))
                        .ok();
                }),
        )
    }

    fn render_empty(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        // 空表只留一行高、不放占位图标：表格上方已有「新增配置」入口。
        div()
    }
}

/// 「新增配置」输入框的右键菜单：剪切 / 复制 / 粘贴 / 全选。
///
/// 新增行的输入框只画裸 `Input` (见 `render_td`)，表格自己的右键菜单是这一行
/// 唯一的菜单。菜单项不靠焦点派发动作，而是直接读写被右击的输入框实体；
/// `.action(...)` 只用来显示快捷键提示。
fn pending_input_menu(
    menu: PopupMenu,
    state: &Entity<InputState>,
    cx: &mut Context<TableState<AiConfigTable>>,
) -> PopupMenu {
    let copyable = state.read(cx).context_menu_capabilities().is_copyable();
    let focus = state.read(cx).focus_handle(cx);
    // 菜单项直接改目标输入框：表格的右键菜单先于输入框展开，走动作派发时
    // 焦点已经不在输入框上，动作找不到落点；这里绕开焦点，按实体直接操作。
    let copy = {
        let state = state.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            let text = state.read(cx).selected_text().to_string();
            if !text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                state.update(cx, |state, cx| state.focus(window, cx));
            }
        }
    };
    let cut = {
        let state = state.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            let text = state.read(cx).selected_text().to_string();
            if text.is_empty() {
                return;
            }
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            state.update(cx, |state, cx| {
                state.replace("", window, cx);
                state.focus(window, cx);
            });
        }
    };
    let paste = {
        let state = state.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
                return;
            };
            state.update(cx, |state, cx| {
                state.replace(text, window, cx);
                state.focus(window, cx);
            });
        }
    };
    let select_all = {
        let state = state.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            state.update(cx, |state, cx| {
                state.select_all(window, cx);
                state.focus(window, cx);
            });
        }
    };
    menu.action_context(focus)
        .item(
            PopupMenuItem::new("剪切")
                .disabled(!copyable)
                .action(Box::new(Cut))
                .on_click(cut),
        )
        .item(
            PopupMenuItem::new("复制")
                .disabled(!copyable)
                .action(Box::new(Copy))
                .on_click(copy),
        )
        .item(
            PopupMenuItem::new("粘贴")
                .action(Box::new(Paste))
                .on_click(paste),
        )
        .separator()
        .item(
            PopupMenuItem::new("全选")
                .action(Box::new(SelectAll))
                .on_click(select_all),
        )
}

pub fn settings_page(
    app: &mut AppView,
    window: &mut Window,
    cx: &mut Context<AppView>,
) -> AnyElement {
    sync_ai_table(app, cx);
    let palette = app.palette;
    let show_nav = app.left_visible(window);
    // 打字那几个下拉与 AI 生成页的四等分控件同宽：占一行可用宽度的四分之一。
    let quarter = equal_column_width(window, show_nav, 4, 16.);
    // 选中项每帧从配置同步一次：打字页的「快捷设置」也能改这几个值，两处不能各存一份。
    let ui = &app.config.ui;
    let selections = [
        (
            FontTier::all()
                .iter()
                .position(|tier| *tier == ui.font_tier)
                .unwrap_or(1),
            &app.settings.font_select,
        ),
        (
            OrderMode::all()
                .iter()
                .position(|mode| *mode == ui.order_mode)
                .unwrap_or(0),
            &app.settings.order_select,
        ),
        (
            HintMode::all()
                .iter()
                .position(|mode| *mode == ui.hint_mode)
                .unwrap_or(0),
            &app.settings.hint_select,
        ),
        (
            CurrentWordStyle::all()
                .iter()
                .position(|style| *style == ui.current_word)
                .unwrap_or(0),
            &app.settings.current_word_select,
        ),
        (
            AutoSpaceMode::all()
                .iter()
                .position(|mode| *mode == ui.auto_space)
                .unwrap_or(0),
            &app.settings.auto_space_select,
        ),
        (
            InputHeightMode::all()
                .iter()
                .position(|mode| *mode == ui.input_height_mode)
                .unwrap_or(0),
            &app.settings.input_height_select,
        ),
    ];
    for (index, select) in selections {
        select.update(cx, |select, cx| {
            select.set_selected(index, cx);
            select.set_width(quarter, cx);
        });
    }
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
            typing_section(app, palette, quarter),
            ai_config_section(app, palette, cx),
            prompt_section(app, palette),
        ],
    ))
    .into_any_element()
}

fn path_section(app: &AppView, palette: Palette, _cx: &mut Context<AppView>) -> AnyElement {
    section(
        "路径",
        "配置文件、文章目录与释义缓存由程序维护，码表支持 Rime 的 .yaml 词典或 .zip 方案",
        palette,
    )
    .child(div().mt(px(BLOCK_GAP_FIRST)).child(path_row(
        "配置文件",
        &app.settings.config_field,
        palette,
        vec![
            app.settings.open_config.clone().into_any_element(),
            app.settings.copy_config.clone().into_any_element(),
        ],
    )))
    .child(div().mt(px(BLOCK_GAP)).child(path_row(
        "文章目录",
        &app.settings.articles_field,
        palette,
        vec![
            app.settings.open_articles.clone().into_any_element(),
            app.settings.copy_articles.clone().into_any_element(),
        ],
    )))
    .child(div().mt(px(BLOCK_GAP)).child(path_row(
        "释义缓存",
        &app.settings.explain_cache_field,
        palette,
        vec![
            app.settings.open_explain_cache.clone().into_any_element(),
            app.settings.clear_explain_cache.clone().into_any_element(),
        ],
    )))
    .child(div().mt(px(BLOCK_GAP)).child(path_row(
        "码表文件",
        &app.settings.dict_field,
        palette,
        vec![
            app.settings.browse_dict.clone().into_any_element(),
            app.settings.auto_dict.clone().into_any_element(),
            app.settings.reload_dict.clone().into_any_element(),
        ],
    )))
    .into_any_element()
}

fn path_row(
    label: &'static str,
    field: &crate::ui::widgets::TextField,
    palette: Palette,
    buttons: Vec<AnyElement>,
) -> AnyElement {
    v_flex()
        .w_full()
        .gap(px(4.))
        .child(div().text_sm().text_color(palette.text).child(label))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().min_w(px(0.)).child(field.field.clone()))
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(8.))
                        .children(buttons),
                ),
        )
        .into_any_element()
}

fn typing_section(app: &AppView, palette: Palette, quarter: Pixels) -> AnyElement {
    section(
        "打字",
        "字号是文章区与录入区共用的，文章字词决定练习文本的顺序，高亮字词决定提示按单字还是按词，当前字词显示决定它用反色底还是下划线，自动空格决定目标里的空白要不要自己打，录入区高度决定分隔条能不能拖动",
        palette,
    )
    .child(
        h_flex()
            .w_full()
            .items_start()
            .gap(px(16.))
            .mt(px(BLOCK_GAP_FIRST))
            .child(div().w(quarter).child(field_column(
                "字号",
                palette,
                app.settings.font_select.clone(),
            )))
            .child(div().w(quarter).child(field_column(
                "文章字词",
                palette,
                app.settings.order_select.clone(),
            )))
            .child(div().w(quarter).child(field_column(
                "高亮字词",
                palette,
                app.settings.hint_select.clone(),
            )))
            .child(div().w(quarter).child(field_column(
                "当前字词显示",
                palette,
                app.settings.current_word_select.clone(),
            ))),
    )
    .child(
        h_flex()
            .w_full()
            .items_start()
            .gap(px(16.))
            .mt(px(BLOCK_GAP))
            .child(div().w(quarter).child(field_column(
                "自动空格",
                palette,
                app.settings.auto_space_select.clone(),
            )))
            .child(div().w(quarter).child(field_column(
                "录入区高度",
                palette,
                app.settings.input_height_select.clone(),
            ))),
    )
    .into_any_element()
}

// ---------------------------------------------------------------- AI 配置

fn ai_config_section(app: &AppView, palette: Palette, cx: &mut Context<AppView>) -> AnyElement {
    // 与文章列表同一套自适应：两条配置也给一个紧凑的表格，不铺满空斑马纹。
    // 行数取自表格委托的缓存，渲染中不必再读 AppView。
    let rows = app.ai_table.read(cx).delegate().rows_count(cx);
    section(
        "AI 配置",
        "一份配置对应一个接口地址与 API Key，「测试」会先请求 /models 验证地址与密钥，「保存」只校验三个字段、跳过测试，右击执行更多操作",
        palette,
    )
    .child(
        h_flex()
            .w_full()
            .items_center()
            .mt(px(BLOCK_GAP_FIRST))
            .child(app.add_ai_button.clone()),
    )
    .when_some(app.settings.pending_ai_error.clone(), |this, error| {
        this.child(
            div()
                .w_full()
                .mt(px(BLOCK_GAP))
                .text_xs()
                .text_color(palette.danger)
                .child(error),
        )
    })
    .child(
        div()
            .w_full()
            .h(px(layout::table_height(
                rows,
                AI_TABLE_EMPTY_ROWS,
                AI_TABLE_MAX_HEIGHT,
            )))
            .mt(px(BLOCK_GAP))
            .child(DataTable::new(&app.ai_table).stripe(true).bordered(true)),
    )
    .into_any_element()
}

/// 「AI 配置」表格的行数缓存：配置增删、开始或取消新增时都要重新同步。
fn sync_ai_table(app: &mut AppView, cx: &mut Context<AppView>) {
    let rows = app.config.ai.len() + usize::from(app.settings.pending_ai.is_some());
    let table = app.ai_table.clone();
    table.update(cx, |table, tcx| {
        if table.delegate().rows() != rows {
            table.delegate_mut().set_rows(rows);
            tcx.notify();
        }
    });
}

fn prompt_section(app: &AppView, palette: Palette) -> AnyElement {
    section("提示词", "设置 AI 生成所需的提示词", palette)
        .child(
            v_flex()
                .w_full()
                .mt(px(BLOCK_GAP_FIRST))
                .gap(px(4.))
                .child(div().text_sm().text_color(palette.text).child("默认提示词"))
                .child(app.settings.prompt.field.clone()),
        )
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

    /// 设置页「释义缓存」的「清空」：先弹确认框，确认后由
    /// [`ConfirmAction::ClearExplainCache`] 真正删除。
    pub fn confirm_clear_explain_cache(&mut self, cx: &mut Context<Self>) {
        self.open_confirm(
            "清空释义缓存",
            format!(
                "将删除 {} 里的全部释义缓存文件，下次查词会重新联网。这个操作不能撤销，确定清空吗？",
                self.paths.explain_cache.display()
            ),
            ConfirmAction::ClearExplainCache,
            cx,
        );
    }

    pub fn browse_dict(&mut self, window: &Window, cx: &mut Context<Self>) {
        // 文件对话框会跑自己的模态消息循环，必须在专用线程上弹；owner 只传 HWND 数值。
        let owner = crate::platform::window_handle_id(window);
        self.run_background(
            cx,
            move || crate::platform::open_dict_dialog(owner),
            |this, path, window, cx| {
                if let Some(path) = path {
                    this.config.dict_path = native_path(&path);
                    this.load_dict(window, cx);
                }
            },
        );
    }
}
