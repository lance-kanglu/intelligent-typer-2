//! 计时活跃判定：跟打会话什么时候算「在打」。
//!
//! 活跃条件是「窗口在前台 && 在打字页 && 焦点在录入框」，任一不满足就暂停计时
//! ([`crate::typing::Session::set_paused`]，Paused 期间的用时不计)。界面只负责
//! 喂三个布尔条件，判定本身是纯逻辑：app.rs 引用了 gpui 不能放测试，
//! `on_focus` / `on_blur` / `observe_window_activation` / 切页这些都会改条件的
//! 事件全都汇到这一个判定上，它错了就「该暂停时还在跑表」或「回不来焦点」。

/// 一次判定给出的两个动作：`(要不要暂停计时, 要不要把焦点补回录入框)`。
///
/// 调用处用 `let (paused, refocus) = pause_and_refocus(..)` 接。
///
/// `keyboard_interaction` 是「上一次输入来自键盘」：鼠标点文章划选、点顶栏按钮
/// 也会让录入框失焦，那种情况把焦点抢回来会打断用户的操作。`panels_closed` 是
/// 打字页两侧面板都收起的兜底：只剩正文可点，失焦基本是误触，照旧补焦点。
pub fn pause_and_refocus(
    on_typing_page: bool,
    window_active: bool,
    capture_focused: bool,
    keyboard_interaction: bool,
    panels_closed: bool,
) -> (bool, bool) {
    let focused = on_typing_page && capture_focused;
    let paused = !(window_active && focused);
    // 补焦点只在前台、且只在打字页做：窗口退到后台时补了也挂不住 (切回来还会
    // 再判一次)；设置页里录入框根本没渲染，给焦点是给了个空的。
    let refocus = window_active
        && on_typing_page
        && !capture_focused
        && (keyboard_interaction || panels_closed);
    (paused, refocus)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_with_focus_neither_pauses_nor_refocuses() {
        // 正常打字：窗口在前台、在打字页、焦点在录入框。
        assert_eq!(
            pause_and_refocus(true, true, true, true, false),
            (false, false)
        );
    }

    #[test]
    fn losing_capture_focus_during_keyboard_input_refocuses() {
        // 键盘交互中焦点被 UI 拿走：暂停，并把焦点补回录入框。
        assert_eq!(
            pause_and_refocus(true, true, false, true, false),
            (true, true)
        );
    }

    #[test]
    fn mouse_interaction_does_not_steal_the_focus_back() {
        // 鼠标点文章划选或点顶栏按钮：暂停，但不要抢回焦点。
        assert_eq!(
            pause_and_refocus(true, true, false, false, false),
            (true, false)
        );
        // 两侧面板都收起时只剩正文可点，失焦基本是误触，照旧补焦点。
        assert_eq!(
            pause_and_refocus(true, true, false, false, true),
            (true, true)
        );
    }

    #[test]
    fn background_window_only_pauses() {
        // 窗口退到后台：暂停；补焦点没有意义，切回来时会再判一次。
        assert_eq!(
            pause_and_refocus(true, false, false, true, false),
            (true, false)
        );
        // 焦点句柄还挂着但窗口不在前台，同样只暂停。
        assert_eq!(
            pause_and_refocus(true, false, true, true, false),
            (true, false)
        );
    }

    #[test]
    fn settings_page_pauses_even_with_a_stale_focus_handle() {
        // 切到设置页时焦点句柄可能还挂在录入框上，但录入框根本没渲染 ——
        // 只看焦点会把这种状态当成在打字，所以「在打字页」必须参与判定。
        assert_eq!(
            pause_and_refocus(false, true, true, true, false),
            (true, false)
        );
        assert_eq!(
            pause_and_refocus(false, false, true, true, false),
            (true, false)
        );
        assert_eq!(
            pause_and_refocus(false, true, false, true, false),
            (true, false)
        );
    }
}
