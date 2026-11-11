//! 界面控件的统一入口：能用 gpui-kit-skeuomorph 的一律用它。
//!
//! 样式库覆盖了按钮 (渐变描边)、下拉菜单、分段控件、复选框与双层边框输入框；这里
//! 只把「输入状态 + 双层边框外壳」这一对打包起来，免得每个面板都各写一遍。

use gpui_kit::component::input::{Input, InputEvent, InputState, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, Size};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_kit_skeuomorph::{
    DoubleBorderInput, DoubleBorderSpec, FOCUS_HALO_INSET, FOCUS_HALO_WIDTH, RING_WIDTH,
    double_border_input_height,
};

/// 单行输入：背后的状态与包着它的双层边框组件。
#[derive(Clone)]
pub struct TextField {
    pub state: Entity<InputState>,
    pub field: Entity<DoubleBorderInput>,
}

impl TextField {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<crate::app::AppView>,
        value: impl Into<String>,
        placeholder: &'static str,
        masked: bool,
    ) -> Self {
        Self::new_sized(window, cx, value, placeholder, masked, false)
    }

    /// 表格单元格里的 sm 输入框。
    pub fn small(
        window: &mut Window,
        cx: &mut Context<crate::app::AppView>,
        value: impl Into<String>,
        placeholder: &'static str,
    ) -> Self {
        Self::new_sized(window, cx, value, placeholder, false, true)
    }

    fn new_sized(
        window: &mut Window,
        cx: &mut Context<crate::app::AppView>,
        value: impl Into<String>,
        placeholder: &'static str,
        masked: bool,
        small: bool,
    ) -> Self {
        let value = value.into();
        // 不默认「Esc 清空」：文章标题、接口地址、API Key 都从这里建，误按一下不该丢内容。
        // 以后真加搜索 / 筛选框时，只在那一处单独开 `clean_on_escape`。
        let state = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .masked(masked)
        });
        if !value.is_empty() {
            state.update(cx, |state, cx| state.set_value(value.clone(), window, cx));
        }
        let field = cx.new(|cx| {
            let input = DoubleBorderInput::new(state.clone(), window, cx);
            if small {
                input.with_size(gpui_kit::component::Size::Small)
            } else {
                input
            }
        });
        Self { state, field }
    }

    /// 只读的单行框 (码表路径那一行)。
    pub fn readonly(
        window: &mut Window,
        cx: &mut Context<crate::app::AppView>,
        value: impl Into<String>,
        placeholder: &'static str,
    ) -> Self {
        let value = value.into();
        let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        if !value.is_empty() {
            state.update(cx, |state, cx| state.set_value(value.clone(), window, cx));
        }
        let field = cx.new(|cx| {
            DoubleBorderInput::new(state.clone(), window, cx)
                .map_input(|input| input.readonly(true))
        });
        Self { state, field }
    }

    /// 禁用的单行框：整块压暗、不接鼠标与键盘 (配置文件与文章目录那两行)。
    pub fn disabled(
        window: &mut Window,
        cx: &mut Context<crate::app::AppView>,
        value: impl Into<String>,
        placeholder: &'static str,
    ) -> Self {
        let value = value.into();
        let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        if !value.is_empty() {
            state.update(cx, |state, cx| state.set_value(value.clone(), window, cx));
        }
        let field = cx.new(|cx| DoubleBorderInput::new(state.clone(), window, cx).disabled(true));
        Self { state, field }
    }

    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).value().to_string()
    }

    pub fn set(&self, value: impl Into<String>, window: &mut Window, cx: &mut App) {
        let value = value.into();
        self.state
            .update(cx, |state, cx| state.set_value(value, window, cx));
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.state.update(cx, |state, cx| state.focus(window, cx));
    }
}

// ------------------------------------------------------------ 表格单元格输入框

/// 表格单元格里的单行输入：外观照 [`TextField`] 的双层边框，但不带
/// [`DoubleBorderInput`] 自带的 GPUI 右键菜单。
///
/// 表格自己会先展开右键菜单并拿走焦点，内层菜单随后才建，按「当前聚焦的输入框」
/// 找不到目标，剪切 / 复制 / 粘贴 / 全选会全部失效。所以单元格只画输入元素本身，
/// 右键菜单由表格统一弹出 (见设置页 AI 配置的 `context_menu`)。
pub struct CellInput {
    state: Entity<InputState>,
    focused: bool,
    _subscription: Subscription,
}

impl CellInput {
    pub fn new(state: Entity<InputState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focused = state.read(cx).focus_handle(cx).is_focused(window);
        // 聚焦环跟着输入框自己的 Focus / Blur 重绘，宿主不必每帧再读一次焦点。
        let _subscription = cx.subscribe(&state, |this, _, event: &InputEvent, cx| {
            let focused = match event {
                InputEvent::Focus => true,
                InputEvent::Blur => false,
                _ => return,
            };
            if this.focused != focused {
                this.focused = focused;
                cx.notify();
            }
        });
        Self {
            state,
            focused,
            _subscription,
        }
    }
}

impl Render for CellInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let spec = DoubleBorderSpec::normal(cx.theme().mode.is_dark());
        let radius = cx.theme().radius;
        let focused = self.focused;
        let halo = cx.theme().ring.opacity(0.5);
        let input = Input::new(&self.state)
            .bordered(false)
            .with_size(Size::Small)
            .rounded(radius - px(RING_WIDTH * 2.))
            .bg(spec.fill)
            .px(px(8.))
            .py(px(0.))
            .border_b_1()
            .border_color(spec.inner_bottom)
            .text_color(spec.foreground);
        div()
            .relative()
            .w_full()
            .rounded(radius)
            .bg(spec.fill)
            .border_1()
            .border_color(spec.outer_for(focused))
            .when(focused, |this| {
                this.child(
                    div()
                        .absolute()
                        .top(-px(FOCUS_HALO_INSET))
                        .left(-px(FOCUS_HALO_INSET))
                        .right(-px(FOCUS_HALO_INSET))
                        .bottom(-px(FOCUS_HALO_INSET))
                        .rounded(radius + px(FOCUS_HALO_WIDTH))
                        .border(px(FOCUS_HALO_WIDTH))
                        .border_color(halo),
                )
            })
            .child(
                div()
                    .rounded(radius - px(RING_WIDTH))
                    .border_t_1()
                    .border_color(spec.inner)
                    .child(Styled::h(input, double_border_input_height(Size::Small))),
            )
    }
}

/// 表格单元格里的单行输入：状态与包着它的 [`CellInput`]。
#[derive(Clone)]
pub struct CellTextField {
    pub state: Entity<InputState>,
    pub cell: Entity<CellInput>,
}

impl CellTextField {
    /// sm 尺寸的单元格输入框。
    pub fn small(
        window: &mut Window,
        cx: &mut Context<crate::app::AppView>,
        value: impl Into<String>,
        placeholder: &'static str,
    ) -> Self {
        Self::new(window, cx, value, placeholder, false)
    }

    /// sm 尺寸的密钥输入框 (打码显示)。
    pub fn small_masked(
        window: &mut Window,
        cx: &mut Context<crate::app::AppView>,
        value: impl Into<String>,
        placeholder: &'static str,
    ) -> Self {
        Self::new(window, cx, value, placeholder, true)
    }

    fn new(
        window: &mut Window,
        cx: &mut Context<crate::app::AppView>,
        value: impl Into<String>,
        placeholder: &'static str,
        masked: bool,
    ) -> Self {
        let value = value.into();
        let state = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .masked(masked)
        });
        if !value.is_empty() {
            state.update(cx, |state, cx| state.set_value(value.clone(), window, cx));
        }
        let cell = cx.new(|cx| CellInput::new(state.clone(), window, cx));
        Self { state, cell }
    }

    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).value().to_string()
    }
}

/// 多行输入：按行数固定高度，避免每个调用处再套一层高度。
#[derive(Clone)]
pub struct AreaField {
    pub state: Entity<TextareaState>,
    pub field: Entity<DoubleBorderInput>,
}

impl AreaField {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<crate::app::AppView>,
        value: impl Into<String>,
        placeholder: &'static str,
        rows: usize,
    ) -> Self {
        Self::new_sized(window, cx, value, placeholder, rows, rows)
    }

    /// 高度跟着内容走的多行框：初始 `rows` 行，正文变多时一路长高、不再内部滚动。
    pub fn growing(
        window: &mut Window,
        cx: &mut Context<crate::app::AppView>,
        value: impl Into<String>,
        placeholder: &'static str,
        rows: usize,
    ) -> Self {
        Self::new_sized(window, cx, value, placeholder, rows, usize::MAX)
    }

    fn new_sized(
        window: &mut Window,
        cx: &mut Context<crate::app::AppView>,
        value: impl Into<String>,
        placeholder: &'static str,
        min_rows: usize,
        max_rows: usize,
    ) -> Self {
        let value = value.into();
        let state = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(placeholder)
                .auto_grow(min_rows, max_rows)
        });
        if !value.is_empty() {
            state.update(cx, |state, cx| state.set_value(value.clone(), window, cx));
        }
        let field = cx.new(|cx| DoubleBorderInput::new(state.clone(), window, cx));
        Self { state, field }
    }

    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).value().to_string()
    }

    pub fn set(&self, value: impl Into<String>, window: &mut Window, cx: &mut App) {
        let value = value.into();
        self.state
            .update(cx, |state, cx| state.set_value(value, window, cx));
    }
}
