//! 顶栏的双态渐变描边图标按钮：左栏与右栏的显示 / 隐藏都用它。
//!
//! 样式库的 `GradientButton` 只收组件默认图标集，且禁用态在构造时定死；这里照它的画法
//! 自己拼一枚同款中性按钮 (外层 1px 渐变描边 + 内层按钮压底色)，图标、提示语与禁用态
//! 都能随状态变。按下状态自己持有，指针掠过按钮只重绘这一枚，不带着整页一起重绘。

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{
    Button, ButtonCustomVariant, ButtonRounded, ButtonVariants as _,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_kit_skeuomorph::{GradientOutlineSpec, RING_WIDTH};
use std::rc::Rc;

/// 状态切换回调：参数是目标状态，返回系统是否照做 (`false` 时按钮保持原状)。
type OnToggle = Rc<dyn Fn(bool, &mut Window, &mut App) -> bool>;

/// 双态图标开关：`on` 决定挂哪一枚图标与提示语，按下后由回调决定是否切换。
pub struct IconToggle {
    on: bool,
    disabled: bool,
    icons: (IconName, IconName),
    tooltips: (&'static str, &'static str),
    on_toggle: OnToggle,
    pressed: bool,
}

impl IconToggle {
    /// 左侧栏折叠开关：图标 `panel-left-dashed` / `panel-left`。
    pub fn left(
        hidden: bool,
        on_toggle: impl Fn(bool, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        Self::new(
            hidden,
            (IconName::PanelLeftDashed, IconName::PanelLeft),
            ("隐藏左侧栏", "显示左侧栏"),
            on_toggle,
        )
    }

    /// 右侧栏折叠开关：图标 `panel-right-dashed` / `panel-right`。
    pub fn right(
        hidden: bool,
        on_toggle: impl Fn(bool, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        Self::new(
            hidden,
            (IconName::PanelRightDashed, IconName::PanelRight),
            ("隐藏右侧栏", "显示右侧栏"),
            on_toggle,
        )
    }

    /// 新建开关；`on` 是初始状态，`icons` 与 `tooltips` 都按「关、开」顺序给。
    fn new(
        on: bool,
        icons: (IconName, IconName),
        tooltips: (&'static str, &'static str),
        on_toggle: impl Fn(bool, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        Self {
            on,
            disabled: false,
            icons,
            tooltips,
            on_toggle: Rc::new(on_toggle),
            pressed: false,
        }
    }

    /// 由宿主同步禁用态 (例如右栏开关在非打字页不可用)；禁用时不接鼠标事件。
    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.disabled != disabled {
            self.disabled = disabled;
            self.pressed = false;
            cx.notify();
        }
    }

    /// 由宿主同步实际显隐：窄窗口自动收栏时图标与提示语也要跟着变。
    ///
    /// 内部 `on` 存的就是「隐藏」；只有最终状态变了才重绘。
    pub fn set_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        if self.on != hidden {
            self.on = hidden;
            cx.notify();
        }
    }
}

impl Render for IconToggle {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = cx.theme().mode.is_dark();
        let radius = cx.theme().radius;
        let pressed = self.pressed && !self.disabled;
        let spec = if self.disabled {
            GradientOutlineSpec::disabled(dark)
        } else {
            GradientOutlineSpec::normal(dark)
        };
        let ring = spec.ring_pair(pressed);
        let fill = spec.fill;
        let foreground = spec.foreground_for(pressed);
        let (icon, tooltip) = if self.on {
            (self.icons.1, self.tooltips.1)
        } else {
            (self.icons.0, self.tooltips.0)
        };

        let view_id = ElementId::View(cx.entity_id());
        let ring_id = ElementId::Name(format!("{view_id}-ring").into());
        let mut button = Button::new(view_id)
            .icon(Icon::new(icon))
            .rounded(ButtonRounded::Size(radius - px(RING_WIDTH)))
            .bg(fill)
            .text_color(foreground)
            .custom(
                ButtonCustomVariant::new(cx)
                    .color(fill)
                    .foreground(foreground)
                    .hover(spec.hover)
                    .active(spec.active),
            )
            .disabled(self.disabled)
            .on_click(cx.listener(|this, _, window, cx| {
                let target = !this.on;
                // 系统没照做就保持原状：按钮显示的状态必须与实际状态一致。
                if (this.on_toggle)(target, window, cx) {
                    this.on = target;
                    cx.notify();
                }
            }));
        // 禁用时不挂提示语：还能按的错觉不如干脆不提示。
        if !self.disabled {
            button = button.tooltip(tooltip);
        }

        div()
            .id(ring_id)
            .flex_shrink_0()
            .rounded(radius)
            .p(px(RING_WIDTH))
            .bg(linear_gradient(
                0.,
                linear_color_stop(ring.0, 0.),
                linear_color_stop(ring.1, 1.),
            ))
            .when(!self.disabled, |this| {
                this.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        if !this.pressed {
                            this.pressed = true;
                            cx.notify();
                        }
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        if this.pressed {
                            this.pressed = false;
                            cx.notify();
                        }
                    }),
                )
                // 在按钮外面松手时 on_mouse_up 收不到，用 on_mouse_up_out 兜住。
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        if this.pressed {
                            this.pressed = false;
                            cx.notify();
                        }
                    }),
                )
            })
            .child(button)
    }
}
