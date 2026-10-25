//! Windows 平台层面的窗口外观与输入。
//!
//! - 标题栏 (DWM 非客户区) 的深色 / 浅色：GPUI 只在创建窗口与系统主题变化时通知
//!   DWM (`configure_dwm_dark_mode`)，所以系统是浅色而应用被设成深色时，窗口边框
//!   仍是浅色的。这里自己调一次 `DwmSetWindowAttribute`，让非客户区跟着应用主题走。
//! - 系统主题色 ([`system_accent`])：从注册表读 Windows 的强调色，启动时作为应用的
//!   primary。深浅色由 GPUI 的 `window_appearance` 给出，不经过这里。
//! - 输入法是不是正在「预编辑」([`ime_composing`])：这一条 GPUI 没有暴露给应用层，
//!   只能自己问一次输入法 (见该函数的说明)。
//! - **真实按键** ([`KeyListener`])：底层键盘钩子 (`WH_KEYBOARD_LL`) 拿到的物理按键，
//!   与输入法无关 —— 输入法在预编辑里吃掉的编码键 (五笔 / 拼音的码键) 只能从这里拿到
//!   (见该类型的说明)。

use std::collections::VecDeque;
use std::mem::size_of;
use std::path::PathBuf;
use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::{Window, WindowAppearance, WindowBackgroundAppearance};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// `DWMWA_USE_IMMERSIVE_DARK_MODE` 在 Windows 10 2004 (build 19041) 起是 20，
/// 更老的 build 用 19。
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_USE_IMMERSIVE_DARK_MODE_OLD: u32 = 19;

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(
        hwnd: *mut core::ffi::c_void,
        attribute: u32,
        value: *const core::ffi::c_void,
        size: u32,
    ) -> i32;
}

#[link(name = "ntdll")]
unsafe extern "system" {
    /// 拿真实的系统 build 号 (`GetVersionExW` 在没写 manifest 时会撒谎)。
    fn RtlGetVersion(info: *mut OsVersionInfoW) -> i32;
}

/// 窗口的 HWND。
///
/// `Window` 自己也有个同名的 `window_handle` (返回 gpui 的 `AnyWindowHandle`)，
/// 所以要显式走 `HasWindowHandle` 这个 trait。
/// 主窗口的 HWND 数值：跨线程传给 [`open_dict_dialog`] 当 owner。
///
/// 传 0 虽然也能弹出对话框，但它不属于主窗口：可能被主窗口挡住，也不会居中。
pub fn window_handle_id(window: &Window) -> isize {
    hwnd_of(window).map_or(0, |hwnd| hwnd as isize)
}

fn hwnd_of(window: &Window) -> Option<*mut core::ffi::c_void> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return None;
    };
    Some(win32.hwnd.get() as *mut core::ffi::c_void)
}

// -------------------------------------------------------------- 真实按键

/// 一次真实按键：虚拟键码 + 事件当时是不是按着 Ctrl / Win。
///
/// **为什么不用 GPUI 的键盘事件**：输入法在预编辑期间会把按键吃掉，那时窗口收到的是
/// `WM_KEYDOWN` + `VK_PROCESSKEY` (0xE5)，GPUI 用它去查 `MapVirtualKeyW` 得到 0，
/// 于是这个事件连应用层的 `observe_keystrokes` 都到不了 —— 中文输入法下打字、击键数
/// 一个都不动就是这个原因 (用户实测)。这里改用**底层键盘钩子**
/// (`WH_KEYBOARD_LL`)：内核把每一下物理按键都送过来，输入法碰不到，五笔 / 拼音的
/// 每一个码键都在。钩子**只监听、不拦截** —— 每次都原样交给 `CallNextHookEx`。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RawKey {
    /// Windows 虚拟键码 (`VK_*`)。
    pub vk: u16,
    /// 这一下按着 Ctrl / Win / Alt —— 那是快捷键，不输入文字。
    pub shortcut: bool,
}

/// `WH_KEYBOARD_LL`：底层键盘钩子。
const WH_KEYBOARD_LL: i32 = 13;
const WM_KEYDOWN: u32 = 0x0100;
const WM_SYSKEYDOWN: u32 = 0x0104;

const VK_CONTROL: u16 = 0x11;
const VK_LCONTROL: u16 = 0xA2;
const VK_RCONTROL: u16 = 0xA3;
const VK_LWIN: u16 = 0x5B;
const VK_RWIN: u16 = 0x5C;
const VK_MENU: u16 = 0x12;
const VK_LMENU: u16 = 0xA4;
const VK_RMENU: u16 = 0xA5;

/// 钩子静默这么久才怀疑它被系统摘掉：底层钩子回调超时后 Windows 会悄悄卸载，
/// 但句柄还留着，击键统计会毫无征兆地归零。
const HOOK_SILENT_BEFORE_CHECK: Duration = Duration::from_secs(60);
/// 系统层面最近有过输入的窗口：用户真在按键时才值得重装，空闲时不折腾。
const HOOK_RECENT_INPUT: Duration = Duration::from_secs(2);

#[link(name = "user32")]
unsafe extern "system" {
    fn SetWindowsHookExW(
        id: i32,
        procedure: Option<unsafe extern "system" fn(i32, usize, isize) -> isize>,
        instance: *mut core::ffi::c_void,
        thread: u32,
    ) -> *mut core::ffi::c_void;
    fn UnhookWindowsHookEx(hook: *mut core::ffi::c_void) -> i32;
    fn CallNextHookEx(
        hook: *mut core::ffi::c_void,
        code: i32,
        wparam: usize,
        lparam: isize,
    ) -> isize;
    fn GetAsyncKeyState(vk: i32) -> i16;
    fn GetLastInputInfo(info: *mut LastInputInfo) -> i32;
    fn MessageBoxW(
        owner: *mut core::ffi::c_void,
        text: *const u16,
        caption: *const u16,
        flags: u32,
    ) -> i32;
}

/// 启动失败之类连界面都还没起来时的错误：弹一个系统消息框，别让进程静默退出。
///
/// release 是 `windows_subsystem = "windows"`，没有控制台，panic hook 也只写日志；
/// 用户看到的就是「双击没反应」。这里用 `MB_ICONERROR | MB_SETFOREGROUND` 把原因
/// 直接摆到屏幕最前面。
pub fn show_error_dialog(title: &str, message: &str) {
    let title = to_wide(title);
    let message = to_wide(message);
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            0x0000_0010 | 0x0001_0000,
        );
    }
}

/// `KBDLLHOOKSTRUCT`：钩子回调给的那一条按键 (24 字节)。
/// `LASTINPUTINFO`：系统层面最后一次输入的时间 (tick 计数)。
#[repr(C)]
struct LastInputInfo {
    cb_size: u32,
    dw_time: u32,
}

#[repr(C)]
struct KbdLlHookStruct {
    vk_code: u32,
    scan_code: u32,
    flags: u32,
    time: u32,
    extra: usize,
}

/// 钩子回调与 `take` 之间传递的那点状态 (回调是自由函数，挂不到实例上)。
#[derive(Default)]
struct KeyState {
    /// 现在是不是「在打」：不是就整条丢掉，连队列都不进 (见 [`KeyListener::set_active`])。
    active: bool,
    ctrl: bool,
    win: bool,
    alt: bool,
    /// 最近一次钩子回调的时刻；用来判断钩子是不是被系统摘掉了。
    last_event: Option<Instant>,
    pending: VecDeque<RawKey>,
}

static KEYS: Mutex<KeyState> = Mutex::new(KeyState {
    active: false,
    ctrl: false,
    win: false,
    alt: false,
    last_event: None,
    pending: VecDeque::new(),
});

/// 队列上限：正常每 200ms 就被界面取空一次；万一取键的一方停摆，也不能让钩子
/// 回调无限吃内存。超了丢最旧的键，留下最近的。
const KEY_PENDING_MAX: usize = 4096;

/// 钩子回调与 [`KeyListener::take`] / [`KeyListener::set_active`] 共用这把锁。
///
/// **持锁期间不得做任何可能抽到消息泵的事** (`cx.notify`、`window.update`、
/// 再次 `lock`)：`std::sync::Mutex` 不可重入，同线程重入会直接死锁。回调里只改
/// ctrl / win / 队列；`take` 与 `set_active` 的持锁段同样只碰 [`KeyState`]。
fn key_state() -> std::sync::MutexGuard<'static, KeyState> {
    // 钩子回调里不能 panic (跨 FFI 边界 panic 会直接终止进程)；真被毒了也照常取用，
    // 宁可少记几下也不要整个程序挂掉。
    KEYS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 收真实按键的底层键盘钩子 + 待取走的按键。
///
/// 钩子是**全局**的 (装钩子时线程 id 传 0)，所以只在真正要统计时安装：进入打字状态
/// (在打字页 && 窗口在前台 && 焦点在录入框) 才 `SetWindowsHookExW`，离开就立刻卸下。
/// 常驻一个未签名 exe 的全局键盘钩子容易引发隐私疑虑与杀软误报，按需安装能把这个
/// 窗口缩到最小。钩子只记录虚拟键码，从不拦截按键、也不记录输入内容。
pub struct KeyListener {
    /// 钩子句柄；`None` = 当前没装。
    hook: Option<*mut core::ffi::c_void>,
}

impl KeyListener {
    /// 启动时什么都不装：等真正进入打字状态再装。
    pub fn new() -> Self {
        Self { hook: None }
    }

    /// 打开 / 关上「收按键」，同时按需安装 / 卸载钩子。
    ///
    /// 由 [`crate::app::AppView::refresh_activity`] 跟着计时那条链路一起拨
    /// (窗口在前台 && 在打字页 && 焦点在录入框)，所以设置页上的输入、切到别的程序
    /// 之后的按键都不进队列。
    pub fn set_active(&mut self, active: bool) {
        if active {
            self.install();
        } else {
            self.uninstall();
        }
        let mut state = key_state();
        state.active = active;
        // 关掉时把已经收进来的也倒掉：那是切走之前那一瞬间的按键，不该算进下一轮。
        // 打开时不清 —— 那可能是刚刚丢掉焦点又补回来，队列里是这轮该记的键。
        if !active {
            state.pending.clear();
        }
    }

    /// 装上底层键盘钩子。失败不报错也不 panic：击键账为 0 不该让程序起不来。
    fn install(&mut self) {
        if self.hook.is_some() {
            return;
        }
        let hook = unsafe {
            SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(keyboard_hook),
                GetModuleHandleW(ptr::null()),
                0,
            )
        };
        if hook.is_null() {
            crate::applog::write("键盘钩子安装失败，击键统计将为 0");
            return;
        }
        // 装钩子的时候可能已经按着 Ctrl / Win (比如用快捷键切过来)，先照实际状态起个头。
        let mut state = key_state();
        state.ctrl = pressed(VK_CONTROL) || pressed(VK_LCONTROL) || pressed(VK_RCONTROL);
        state.win = pressed(VK_LWIN) || pressed(VK_RWIN);
        state.alt = pressed(VK_MENU) || pressed(VK_LMENU) || pressed(VK_RMENU);
        state.last_event = Some(Instant::now());
        self.hook = Some(hook);
        crate::applog::write("键盘钩子已安装 (进入打字状态)");
    }

    /// 卸下钩子：离开打字页、窗口失焦、退出程序或重装前都走这里。
    ///
    /// 卸载失败也要把 `self.hook` 清掉：句柄已经没用了，留着只会让 `install`
    /// 以为钩子还在、永远不再重装。
    fn uninstall(&mut self) {
        let Some(hook) = self.hook.take() else {
            return;
        };
        let removed = unsafe { UnhookWindowsHookEx(hook) };
        if removed == 0 {
            crate::applog::write(&format!(
                "键盘钩子卸载失败 (错误 {})，丢弃句柄",
                unsafe { GetLastError() }
            ));
        } else {
            crate::applog::write("键盘钩子已卸载 (离开打字状态)");
        }
    }

    /// 取走这一拍收到的按键 (取一次就清空)。
    ///
    /// 顺手检查钩子还活着没有：Windows 会在回调超时后悄悄卸载底层钩子，句柄还在
    /// 但再也没有回调。这里比较「钩子多久没回调」与「系统层面最近有没有输入」，
    /// 两者同时成立就重装；空闲时不重装，不白折腾。
    pub fn take(&mut self) -> Vec<RawKey> {
        self.ensure_hook_alive();
        if self.hook.is_none() {
            return Vec::new();
        }
        key_state().pending.drain(..).collect()
    }

    fn ensure_hook_alive(&mut self) {
        if self.hook.is_none() {
            return;
        }
        let silent_for = {
            let state = key_state();
            if !state.active {
                return;
            }
            state.last_event.map(|at| at.elapsed()).unwrap_or_default()
        };
        if silent_for < HOOK_SILENT_BEFORE_CHECK {
            return;
        }
        let Some(input_age) = last_session_input_age() else {
            return;
        };
        if input_age > HOOK_RECENT_INPUT {
            return;
        }
        crate::applog::write("键盘钩子长时间没有回调，按系统输入判断已失效，重新安装");
        self.uninstall();
        self.install();
    }
}

impl Drop for KeyListener {
    fn drop(&mut self) {
        if let Some(hook) = self.hook {
            unsafe { UnhookWindowsHookEx(hook) };
        }
    }
}

/// 钩子回调：`code >= 0` 才是真事件 (`HC_ACTION`)。**只记不看** —— 记完原样交给
/// 下一个钩子，从不返回非零去吞掉按键。
unsafe extern "system" fn keyboard_hook(code: i32, wparam: usize, lparam: isize) -> isize {
    if code >= 0 && lparam != 0 {
        // SAFETY: 系统给的 lparam 一定指向一个 KBDLLHOOKSTRUCT。
        let key = unsafe { &*(lparam as *const KbdLlHookStruct) };
        let down = wparam as u32 == WM_KEYDOWN || wparam as u32 == WM_SYSKEYDOWN;
        record_key(key.vk_code as u16, down);
    }
    unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
}

/// 记一下这一下按键：修饰键只更新状态，其余按下的键进队列 (且只在「在打」时)。
fn record_key(vk: u16, down: bool) {
    let mut state = key_state();
    state.last_event = Some(Instant::now());
    match vk {
        VK_CONTROL | VK_LCONTROL | VK_RCONTROL => state.ctrl = down,
        VK_LWIN | VK_RWIN => state.win = down,
        VK_MENU | VK_LMENU | VK_RMENU => state.alt = down,
        _ => {
            if down && state.active {
                let shortcut = state.ctrl || state.win || state.alt;
                if state.pending.len() >= KEY_PENDING_MAX {
                    state.pending.pop_front();
                }
                state.pending.push_back(RawKey { vk, shortcut });
            }
        }
    }
}

/// 这个键现在按着吗 (`GetAsyncKeyState` 的高位)。
fn pressed(vk: u16) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

/// 系统层面最后一次输入距今多久；`GetLastInputInfo` 失败时返回 `None`。
fn last_session_input_age() -> Option<Duration> {
    let mut info = LastInputInfo {
        cb_size: size_of::<LastInputInfo>() as u32,
        dw_time: 0,
    };
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return None;
    }
    let now = unsafe { GetTickCount() };
    // tick 计数是 32 位、约 49 天回绕一次，用 wrapping_sub 算差值。
    Some(Duration::from_millis(now.wrapping_sub(info.dw_time) as u64))
}

/// 窗口标题：程序名 + 一个英文空格 + 版本号 (2026-10 用户要求)。
///
/// 版本取 `Cargo.toml` 的 `version` (编译期注入 [`env!`] 的 `CARGO_PKG_VERSION`)，
/// 展示时**末位为 0 则省略** (1.17.0 → `v1.17`)，与 README 的版本写法一致。
/// 抓图脚本 (`utils/window_capture.py`) 按映像名找窗口，版本号怎么变都不影响它。
pub fn window_title() -> String {
    format!("智能跟打器 v{}", display_version(env!("CARGO_PKG_VERSION")))
}

/// 版本号的展示写法：末位是 0 就省掉那一位 (1.17.0 → 1.17、1.0.0 → 1.0)，
/// 不是 0 则整段保留 (1.17.1 → 1.17.1)。输入按 Cargo 的三段式
/// `major.minor.patch` 来。
fn display_version(version: &str) -> &str {
    // 末位 0 一位一位地省：2.0.0 → 2、1.2.0 → 1.2，末位非 0 就停。
    let mut trimmed = version;
    while let Some(prefix) = trimmed.strip_suffix(".0") {
        trimmed = prefix;
    }
    trimmed
}

// -------------------------------------------------------------- 系统主题色

/// `HKEY_CURRENT_USER` 预定义句柄：0xFFFFFFFF80000001 符号扩展到 64 位。
const HKEY_CURRENT_USER: isize = 0xffff_ffff_8000_0001u64 as isize;
/// `RRF_RT_REG_BINARY`：只接受 `REG_BINARY`。
const RRF_RT_REG_BINARY: u32 = 0x0000_0008;
/// `RRF_RT_REG_DWORD`：只接受 `REG_DWORD`。
const RRF_RT_REG_DWORD: u32 = 0x0000_0010;

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(
        hkey: isize,
        subkey: *const u16,
        value: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut core::ffi::c_void,
        size: *mut u32,
    ) -> i32;
}

/// 读取系统主题色 (0xRRGGBB)。
///
/// 注册表三处按可靠性排：AccentPalette 第 4 项 (偏移 12) 与 WinRT 的 Accent 逐位相同；
/// AccentColorMenu 老系统也有；DWM 那份在关掉「标题栏显示主题色」后就不再刷新，只能垫底。
pub fn system_accent() -> Option<u32> {
    const ACCENT_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent";
    const DWM_KEY: &str = "Software\\Microsoft\\Windows\\DWM";

    if let Some(bytes) = reg_binary(ACCENT_KEY, "AccentPalette") {
        // 8 个色调各 4 字节，第 4 项是基准色；形状不对就别猜。
        if bytes.len() >= 16 {
            let value = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
            return Some(abgr_to_rgb(value));
        }
    }
    if let Some(value) = reg_dword(ACCENT_KEY, "AccentColorMenu") {
        return Some(abgr_to_rgb(value));
    }
    if let Some(value) = reg_dword(DWM_KEY, "AccentColor") {
        return Some(abgr_to_rgb(value));
    }
    None
}

/// 32 位 ABGR (与 Win32 的 COLORREF 同序) 转 0xRRGGBB。
pub fn abgr_to_rgb(value: u32) -> u32 {
    ((value & 0x0000_00ff) << 16) | (value & 0x0000_ff00) | ((value >> 16) & 0x0000_00ff)
}

/// 读一个 `REG_BINARY` 值；不存在或类型不对返回 `None`。
fn reg_binary(subkey: &str, value: &str) -> Option<Vec<u8>> {
    let subkey = to_wide(subkey);
    let value = to_wide(value);
    let mut size = 64u32;
    let mut data = vec![0u8; size as usize];
    let mut kind = 0u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_BINARY,
            &mut kind,
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != 0 {
        return None;
    }
    data.truncate(size as usize);
    Some(data)
}

/// 读一个 `REG_DWORD` 值；不存在或类型不对返回 `None`。
fn reg_dword(subkey: &str, value: &str) -> Option<u32> {
    let subkey = to_wide(subkey);
    let value = to_wide(value);
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    let mut kind = 0u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            &mut kind,
            (&mut data as *mut u32).cast(),
            &mut size,
        )
    };
    (status == 0).then_some(data)
}

// -------------------------------------------------------------- 顶栏背景材质 (Mica)

// 工具条那一条 (客户区最上面 48 逻辑像素，见 `ui::layout::TOP_BAR_HEIGHT`) 不铺自己的底色，
// 透出 DWM 画在窗口背后的系统材质 Mica —— 与 Windows 11 自己的标题栏是同一种材质
// (2026-10 用户要求；DWM 调用就在下面 [`apply_mica`] 与 [`mica_supported`] 里)。
// 系统不支持时整条链路不启用，顶栏照旧铺面板色。
//
// 已确认的代价：窗口走非不透明合成后，gpui-pre 会关闭整窗 ClearType，中文长文会
// 略微发虚。这是保留 Mica 的取舍，不是渲染 bug；README 的常见问题里有同样说明。

/// `DWMWA_SYSTEMBACKDROP_TYPE`：系统背景材质，Windows 11 22H2 (build 22621) 起才有。
const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
/// `DWMSBT_MAINWINDOW`：Mica —— 采样桌面壁纸的那一种系统材质。
const DWMSBT_MAINWINDOW: i32 = 2;

/// Mica 的系统门槛。`DWMWA_SYSTEMBACKDROP_TYPE` 到 Windows 11 22H2 才有，21H2 与
/// Windows 10 一律当成不支持 (顶栏铺回面板色，不会留下一个透出桌面的窗口)。
const MICA_MIN_BUILD: u32 = 22621;

/// `RtlGetVersion` 的载荷 (`OSVERSIONINFOW` + `szCSDVersion[128]`)。
#[repr(C)]
struct OsVersionInfoW {
    size: u32,
    major: u32,
    minor: u32,
    build: u32,
    platform: u32,
    csd_version: [u16; 128],
}

/// Mica 实际挂上了没有 —— **界面只认这一个** (由 [`apply_mica`] 在窗口建好后写)。
///
/// 与 [`mica_supported`] 分开是因为「系统版本够」不等于「DWM 真的收下了属性」：
/// 只有真挂上了，窗口才可以是非不透明的 (非不透明 = GPUI 按全透明清屏，顶栏那一块
/// 就靠材质填上；属性没挂上还留着透明窗口，透出来的就是桌面本身)。
static MICA_ACTIVE: AtomicBool = AtomicBool::new(false);

/// 系统支不支持 Mica (只看系统版本)。
pub fn mica_supported() -> bool {
    windows_build() >= MICA_MIN_BUILD
}

/// 顶栏现在是不是透明的 Mica：工具条与窗口根元素都按它决定铺不铺底。
pub fn mica_active() -> bool {
    MICA_ACTIVE.load(Ordering::Relaxed)
}

/// 真实系统 build 号；问不到就当不支持。
fn windows_build() -> u32 {
    let mut info = OsVersionInfoW {
        size: size_of::<OsVersionInfoW>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform: 0,
        csd_version: [0; 128],
    };
    let status = unsafe { RtlGetVersion(&mut info) };
    if status < 0 { 0 } else { info.build }
}

/// 设一个整型 DWM 属性，返回是否成功。
fn dwm_set_int(hwnd: *mut core::ffi::c_void, attribute: u32, value: i32) -> bool {
    let call = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attribute,
            (&value as *const i32).cast(),
            size_of::<i32>() as u32,
        )
    };
    call >= 0
}

/// 给窗口挂上 DWM 的系统背景材质 (Mica)，顶栏那一条就靠它透出来。
///
/// 只有一步：`DwmSetWindowAttribute(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_MAINWINDOW)`。
/// GPUI 在窗口创建时已经跟着 `WindowOptions::window_background` 调过一次同样的话
/// (gpui-pre-windows 的 `set_background_appearance`，取 `MicaBackdrop` 时走的就是
/// 这条路)，这里再调一次是为了**拿到返回值**：失败就把窗口背景改回不透明 ——
/// 非不透明的窗口会按全透明清屏，材质没挂上透出来的就是桌面本身，比没效果更糟。
///
/// 参考实现里还有两步 (Qt 那套，见 `qt-windows-mica` 技能)：
/// `DwmExtendFrameIntoClientArea` 与 `SetWindowCompositionAttribute`
/// 的 `ACCENT_ENABLE_HOSTBACKDROP`，说是少了它们客户区会是一片纯黑。**这里不需要**
/// —— GPUI 的窗口本来就是 DirectComposition + 预乘 alpha 的交换链，实测把这两步补
/// 上 (两次调用都成功) 画面逐像素不变。
///
/// 返回是否真的挂上了；结果同时写进 [`mica_active`]。
pub fn apply_mica(window: &Window) -> bool {
    let applied = mica_supported()
        && hwnd_of(window)
            .is_some_and(|hwnd| dwm_set_int(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_MAINWINDOW));
    if !applied {
        window.set_background_appearance(WindowBackgroundAppearance::Opaque);
    }
    MICA_ACTIVE.store(applied, Ordering::Relaxed);
    applied
}

// -------------------------------------------------------------- 文件对话框

// `OPENFILENAMEW` 的 `Flags` 用到的几个 (commdlg.h)。
/// 选中的文件必须存在。
const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
/// 输入的路径必须存在。
const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
/// 不改程序当前的工作目录 (用户在对话框里换目录不该影响我们)。
const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
/// 用资源管理器风格的新式对话框 (带文件类型下拉框的那一版)。
const OFN_EXPLORER: u32 = 0x0008_0000;

/// `COINIT_APARTMENTTHREADED`：对话框内部要用 shell 的 COM 组件，线程得先初始化
/// 成单线程套间。
const COINIT_APARTMENTTHREADED: u32 = 0x2;

/// `OPENFILENAMEW` 的字段顺序照 `commdlg.h` 抄 (64 位下按 MSVC 的对齐规则排)：
/// 少一个字段或者顺序错了，`lStructSize` 就不是 Windows 认的那个尺寸，它会按别的
/// 版式去读后面的字段 —— 于是拿指针当字符串解引用，直接崩 (实测漏了 `lpstrFileTitle`
/// 与 `nMaxFileTitle` 时进程以 0xC0000005 挂掉)。
#[repr(C)]
struct OpenFileNameW {
    struct_size: u32,
    owner: *mut core::ffi::c_void,
    instance: *mut core::ffi::c_void,
    filter: *const u16,
    custom_filter: *mut u16,
    max_custom_filter: u32,
    filter_index: u32,
    file: *mut u16,
    max_file: u32,
    /// 只要文件名的缓冲区 (我们不用，但字段必须在)。
    file_title: *mut u16,
    max_file_title: u32,
    initial_dir: *const u16,
    title: *const u16,
    flags: u32,
    file_offset: u16,
    file_extension: u16,
    default_ext: *const u16,
    custom_data: isize,
    hook: *mut core::ffi::c_void,
    template_name: *const u16,
    reserved: *mut core::ffi::c_void,
    reserved_size: u32,
    flags_ex: u32,
}

#[link(name = "comdlg32")]
unsafe extern "system" {
    /// 返回 0 表示用户取消或者出错。
    fn GetOpenFileNameW(ofn: *mut OpenFileNameW) -> i32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *mut core::ffi::c_void, coinit: u32) -> i32;
    fn CoUninitialize();
}

/// 对话框回填文件名用的缓冲区 (字符数)：`OFN_EXPLORER` 下放得下长路径。
const DIALOG_PATH_CHARS: usize = 32_768;

/// 文件类型下拉框里的四类，写法是 Windows 要的 `名称\0通配符\0…\0\0`。
///
/// 前三类是 Rime 的三种文件；`.txt` 通用码表是 README 里承诺过的能力，也放进来
/// —— 下拉框只留三类的话，手上有散表的人就再也选不到它了。
pub fn dict_file_filter() -> String {
    let pairs = [
        ("Rime 码表 (*.dict.yaml)", "*.dict.yaml"),
        ("Rime 方案 (*.schema.yaml)", "*.schema.yaml"),
        ("方案压缩包 (*.zip)", "*.zip"),
        ("通用码表 (*.txt)", "*.txt"),
    ];
    let mut out = String::new();
    for (label, pattern) in pairs {
        out.push_str(label);
        out.push('\0');
        out.push_str(pattern);
        out.push('\0');
    }
    // 结尾的第二个 NUL：Windows 靠它认「类型列表到此为止」。
    out.push('\0');
    out
}

/// 弹标准的 Windows「打开」对话框 (带文件类型下拉框)，返回选中的文件。
///
/// **阻塞**，而且会跑自己的模态消息循环 —— 所以必须在**专用线程**上调用：在 GPUI
/// 的主线程上直接弹，窗口消息会在我们处理一次点击的过程中被重入派发 (上游 gpui
/// 的文件对话框同样把对话框放到别的线程，见 `gpui-pre-windows` 的
/// `dialog::show_dialog`)。跨线程只传主窗口的 HWND 数值 ([`window_handle_id`])。
///
/// 用户取消返回 `None`；这里不报错 —— 取消与失败都不值得打扰用户。
pub fn open_dict_dialog(owner: isize) -> Option<PathBuf> {
    // 对话框要用 shell 的 COM 组件：先把这个线程初始化成 STA，函数结束配对反初始化
    // (`CoInitializeEx` 返回「已经初始化过」也算成功，照样要配对)。
    let coinit = unsafe { CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED) };

    let filter = to_wide(&dict_file_filter());
    let title = to_wide("选择 Rime 码表、方案或方案压缩包");
    let mut buffer = vec![0u16; DIALOG_PATH_CHARS];
    let mut ofn = OpenFileNameW {
        struct_size: size_of::<OpenFileNameW>() as u32,
        owner: owner as *mut core::ffi::c_void,
        instance: ptr::null_mut(),
        filter: filter.as_ptr(),
        custom_filter: ptr::null_mut(),
        max_custom_filter: 0,
        // 默认选中第一类：Rime 码表。
        filter_index: 1,
        file: buffer.as_mut_ptr(),
        max_file: DIALOG_PATH_CHARS as u32,
        file_title: ptr::null_mut(),
        max_file_title: 0,
        initial_dir: ptr::null(),
        title: title.as_ptr(),
        flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        file_offset: 0,
        file_extension: 0,
        default_ext: ptr::null(),
        custom_data: 0,
        hook: ptr::null_mut(),
        template_name: ptr::null(),
        reserved: ptr::null_mut(),
        reserved_size: 0,
        flags_ex: 0,
    };
    let picked = unsafe { GetOpenFileNameW(&mut ofn) } != 0;
    if coinit >= 0 {
        unsafe { CoUninitialize() };
    }
    if !picked {
        return None;
    }
    path_from_wide(&buffer)
}

/// Rust 字符串 → UTF-16 + 结尾 NUL (Windows 的宽字符 API 都要这个形状)。
fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OutputDebugStringW(text: *const u16);
    fn GetLastError() -> u32;
    fn GetTickCount() -> u32;
    /// 模块句柄属于 kernel32；原先写在 user32 块里只是侥幸能链上。
    fn GetModuleHandleW(name: *const u16) -> *mut core::ffi::c_void;
}

/// 往调试输出写一行：release 没有控制台，stderr 没人看得到时至少还能用 DebugView 查。
pub fn output_debug_string(text: &str) {
    let wide = to_wide(text);
    unsafe { OutputDebugStringW(wide.as_ptr()) };
}

/// 对话框写回的文件名缓冲区 → 路径 (取到第一个 NUL 为止)。
fn path_from_wide(buffer: &[u16]) -> Option<PathBuf> {
    let end = buffer.iter().position(|c| *c == 0)?;
    if end == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buffer[..end])))
}

/// 取窗口的 HWND 并设置非客户区外观，返回是否成功。
fn set_dark_titlebar(window: &Window, dark: bool) -> bool {
    let Some(hwnd) = hwnd_of(window) else {
        return false;
    };
    let value: i32 = i32::from(dark);
    let call = |attribute: u32| unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attribute,
            (&value as *const i32).cast(),
            size_of::<i32>() as u32,
        )
    };
    let mut result = call(DWMWA_USE_IMMERSIVE_DARK_MODE);
    if result < 0 {
        result = call(DWMWA_USE_IMMERSIVE_DARK_MODE_OLD);
    }
    result >= 0
}

/// 标题栏外观缓存：记住已经应用过的值，避免每帧都去调 DWM。
#[derive(Default)]
pub struct TitlebarAppearance {
    /// 缓存必须连当时的系统外观一起记：系统主题一变，GPUI 会把非客户区改回系统
    /// 那一套；此时应用主题与目标 dark 都没变，只比 dark 就再也不会纠正。
    applied: Option<(bool, WindowAppearance)>,
}

impl TitlebarAppearance {
    /// 与目标主题不一致时才调用 DWM (每个窗口在 `render` 里调一次)。
    pub fn sync(&mut self, window: &Window, dark: bool) {
        let system = window.appearance();
        if self.applied == Some((dark, system)) {
            return;
        }
        if set_dark_titlebar(window, dark) {
            self.applied = Some((dark, system));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 队列有上限：取键的一方停摆时丢最旧的键，不让钩子回调无限吃内存。
    #[test]
    fn pending_keys_are_capped() {
        {
            let mut state = key_state();
            state.active = true;
            state.pending.clear();
        }
        for _ in 0..KEY_PENDING_MAX + 10 {
            record_key(0x41, true);
        }
        let mut state = key_state();
        assert_eq!(state.pending.len(), KEY_PENDING_MAX);
        state.pending.clear();
        state.active = false;
    }

    /// Alt+字母与 Ctrl / Win 组合一样是快捷键，不算实按键。
    #[test]
    fn alt_combinations_are_shortcuts() {
        {
            let mut state = key_state();
            state.active = true;
            state.ctrl = false;
            state.win = false;
            state.alt = false;
            state.pending.clear();
        }
        record_key(VK_LMENU, true);
        record_key(0x41, true); // Alt+A
        record_key(0x41, false);
        record_key(VK_LMENU, false);
        let mut state = key_state();
        assert_eq!(state.pending.len(), 1);
        assert!(state.pending[0].shortcut, "Alt+字母要标成快捷键");
        state.pending.clear();
        state.active = false;
    }

    #[test]
    fn display_version_drops_a_trailing_zero() {
        assert_eq!(display_version("1.17.0"), "1.17");
        assert_eq!(display_version("1.17.1"), "1.17.1", "末位不是 0 就整段保留");
        assert_eq!(display_version("1.0.0"), "1", "连续的 0 都省掉");
        assert_eq!(display_version("2.0.0"), "2");
    }

    #[test]
    fn abgr_channels_map_to_rgb() {
        // 蓝色主题色、金色 (DWM 那份常是过期的旧色) 与另一种蓝。
        assert_eq!(abgr_to_rgb(0x00D47800), 0x0000_78D4);
        assert_eq!(abgr_to_rgb(0xFF00B9FF), 0x00FF_B900);
        assert_eq!(abgr_to_rgb(0xFFC06700), 0x0000_67C0);
    }

    #[test]
    fn window_title_is_name_a_space_and_the_display_version() {
        let title = window_title();
        // 恰好一个英文空格隔开程序名与版本号 (多一个空格就会落进 version 里)。
        let (name, version) = title.split_once(' ').expect("标题要有程序名与版本号两段");
        assert_eq!(name, "智能跟打器");
        assert_eq!(
            version,
            format!("v{}", display_version(env!("CARGO_PKG_VERSION"))),
        );
    }

    /// 文件类型下拉框的筛子按 Windows 要的形状给：四组「名称 + 通配符」，
    /// 最后是双 NUL (末尾那个空串)。
    #[test]
    fn dialog_filter_lists_the_three_kinds_plus_plain_tables() {
        let filter = dict_file_filter();
        let parts: Vec<&str> = filter.split('\0').collect();
        assert_eq!(parts.len(), 4 * 2 + 2, "四组 + 结尾双 NUL 切出的两个空串");
        assert_eq!(parts[0], "Rime 码表 (*.dict.yaml)");
        assert_eq!(parts[1], "*.dict.yaml");
        assert_eq!(parts[2], "Rime 方案 (*.schema.yaml)");
        assert_eq!(parts[3], "*.schema.yaml");
        assert_eq!(parts[4], "方案压缩包 (*.zip)");
        assert_eq!(parts[5], "*.zip");
        assert_eq!(parts[6], "通用码表 (*.txt)");
        assert_eq!(parts[7], "*.txt");
        assert_eq!((parts[8], parts[9]), ("", ""), "结尾必须是双 NUL");
    }

    /// `OPENFILENAMEW` 的字节布局钉死在 64 位的 152 字节上：字段顺序、字段个数或者
    /// 对齐错一个，`lStructSize` 就不是 Windows 认的尺寸，它会按老版式去读后面的字段
    /// (实测漏掉 `file_title` / `max_file_title` 那两个字段时，进程一弹对话框就
    /// 0xC0000005)，所以这里按偏移量逐个验一遍 —— 光比大小不够，两个字段互换大小不变。
    #[test]
    fn the_dialog_struct_matches_the_win32_layout() {
        assert_eq!(
            size_of::<OpenFileNameW>(),
            152,
            "commdlg.h 的 OPENFILENAMEW"
        );
        assert_eq!(std::mem::offset_of!(OpenFileNameW, owner), 8);
        assert_eq!(std::mem::offset_of!(OpenFileNameW, filter), 24);
        assert_eq!(std::mem::offset_of!(OpenFileNameW, filter_index), 44);
        assert_eq!(std::mem::offset_of!(OpenFileNameW, file), 48);
        assert_eq!(std::mem::offset_of!(OpenFileNameW, max_file), 56);
        assert_eq!(std::mem::offset_of!(OpenFileNameW, file_title), 64);
        assert_eq!(std::mem::offset_of!(OpenFileNameW, max_file_title), 72);
        assert_eq!(std::mem::offset_of!(OpenFileNameW, initial_dir), 80);
        assert_eq!(std::mem::offset_of!(OpenFileNameW, title), 88);
        assert_eq!(std::mem::offset_of!(OpenFileNameW, flags), 96);
        assert_eq!(std::mem::offset_of!(OpenFileNameW, file_offset), 100);
        assert_eq!(std::mem::offset_of!(OpenFileNameW, default_ext), 104);
        assert_eq!(std::mem::offset_of!(OpenFileNameW, custom_data), 112);
        assert_eq!(std::mem::offset_of!(OpenFileNameW, reserved), 136);
        assert_eq!(std::mem::offset_of!(OpenFileNameW, flags_ex), 148);
    }
}
