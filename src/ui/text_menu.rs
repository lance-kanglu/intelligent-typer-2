//! 表格单元格输入框的右键菜单。
//!
//! `DataTable` 会给整张表挂一层右键菜单，并且它先于单元格里的输入框展开、
//! 顺手拿走焦点；`DoubleBorderInput` 自带的 GPUI 菜单随后才建，按「当前聚焦
//! 的输入框」找目标就找不到了，剪切 / 复制 / 粘贴 / 全选会全部失效。
//!
//! 所以表格里的单元格改用 [`crate::ui::widgets::CellTextField`] (不带内层菜单)，
//! 右键菜单由表格委托统一用 [`input_context_menu`] 生成。菜单项直接读写目标
//! 输入框实体，不依赖焦点派发；`.action(...)` 只用来显示快捷键提示。

use gpui_kit::component::input::{Copy, Cut, InputState, Paste, SelectAll};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;

/// 找出右键位置落在哪个单元格输入框上。
///
/// 表格委托只知道行号，不知道列；用输入框自己的 `input_bounds` 反查，
/// 点在按钮或空白处时返回 `None`，右键菜单保持为空。
pub fn menu_target(
    states: impl IntoIterator<Item = Entity<InputState>>,
    position: Point<Pixels>,
    cx: &App,
) -> Option<Entity<InputState>> {
    states
        .into_iter()
        .find(|state| state.read(cx).input_bounds().contains(&position))
}

/// 单元格输入框的右键菜单：剪切 / 复制 / 粘贴 / 全选。
///
/// 动作目标钉到 `state` 上，菜单开合期间的焦点变化不影响操作；菜单项自带的
/// `action` 只用于渲染 `Ctrl+X` 这类快捷键提示。
pub fn input_context_menu(menu: PopupMenu, state: &Entity<InputState>, cx: &App) -> PopupMenu {
    let copyable = state.read(cx).context_menu_capabilities().is_copyable();
    let focus = state.read(cx).focus_handle(cx);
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
