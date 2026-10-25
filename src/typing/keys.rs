//! 真实按键的分类：只服务「击键 / 码长 / 退格」这几项的统计。
//!
//! 程序**不拦按键**，只在界面层挂一只底层键盘钩子 ([`crate::platform::KeyListener`])，
//! 把每一下按键的虚拟键码交给这里的 [`classify`] 判归属。钩子拿到的是**物理按键**，
//! 输入法碰不到它 —— 于是**输入法在预编辑里吃掉的编码键照样算数** (五笔 / 拼音的每一个
//! 码键都在这儿被记下)。这一点是拿 GPUI 的键盘事件换来的：输入法预编辑期间窗口收到的是
//! `VK_PROCESSKEY`，GPUI 查 `MapVirtualKeyW` 得到 0，事件连应用层都到不了 (实测)。
//!
//! 不在这份账里的按键：空格、回车、Tab、Esc、方向键、功能键、编辑键 (退格单列)、
//! 修饰键本身，以及 Ctrl / Win / Alt 组合出来的快捷键。判定规则就在 [`classify`] 里：
//! 它只看这一段文字会不会真的落到屏幕上。

/// 一次按键在统计里的归属。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyKind {
    /// **实按键**：按下去会在屏幕上输入文字 (字母、数字、标点、Shift 组合的大写、
    /// 小键盘数字……)，不含空格与回车。
    Char,
    /// 退格键：单列一项，同时计进「总击键」。
    Backspace,
    /// 其余一律不计。
    Other,
}

// Windows 虚拟键码 (`winuser.h`)。只列这里用得上的几个。
const VK_BACK: u16 = 0x08;

/// 判一下这一下按键算哪一类。
///
/// `vk` 是 Windows 的虚拟键码，`shortcut` 是这一下按着 Ctrl / Win / Alt —— 快捷键
/// (Ctrl+C、Win+R、Alt+字母) 不往屏幕上输入文字，一律不计。判定按**物理键**走，不猜输入法
/// 当时拿它做什么 (所以候选翻页键 `-` / `=` / `,` / `.` 照记)。
pub fn classify(vk: u16, shortcut: bool) -> KeyKind {
    if vk == VK_BACK {
        return KeyKind::Backspace;
    }
    if shortcut {
        return KeyKind::Other;
    }
    if is_text_key(vk) {
        KeyKind::Char
    } else {
        KeyKind::Other
    }
}

/// 这个虚拟键码按下去会不会往屏幕上输入文字。
///
/// 一个白名单，不是黑名单：只有字母、数字 (主键盘与小键盘)、标点和符号算 —— 于是
/// 空格、回车、Tab、Esc、方向键、功能键、编辑键与修饰键天然落在外面。小键盘那一段
/// (`0x60..=0x6F`) 是 `0` – `9` 加上 `*` `+` `,` `-` `.` `/`，它们在录入框里都真的
/// 打出字符。
fn is_text_key(vk: u16) -> bool {
    matches!(
        vk,
        0x30..=0x39     // 0 – 9
        | 0x41..=0x5A   // A – Z
        | 0x60..=0x6F   // 小键盘 0 – 9 与 * + , - . /
        | 0xBA..=0xC0   // ; = , - . / ` (OEM 标点)
        | 0xDB..=0xDF   // [ \ ] ' 与 OEM_8
        | 0xE2 // OEM_102 (< > 键，非美式键盘上才有)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 会输入文字的键：字母、数字 (含小键盘)、标点、OEM 符号都算实按键。
    #[test]
    fn printable_keys_are_char_keys() {
        for vk in [
            0x41, // A
            0x5A, // Z
            0x30, // 0
            0x39, // 9
            0x60, // 小键盘 0
            0x69, // 小键盘 9
            0x6E, // 小键盘 .
            0xBA, // ;
            0xBC, // ,
            0xBE, // .
            0xBD, // -
            0xDB, // [
            0xDE, // '
            0xC0, // `
            0xE2, // OEM_102
        ] {
            assert_eq!(classify(vk, false), KeyKind::Char, "vk={vk:#x}");
        }
    }

    /// 空格与回车不算实按键 —— 它们是「上屏 / 换行」的功能键，不是输入的码。
    #[test]
    fn space_and_enter_are_not_char_keys() {
        assert_eq!(classify(0x20, false), KeyKind::Other, "空格");
        assert_eq!(classify(0x0D, false), KeyKind::Other, "回车");
        assert_eq!(
            classify(0x6C, false),
            KeyKind::Char,
            "小键盘分隔符仍会打出字符"
        );
    }

    /// 退格单独一类。
    #[test]
    fn backspace_is_its_own_kind() {
        assert_eq!(classify(VK_BACK, false), KeyKind::Backspace);
    }

    /// 不输入文字的键一律不计：控制键、方向键、功能键、编辑键、修饰键、IME 键。
    #[test]
    fn non_text_keys_are_ignored() {
        for vk in [
            0x09, // Tab
            0x1B, // Esc
            0x10, 0x11, 0x12, // Shift / Ctrl / Alt
            0x25, 0x26, 0x27, 0x28, // 方向键
            0x24, 0x23, 0x21, 0x22, // Home / End / PageUp / PageDown
            0x2D, 0x2E, // Insert / Delete
            0x70, 0x7B, // F1 / F12
            0x14, // CapsLock
            0x15, // 假名键 (IME)
            0xE5, // VK_PROCESSKEY：输入法吃掉按键时窗口收到的就是它
            0xE7, // VK_PACKET
        ] {
            assert_eq!(classify(vk, false), KeyKind::Other, "vk={vk:#x}");
        }
    }

    /// 按着 Ctrl / Win / Alt 的组合是快捷键 (Ctrl+C、Win+R、Alt+字母)，不是输入文字。
    #[test]
    fn shortcuts_are_ignored_even_on_letter_keys() {
        assert_eq!(classify(0x41, true), KeyKind::Other);
        assert_eq!(classify(VK_BACK, true), KeyKind::Backspace, "退格照旧单列");
    }
}
