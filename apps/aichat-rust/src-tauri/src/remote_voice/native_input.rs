//! Native, opt-in voice input. No shell, executable helper or renderer text API.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Delivery {
    Pasted,
    Submitted,
    Cleared,
    NotEditable,
    Cancelled,
    ModifiersHeld,
}

/// Paste and Enter use current focus without an accessibility snapshot.
/// Clear alone must confirm that current focus is an editable text control.
pub(crate) trait DeliveryBackend {
    fn modifiers_down(&self) -> bool;
    fn copy(&self, text: &str) -> Result<(), String>;
    fn paste(&self) -> Result<(), String>;
    fn submit(&self) -> Result<(), String>;
    fn clear(&self) -> Result<bool, String>;
}

pub(crate) fn is_submit_command(text: &str) -> bool {
    is_command(text, "发送提示词")
}
pub(crate) fn is_clear_command(text: &str) -> bool {
    is_command(text, "清除提示词")
}
fn is_command(text: &str, command: &str) -> bool {
    text.trim().trim_end_matches(|ch: char| {
        ch.is_whitespace() || matches!(ch, '。' | '．' | '.' | '！' | '!' | '？' | '?')
    }) == command
}

pub(crate) fn clear_current(
    enabled: &AtomicBool,
    backend: &impl DeliveryBackend,
) -> Result<Delivery, String> {
    if !enabled.load(Ordering::Acquire) {
        return Ok(Delivery::Cancelled);
    }
    if backend.modifiers_down() {
        return Ok(Delivery::ModifiersHeld);
    }
    if !enabled.load(Ordering::Acquire) {
        return Ok(Delivery::Cancelled);
    }
    Ok(if backend.clear()? {
        Delivery::Cleared
    } else {
        Delivery::NotEditable
    })
}

pub(crate) fn deliver_current(
    enabled: &AtomicBool,
    backend: &impl DeliveryBackend,
    text: &str,
) -> Result<Delivery, String> {
    deliver_transcript(enabled, backend, text, true)
}

fn deliver_transcript(
    enabled: &AtomicBool,
    backend: &impl DeliveryBackend,
    text: &str,
    complete: bool,
) -> Result<Delivery, String> {
    if !enabled.load(Ordering::Acquire) || text.trim().is_empty() {
        return Ok(Delivery::Cancelled);
    }
    if text.len() > 64_000 || text.contains('\0') {
        return Err("识别文字超出长度限制或包含无效字符".into());
    }
    if backend.modifiers_down() {
        return Ok(Delivery::ModifiersHeld);
    }
    if !enabled.load(Ordering::Acquire) {
        return Ok(Delivery::Cancelled);
    }
    if complete && is_clear_command(text) {
        return clear_current(enabled, backend);
    }
    // Only the complete final utterance is a command. Quotes and embedded or
    // suffixed occurrences remain ordinary dictation, without any submission.
    if complete && is_submit_command(text) {
        if backend.modifiers_down() {
            return Ok(Delivery::ModifiersHeld);
        }
        if !enabled.load(Ordering::Acquire) {
            return Ok(Delivery::Cancelled);
        }
        backend.submit()?;
        return Ok(Delivery::Submitted);
    }
    backend.copy(text)?;
    if !enabled.load(Ordering::Acquire) {
        return Ok(Delivery::Cancelled);
    }
    // A modifier may have been pressed while acquiring the clipboard. Do not
    // combine it with the paste gesture or replay an uncertain mutation.
    if backend.modifiers_down() {
        return Ok(Delivery::ModifiersHeld);
    }
    if !enabled.load(Ordering::Acquire) {
        return Ok(Delivery::Cancelled);
    }
    backend.paste()?;
    Ok(Delivery::Pasted)
}

pub struct NativeInput {
    enabled: AtomicBool,
    back_enabled: AtomicBool,
    gate: Mutex<()>,
    platform: platform::Input,
}

#[cfg(target_os = "macos")]
pub(super) fn missing_permission() -> Option<&'static str> {
    platform::permission(false)
}

impl NativeInput {
    #[cfg(target_os = "macos")]
    pub(super) fn request_permissions() -> Result<(), String> {
        match platform::permission(true) {
            Some(message) => Err(message.into()),
            None => Ok(()),
        }
    }

    pub fn new() -> Result<Self, String> {
        Ok(Self {
            enabled: AtomicBool::new(false),
            back_enabled: AtomicBool::new(false),
            gate: Mutex::new(()),
            platform: platform::Input::new()?,
        })
    }

    /// Arm device-scoped remote button guards while scanning or reconnecting.
    pub fn enable_remote_buttons(&self) -> Result<(), String> {
        #[cfg(windows)]
        {
            let _gate = self.gate.lock().map_err(|_| "系统输入状态不可用")?;
            self.platform.start()?;
            self.back_enabled.store(true, Ordering::Release);
        }
        Ok(())
    }

    /// Enable input delivery once the ATVV session is ready.
    pub fn start(&self) -> Result<(), String> {
        let _gate = self.gate.lock().map_err(|_| "系统输入状态不可用")?;
        if self.enabled.load(Ordering::Acquire) {
            return Ok(());
        }
        self.platform.start()?;
        self.back_enabled.store(true, Ordering::Release);
        self.enabled.store(true, Ordering::Release);
        Ok(())
    }

    pub(super) fn is_armed(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    /// Keep remote button guards active across reconnects until the user stops.
    pub fn disarm_ptt(&self) {
        #[cfg(windows)]
        {
            self.enabled.store(false, Ordering::Release);
        }
        #[cfg(not(windows))]
        {
            self.stop();
        }
    }

    pub fn stop(&self) {
        // Revoke before acquiring the gate; a pending delivery must not begin.
        self.enabled.store(false, Ordering::Release);
        self.back_enabled.store(false, Ordering::Release);
        #[cfg(target_os = "macos")]
        platform::interrupt_back();
        if let Ok(_gate) = self.gate.lock() {
            self.enabled.store(false, Ordering::Release);
            self.back_enabled.store(false, Ordering::Release);
            self.platform.stop();
        }
    }

    pub fn modifiers_down(&self) -> bool {
        self.platform.modifiers_down()
    }
    pub fn deliver(&self, text: &str) -> Result<Delivery, String> {
        let _gate = self.gate.lock().map_err(|_| "系统输入状态不可用")?;
        deliver_current(&self.enabled, &self.platform, text)
    }
    pub fn deliver_literal(&self, text: &str) -> Result<Delivery, String> {
        let _gate = self.gate.lock().map_err(|_| "系统输入状态不可用")?;
        deliver_transcript(&self.enabled, &self.platform, text, false)
    }
    pub fn clear_back(&self) -> Result<Delivery, String> {
        let _gate = self.gate.lock().map_err(|_| "系统输入状态不可用")?;
        #[cfg(target_os = "macos")]
        {
            if !self.enabled.load(Ordering::Acquire) {
                return Ok(Delivery::Cancelled);
            }
            platform::clear_back()
        }
        #[cfg(not(target_os = "macos"))]
        {
            clear_current(&self.back_enabled, &self.platform)
        }
    }
}

impl Drop for NativeInput {
    fn drop(&mut self) {
        self.stop();
    }
}

impl DeliveryBackend for platform::Input {
    fn modifiers_down(&self) -> bool {
        self.modifiers_down()
    }
    fn copy(&self, text: &str) -> Result<(), String> {
        self.copy(text)
    }
    fn paste(&self) -> Result<(), String> {
        self.paste()
    }
    fn submit(&self) -> Result<(), String> {
        self.submit()
    }
    fn clear(&self) -> Result<bool, String> {
        self.clear()
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::c_char;
    use std::sync::Mutex;

    #[link(name = "AppKit", kind = "framework")]
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn keepwork_voice_input_permissions(request: bool) -> i32;
        fn keepwork_voice_input_start() -> i32;
        fn keepwork_voice_input_stop();
        fn keepwork_voice_input_modifiers() -> bool;
        fn keepwork_voice_input_copy(bytes: *const c_char, len: usize) -> bool;
        fn keepwork_voice_input_paste() -> bool;
        fn keepwork_voice_input_submit() -> bool;
        fn keepwork_voice_input_clear() -> i32;
        fn keepwork_voice_input_clear_back() -> i32;
        fn keepwork_voice_interrupt_back();
    }

    pub(super) fn interrupt_back() {
        unsafe { keepwork_voice_interrupt_back() }
    }
    pub(super) fn clear_back() -> Result<super::Delivery, String> {
        use super::Delivery;
        match unsafe { keepwork_voice_input_clear_back() } {
            0 => Ok(Delivery::Cleared),
            1 => Ok(Delivery::NotEditable),
            3 => Ok(Delivery::ModifiersHeld),
            5 => Ok(Delivery::Cancelled),
            _ => Err("无法清空当前输入框，请检查辅助功能权限或目标应用的编辑支持。".into()),
        }
    }

    fn permission_error(code: i32) -> &'static str {
        match code {
            1 => "将识别文字输入当前输入框需要辅助功能权限。点击“启动语音输入”，在系统设置 → 隐私与安全性 → 辅助功能中允许系统提示的应用。从 IDE 或终端启动时，以系统显示的名称为准。按系统提示重新打开应用，再点启动。",
            2 => "遥控器语音键需要输入监控权限。点击“启动语音输入”，在系统设置 → 隐私与安全性 → 输入监控中允许系统提示的应用。从 IDE 或终端启动时，以系统显示的名称为准。按系统提示重新打开应用，再点启动。",
            _ => "无法检查系统输入权限，请重新启动语音输入。",
        }
    }

    pub(super) fn permission(request: bool) -> Option<&'static str> {
        let result = unsafe { keepwork_voice_input_permissions(request) };
        (result != 0).then(|| permission_error(result))
    }

    // The native event tap is process-wide; only the owning object may stop it.
    pub struct Input {
        owned: Mutex<bool>,
    }
    impl Input {
        pub fn new() -> Result<Self, String> {
            Ok(Self {
                owned: Mutex::new(false),
            })
        }
        pub fn start(&self) -> Result<(), String> {
            let mut owned = self.owned.lock().map_err(|_| "语音键状态不可用")?;
            if *owned {
                return Ok(());
            }
            let result = unsafe { keepwork_voice_input_start() };
            if result == 0 {
                *owned = true;
                return Ok(());
            }
            Err(match result {
                1 | 2 => permission_error(result).into(),
                3 => "另一个遥控器语音会话正在使用遥控器按键".into(),
                _ => "无法启动系统语音键监听，请检查辅助功能和输入监控权限".into(),
            })
        }
        pub fn stop(&self) {
            if let Ok(mut owned) = self.owned.lock() {
                if *owned {
                    unsafe { keepwork_voice_input_stop() };
                    *owned = false;
                }
            }
        }
        pub fn modifiers_down(&self) -> bool {
            unsafe { keepwork_voice_input_modifiers() }
        }
        pub fn copy(&self, text: &str) -> Result<(), String> {
            if unsafe { keepwork_voice_input_copy(text.as_ptr().cast(), text.len()) } {
                Ok(())
            } else {
                Err("无法写入系统剪贴板；未执行粘贴".into())
            }
        }
        pub fn paste(&self) -> Result<(), String> {
            if unsafe { keepwork_voice_input_paste() } {
                Ok(())
            } else {
                Err("无法发送系统粘贴，请检查辅助功能权限；不会自动重试".into())
            }
        }
        pub fn submit(&self) -> Result<(), String> {
            if unsafe { keepwork_voice_input_submit() } {
                Ok(())
            } else {
                Err("无法发送回车，请检查辅助功能权限；不会自动重试".into())
            }
        }
        pub fn clear(&self) -> Result<bool, String> {
            match unsafe { keepwork_voice_input_clear() } {
                0 => Ok(true),
                1 => Ok(false),
                _ => Err("无法发送清空指令，请检查辅助功能权限；不会自动重试".into()),
            }
        }
    }
}

#[cfg(windows)]
pub(super) use platform::set_windows_key_mode;
#[cfg(windows)]
pub(crate) use platform::{classroom_listener, exclusive_keys_active, robot_listener};

#[cfg(windows)]
mod platform {
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{GlobalFree, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
        VK_APPS, VK_BACK, VK_BROWSER_BACK, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F5, VK_LEFT,
        VK_RETURN, VK_RIGHT, VK_UP,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, CreateWindowExW, DestroyWindow, GetAncestor, GetClassNameW,
        GetForegroundWindow, GetGUIThreadInfo, GetMessageW, PeekMessageW, PostThreadMessageW,
        SetWindowsHookExW, UnhookWindowsHookEx, GA_ROOT, GUITHREADINFO, GUI_INMENUMODE,
        GUI_INMOVESIZE, GUI_POPUPMENUMODE, GUI_SYSTEMMENUMODE, HWND_MESSAGE, KBDLLHOOKSTRUCT,
        LLKHF_EXTENDED, LLKHF_INJECTED, LLKHF_UP, MSG, PM_NOREMOVE, WH_KEYBOARD_LL, WM_QUIT,
    };

    static MENU_GUARD: AtomicBool = AtomicBool::new(false);
    static CLAIMED: AtomicBool = AtomicBool::new(false);
    static HOOK_DPAD: AtomicBool = AtomicBool::new(true);

    pub(crate) fn exclusive_keys_active() -> bool {
        MENU_GUARD.load(Ordering::Acquire) && HOOK_DPAD.load(Ordering::Acquire)
            && (super::super::teacher_keys::capture_keys() || super::super::home_windows::demo_owns_ok())
    }

    pub(crate) fn set_windows_key_mode(mode: super::super::WindowsKeyMode) {
        super::super::home_windows::clear_pet_enter_makes();
        let hook = mode == super::super::WindowsKeyMode::Hook;
        HOOK_DPAD.store(hook, Ordering::Release);
        super::super::teacher_keys::guard_changed(hook && MENU_GUARD.load(Ordering::Acquire));
    }

    thread_local! {
        // Only the Bumi control keys below use these slots. Starting a new hook
        // thread starts with no known presses, even after a device reconnect.
        static SUPPRESSED_MAKES: std::cell::RefCell<[Option<bool>; 256]> =
            const { std::cell::RefCell::new([None; 256]) };
    }

    // A press claimed in Hook stays claimed through its break, even if the
    // user switches to Focus while holding it. Keep only these five controls.
    thread_local! {
        static EXCLUSIVE_KEYS: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ExclusiveEdge {
        Pass,
        FirstMake,
        Consume,
    }

    fn dpad_mask(vk: u16) -> u8 {
        match vk {
            VK_UP => 1,
            VK_DOWN => 2,
            VK_LEFT => 4,
            VK_RIGHT => 8,
            VK_RETURN => 16,
            _ => 0,
        }
    }

    fn exclusive_dpad_edge(
        held: &std::cell::Cell<u8>,
        mask: u8,
        active: bool,
        release: bool,
        already_down: bool,
    ) -> ExclusiveEdge {
        let was_claimed = held.get() & mask != 0;
        if release {
            held.set(held.get() & !mask);
            // A previously forwarded make must receive its break. Otherwise
            // the OS can keep moving the slideshow after capture has ended.
            if was_claimed || (active && !already_down) {
                ExclusiveEdge::Consume
            } else {
                ExclusiveEdge::Pass
            }
        } else if was_claimed {
            ExclusiveEdge::Consume
        } else if !active {
            ExclusiveEdge::Pass
        } else if already_down {
            ExclusiveEdge::Consume
        } else {
            held.set(held.get() | mask);
            ExclusiveEdge::FirstMake
        }
    }

    fn paired_control_edge(
        suppressed_make: &mut Option<bool>,
        release: bool,
        source_matches: bool,
        down_in_windows: bool,
    ) -> bool {
        if release {
            return suppressed_make.take() == Some(true) && source_matches && !down_in_windows;
        }
        // Raw Input can identify the remote only after this hook has forwarded
        // the first make. Its repeat or break cannot retroactively claim it.
        let suppress = source_matches && !down_in_windows && *suppressed_make != Some(false);
        *suppressed_make = Some(suppress);
        suppress
    }

    fn modifiers_held() -> bool {
        [0x10, 0x11, 0x12, 0x5B, 0x5C].iter().any(|key| unsafe { GetAsyncKeyState(*key) } < 0)
    }

    fn keyboard_event(vk: u16, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                    ..Default::default()
                },
            },
        }
    }

    // Record sends F5 and Menu sends the Windows context-menu key. Reserve
    // both before Raw Input identifies a device, including repeats and key-up.
    fn listener_reserves_key(vk: u16, listening: bool) -> bool {
        listening && matches!(vk, VK_F5 | VK_APPS)
    }

    // The hook sees physical controls before Windows decides whether to
    // deliver WM_INPUT. Do not wait for a second report or replay one.
    const MENU_BIT: u8 = 32;
    thread_local! {
        static ROBOT_HELD: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    }

    fn robot_edge(held: &std::cell::Cell<u8>, mask: u8, connected: bool, visible: bool,
                  release: bool, already_down: bool) -> ExclusiveEdge {
        let active = connected && (visible || mask == MENU_BIT);
        if mask == 0 { return ExclusiveEdge::Pass; }
        let edge = exclusive_dpad_edge(held, mask, active, release, already_down);
        if active && edge == ExclusiveEdge::Pass {
            ExclusiveEdge::Consume
        } else {
            edge
        }
    }

    fn confirms_menu(vk: u16, menu: bool, release: bool, held: u8) -> bool {
        menu && !release && held == 0 && matches!(vk, VK_RETURN | VK_RIGHT)
    }

    fn robot_control(vk: u16, kb: &KBDLLHOOKSTRUCT) -> bool {
        use super::super::{buttons::directions, home_windows, teacher_keys as keys};
        let mask = if vk == VK_APPS { MENU_BIT } else { dpad_mask(vk) };
        if mask == 0 { return false; }
        let release = kb.flags & LLKHF_UP != 0;
        let connected = keys::connected();
        let visible = keys::owns_robot_keys();
        let menu = keys::menu_open();
        let shortcut = mask == MENU_BIT && !home_windows::demo_owns_ok()
            && (CLASSROOM_LISTENER.load(Ordering::Acquire) || MENU_GUARD.load(Ordering::Acquire));
        // Synthetic input cannot cause motion, toggle the menu or release
        // a physical key. It also cannot send Enter to another application.
        if kb.flags & LLKHF_INJECTED != 0 {
            return visible || menu || shortcut || (connected && mask == MENU_BIT);
        }
        if vk == VK_RETURN {
            if menu && !release { super::super::reply_keys_windows::note_make(kb.time); }
            keys::enter(kb.time, kb.flags & LLKHF_EXTENDED != 0, release, false);
        }
        ROBOT_HELD.with(|held| {
            let before = held.get();
            let edge = robot_edge(held, mask, connected || shortcut || menu, visible || menu, release,
                unsafe { GetAsyncKeyState(i32::from(vk)) < 0 });
            if edge == ExclusiveEdge::Pass { return false; }
            if held.get() == before { return true; }
            if mask == MENU_BIT {
                if !release { keys::toggle_menu(); }
            } else if confirms_menu(vk, menu, release, before) {
                keys::choose_shortcut();
            } else if vk != VK_RETURN {
                let arrows = [(1, "up"), (2, "down"), (4, "left"), (8, "right")];
                let pressed: Vec<String> = arrows.iter().filter(|(bit, _)| held.get() & bit != 0)
                    .map(|(_, key)| String::from(*key)).collect();
                let single = pressed.len() == 1 && held.get() == mask;
                if menu && single && !release {
                    keys::navigate_menu(&pressed[0]);
                }
                // A selection may close the menu on this very make.
                // Never reuse it as a walking command.
                let enabled = visible && !menu && !home_windows::demo_owns_ok()
                    && held.get() & (MENU_BIT | dpad_mask(VK_RETURN)) == 0;
                if enabled && !release { keys::manual_input(); }
                keys::direction(if enabled && pressed.len() == 1 { Some(&pressed[0]) } else { None });
                directions::robot_arrows(&pressed, enabled);
            }
            true
        })
    }

    unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 && lparam != 0 {
            let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
            let vk = if kb.scanCode == 0x5d && kb.flags & LLKHF_EXTENDED != 0 {
                VK_APPS
            } else {
                kb.vkCode as u16
            };
            if robot_control(vk, kb) || listener_reserves_key(vk, MENU_GUARD.load(Ordering::Acquire)) {
                return 1;
            }
            let dpad = dpad_mask(vk);
            let menu = super::super::teacher_keys::menu_open();
            let exclusive = dpad != 0 && !super::super::teacher_keys::connected() && exclusive_keys_active()
                && (!super::super::home_windows::chat_is_foreground()
                    || super::super::home_windows::demo_owns_ok() || menu);
            if dpad != 0 {
                let edge = EXCLUSIVE_KEYS.with(|held| exclusive_dpad_edge(
                    held, dpad, exclusive, kb.flags & LLKHF_UP != 0,
                    GetAsyncKeyState(i32::from(vk)) < 0,
                ));
                if edge != ExclusiveEdge::Pass {
                    // An exclusive Enter belongs to the current narration even
                    // when a slideshow has focus. Never forward it to a draft.
                    if vk == VK_RETURN && edge == ExclusiveEdge::FirstMake
                        && super::super::reply_keys_windows::armed()
                        && !super::super::home_windows::demo_owns_ok()
                        && !menu
                        && !modifiers_held()
                    {
                        super::super::reply_keys_windows::note_make(kb.time);
                        if let Some((context, owner)) = super::super::reply_keys_windows::offer() {
                            super::super::reply_keys_windows::dispatch(&context, &owner);
                        }
                    }
                    return 1;
                }
            }
            if !MENU_GUARD.load(Ordering::Acquire) {
                return CallNextHookEx(null_mut(), code, wparam, lparam);
            }
            if kb.vkCode == u32::from(VK_RETURN) && super::super::reply_keys_windows::armed()
                && !menu
                && !super::super::home_windows::demo_owns_ok() {
                if kb.flags & LLKHF_UP == 0 && super::super::home_windows::chat_is_foreground() {
                    super::super::reply_keys_windows::note_make(kb.time);
                }
                return CallNextHookEx(null_mut(), code, wparam, lparam);
            }
            if MENU_GUARD.load(Ordering::Acquire)
                && kb.vkCode == VK_RETURN as u32 && kb.flags & LLKHF_UP == 0
                && kb.flags & LLKHF_INJECTED != 0
                && super::super::home_windows::has_unique_remote()
                && super::super::home_windows::pet_is_foreground()
                && !menu
            {
                super::super::home_windows::remember_pet_enter(kb.time, false);
            }
            let tv_scan = super::super::home_windows::is_tv_scan_code(
                kb.scanCode,
                kb.flags & LLKHF_EXTENDED != 0,
            );
            #[cfg(feature = "tv-probe")]
            if !tv_scan
                && kb.vkCode == windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_OEM_3 as u32
            {
                eprintln!("TV HOOK OEM_3 scan=0x{:x} flags=0x{:x}", kb.scanCode, kb.flags);
            }
            if kb.vkCode < 256 && kb.flags & LLKHF_INJECTED == 0
                && (tv_scan || (dpad == 0 && super::super::home_windows::is_suppressed_remote_vk(vk)))
            {
                let release = kb.flags & LLKHF_UP != 0;
                let suppress = if tv_scan {
                    super::super::home_windows::should_suppress_tv_edge(kb.time, release)
                } else if vk == VK_BROWSER_BACK && super::super::home_windows::has_unique_remote() {
                    true
                } else if release {
                    super::super::home_windows::take_key_keyup_suppression(vk)
                } else {
                    super::super::home_windows::should_suppress_key_keydown(vk)
                };
                let bumi_control = matches!(
                    vk,
                    VK_APPS
                        | VK_UP
                        | VK_DOWN
                        | VK_LEFT
                        | VK_RIGHT
                        | VK_RETURN
                        | VK_ESCAPE
                        | VK_BROWSER_BACK
                );
                let suppress = if !tv_scan && bumi_control {
                    SUPPRESSED_MAKES.with_borrow_mut(|keys| {
                        paired_control_edge(
                            &mut keys[vk as usize],
                            release,
                            suppress,
                            GetAsyncKeyState(i32::from(vk)) < 0,
                        )
                    })
                } else {
                    suppress
                };
                #[cfg(feature = "tv-probe")]
                if tv_scan {
                    eprintln!(
                        "TV HOOK vk=0x{vk:x} release={release} stamp={} unique={} suppress={suppress}",
                        kb.time,
                        super::super::home_windows::has_unique_remote(),
                    );
                }
                if suppress {
                    return 1;
                }
            }
        }
        CallNextHookEx(null_mut(), code, wparam, lparam)
    }

    #[cfg(test)]
    mod control_edge_tests {
        use super::{listener_reserves_key, VK_APPS, VK_F5};
        use super::{dpad_mask, exclusive_dpad_edge, paired_control_edge, ExclusiveEdge, VK_DOWN, VK_LEFT, VK_RETURN, VK_RIGHT, VK_UP};
        use std::cell::Cell;

        #[test]
        fn only_fresh_menu_ok_or_right_confirms_and_never_a_chord() {
            for vk in [VK_RETURN, VK_RIGHT] {
                assert!(super::confirms_menu(vk, true, false, 0));
                assert!(!super::confirms_menu(vk, true, true, 0));
                assert!(!super::confirms_menu(vk, true, false, dpad_mask(VK_DOWN)));
                assert!(!super::confirms_menu(vk, false, false, 0));
            }
            for vk in [VK_UP, VK_DOWN, VK_LEFT, VK_APPS] {
                assert!(!super::confirms_menu(vk, true, false, 0));
            }
        }

        #[test]
        fn robot_claims_all_five_keys_and_menu_without_chat_or_raw_input() {
            use super::{robot_edge, MENU_BIT};
            use ExclusiveEdge::{Consume, FirstMake, Pass};
            let held = Cell::new(0);
            for mask in [VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_RETURN].map(dpad_mask) {
                assert_eq!(robot_edge(&held, mask, false, true, false, false), Pass);
                assert_eq!(robot_edge(&held, mask, true, false, false, false), Pass);
                assert_eq!(robot_edge(&held, mask, true, true, false, true), Consume);
                assert_eq!(robot_edge(&held, mask, true, true, true, true), Consume);
                assert_eq!(robot_edge(&held, mask, true, true, false, false), FirstMake);
                assert_eq!(robot_edge(&held, mask, true, true, false, false), Consume);
                assert_eq!(robot_edge(&held, mask, true, false, true, false), Consume);
                assert_eq!(robot_edge(&held, mask, true, false, false, false), Pass);
            }
            for visible in [false, true] {
                assert_eq!(robot_edge(&held, MENU_BIT, true, visible, false, false), FirstMake);
                assert_eq!(robot_edge(&held, MENU_BIT, true, visible, false, false), Consume);
                assert_eq!(robot_edge(&held, MENU_BIT, true, true, true, false), Consume);
            }
            assert_eq!(robot_edge(&held, 0, true, true, false, false), Pass);
        }

        #[test]
        fn listener_reserves_only_record_and_menu_globally_until_stopped() {
            for listening in [false, true, false] {
                for vk in 1..=254 {
                    assert_eq!(
                        listener_reserves_key(vk, listening),
                        listening && (vk == VK_F5 || vk == VK_APPS),
                        "vk={vk:#x} listening={listening}",
                    );
                }
            }
        }

        #[test]
        fn hook_claims_the_first_make_repeats_and_break_of_all_five_keys() {
            use ExclusiveEdge::{Consume, FirstMake, Pass};
            let held = Cell::new(0);
            for vk in [VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_RETURN].map(dpad_mask) {
                assert_eq!(exclusive_dpad_edge(&held, vk, false, false, false), Pass);
                assert_eq!(exclusive_dpad_edge(&held, vk, true, false, false), FirstMake);
                assert_eq!(exclusive_dpad_edge(&held, vk, true, false, false), Consume);
            }
            for vk in [VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_RETURN].map(dpad_mask) {
                assert_eq!(exclusive_dpad_edge(&held, vk, true, true, false), Consume);
                assert_eq!(exclusive_dpad_edge(&held, vk, false, false, false), Pass);
            }
            assert_eq!(dpad_mask(0x41), 0);
            assert_eq!(dpad_mask(0x70), 0);
        }

        #[test]
        fn switching_modes_mid_press_preserves_the_original_break() {
            use ExclusiveEdge::{Consume, FirstMake, Pass};
            let held = Cell::new(0);
            let vk = dpad_mask(VK_RETURN);
            assert_eq!(exclusive_dpad_edge(&held, vk, true, false, false), FirstMake);
            assert_eq!(exclusive_dpad_edge(&held, vk, false, false, false), Consume);
            assert_eq!(exclusive_dpad_edge(&held, vk, false, true, false), Consume);
            assert_eq!(exclusive_dpad_edge(&held, vk, false, false, false), Pass);
            // The OS already has a make; suppress its repeat but release it normally.
            assert_eq!(exclusive_dpad_edge(&held, vk, true, false, true), Consume);
            assert_eq!(exclusive_dpad_edge(&held, vk, true, true, true), Pass);
            assert_eq!(exclusive_dpad_edge(&held, vk, true, false, false), FirstMake);
        }

        #[test]
        fn late_raw_control_make_cannot_strand_the_key_down_in_windows() {
            let mut owned = None;
            // The hook runs first, then Raw Input identifies a device-scoped control.
            assert!(!paired_control_edge(&mut owned, false, false, false));
            assert!(!paired_control_edge(&mut owned, false, true, true));
            assert!(!paired_control_edge(&mut owned, true, true, true));
            assert!(owned.is_none());
            // An already held key also gets its break when the hook starts late.
            assert!(!paired_control_edge(&mut owned, true, true, true));
        }

        #[test]
        fn a_matched_remote_press_suppresses_both_edges_and_fails_open_on_source_loss() {
            let mut owned = None;
            assert!(paired_control_edge(&mut owned, false, true, false));
            assert!(paired_control_edge(&mut owned, false, true, false));
            assert!(paired_control_edge(&mut owned, true, true, false));
            assert!(!paired_control_edge(&mut owned, true, true, false));
            assert!(paired_control_edge(&mut owned, false, true, false));
            assert!(!paired_control_edge(&mut owned, false, false, false));
            assert!(!paired_control_edge(&mut owned, true, true, false));
            assert!(paired_control_edge(&mut owned, false, true, false));
            assert!(!paired_control_edge(&mut owned, true, false, false));
        }
    }

    struct Hook {
        thread_id: u32,
        cancelled: Arc<AtomicBool>,
        thread: JoinHandle<()>,
    }
    // Bumi can outlive dictation. Keep physical Enter as a stop and only
    // claim matching remote edges for a visible, connected robot.
    static SHARED: Mutex<Option<Hook>> = Mutex::new(None);
    static CLASSROOM_LISTENER: AtomicBool = AtomicBool::new(false);
    pub(crate) fn classroom_listener(enabled: bool) {
        if CLASSROOM_LISTENER.load(Ordering::Acquire) == enabled { return; }
        let Ok(mut guard) = SHARED.lock() else { return };
        if enabled && Input::ensure_hook(&mut guard).is_err() { return; }
        CLASSROOM_LISTENER.store(enabled, Ordering::Release);
        Input::release_unused(&mut guard);
    }
    static ROBOT_LISTENER: AtomicBool = AtomicBool::new(false);
    pub struct Input { started: AtomicBool }

    pub(crate) fn robot_listener(connected: bool) -> Result<(), String> {
        let mut guard = SHARED.lock().map_err(|_| "按键监听不可用")?;
        if connected {
            Input::ensure_hook(&mut guard)?;
        }
        ROBOT_LISTENER.store(connected, Ordering::Release);
        Input::release_unused(&mut guard);
        Ok(())
    }

    impl Input {
        pub fn new() -> Result<Self, String> {
            Ok(Self { started: AtomicBool::new(false) })
        }
        pub fn start(&self) -> Result<(), String> {
            let mut guard = SHARED.lock().map_err(|_| "语音键状态不可用")?;
            if MENU_GUARD.load(Ordering::Acquire) && !self.started.load(Ordering::Acquire) {
                return Err("另一个遥控器语音会话正在使用遥控器按键".into());
            }
            Self::ensure_hook(&mut guard)?;
            self.started.store(true, Ordering::Release);
            MENU_GUARD.store(true, Ordering::Release);
            super::super::teacher_keys::guard_changed(HOOK_DPAD.load(Ordering::Acquire));
            Ok(())
        }
        fn ensure_hook(guard: &mut Option<Hook>) -> Result<(), String> {
            if guard.is_some() { return Ok(()); }
            if CLAIMED
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return Err("另一个遥控器语音会话正在使用遥控器按键".into());
            }
            let cancelled = Arc::new(AtomicBool::new(false));
            let cancel_thread = Arc::clone(&cancelled);
            let startup_thread_id = Arc::new(AtomicU32::new(0));
            let report_thread_id = Arc::clone(&startup_thread_id);
            let (sender, receiver) = mpsc::sync_channel(1);
            let thread = thread::spawn(move || unsafe {
                // Force creation of the thread queue before reporting its ID.
                let mut message = MSG::default();
                PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE);
                report_thread_id.store(GetCurrentThreadId(), Ordering::Release);
                let hook = SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(keyboard_hook),
                    GetModuleHandleW(null()),
                    0,
                );
                if hook.is_null() {
                    let _ = sender.send(Err(()));
                    CLAIMED.store(false, Ordering::Release);
                    return;
                }
                let _ = sender.send(Ok(GetCurrentThreadId()));
                #[cfg(feature = "tv-probe")]
                eprintln!("TV HOOK READY");
                while !cancel_thread.load(Ordering::Acquire) {
                    let result = GetMessageW(&mut message, null_mut(), 0, 0);
                    if result <= 0 {
                        break;
                    }
                }
                #[cfg(feature = "tv-probe")]
                eprintln!("TV HOOK EXIT");
                MENU_GUARD.store(false, Ordering::Release);
                UnhookWindowsHookEx(hook);
                CLAIMED.store(false, Ordering::Release);
            });
            match receiver.recv_timeout(Duration::from_secs(2)) {
                Ok(Ok(thread_id)) => {
                    *guard = Some(Hook {
                        thread_id,
                        cancelled,
                        thread,
                    });
                    Ok(())
                }
                _ => {
                    cancelled.store(true, Ordering::Release);
                    MENU_GUARD.store(false, Ordering::Release);
                    let thread_id = startup_thread_id.load(Ordering::Acquire);
                    if thread_id != 0 {
                        unsafe {
                            PostThreadMessageW(thread_id, WM_QUIT, 0, 0);
                        }
                    }
                    Err("无法启动系统语音键监听，请检查当前桌面权限后重试".into())
                }
            }
        }
        pub fn stop(&self) {
            if let Ok(mut guard) = SHARED.lock() {
                if self.started.swap(false, Ordering::AcqRel) {
                    MENU_GUARD.store(false, Ordering::Release);
                    super::super::teacher_keys::guard_changed(false);
                    super::super::home_windows::clear_menu_suppression();
                    Self::release_unused(&mut guard);
                }
            }
        }
        fn release_unused(guard: &mut Option<Hook>) {
            if !MENU_GUARD.load(Ordering::Acquire) && !ROBOT_LISTENER.load(Ordering::Acquire)
                && !CLASSROOM_LISTENER.load(Ordering::Acquire) {
                if let Some(hook) = guard.take() {
                    hook.cancelled.store(true, Ordering::Release);
                    unsafe {
                        PostThreadMessageW(hook.thread_id, WM_QUIT, 0, 0);
                    }
                    let _ = hook.thread.join();
                }
            }
        }
        pub fn modifiers_down(&self) -> bool {
            modifiers_held()
        }
        pub fn copy(&self, text: &str) -> Result<(), String> {
            let value: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
            unsafe {
                let memory = GlobalAlloc(GMEM_MOVEABLE, value.len() * 2);
                if memory.is_null() {
                    return Err("无法分配系统剪贴板内存".into());
                }
                let pointer = GlobalLock(memory);
                if pointer.is_null() {
                    GlobalFree(memory);
                    return Err("无法锁定系统剪贴板内存".into());
                }
                std::ptr::copy_nonoverlapping(value.as_ptr(), pointer.cast::<u16>(), value.len());
                GlobalUnlock(memory);
                // A message-only owner avoids OpenClipboard(NULL)'s null-owner
                // behavior and never creates a visible or focused window.
                let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
                let owner = CreateWindowExW(
                    0,
                    class.as_ptr(),
                    null(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    null_mut(),
                    GetModuleHandleW(null()),
                    null(),
                );
                if owner.is_null() {
                    GlobalFree(memory);
                    return Err("无法创建系统剪贴板所有者；未执行粘贴".into());
                }
                let mut opened = false;
                for _ in 0..5 {
                    if OpenClipboard(owner) != 0 {
                        opened = true;
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                let success =
                    opened && EmptyClipboard() != 0 && !SetClipboardData(13, memory).is_null();
                if opened {
                    CloseClipboard();
                }
                DestroyWindow(owner);
                if !success {
                    GlobalFree(memory);
                    return Err("无法写入系统剪贴板；未执行粘贴".into());
                }
            }
            Ok(())
        }
        pub fn paste(&self) -> Result<(), String> {
            let keys = [
                keyboard_event(VK_CONTROL, false),
                keyboard_event(b'V' as u16, false),
                keyboard_event(b'V' as u16, true),
                keyboard_event(VK_CONTROL, true),
            ];
            if unsafe {
                SendInput(
                    keys.len() as u32,
                    keys.as_ptr(),
                    std::mem::size_of::<INPUT>() as i32,
                )
            } != keys.len() as u32
            {
                // Release any injected held keys, but never retry the mutation.
                let releases = [
                    keyboard_event(b'V' as u16, true),
                    keyboard_event(VK_CONTROL, true),
                ];
                unsafe {
                    SendInput(
                        releases.len() as u32,
                        releases.as_ptr(),
                        std::mem::size_of::<INPUT>() as i32,
                    );
                }
                return Err("系统未完整接收粘贴按键；文字已复制，不会自动重试".into());
            }
            Ok(())
        }
        pub fn submit(&self) -> Result<(), String> {
            if super::super::teacher_keys::owns_robot_keys() {
                return Err("小布米正在接管回车键，请先隐藏桌宠。".into());
            }
            if exclusive_keys_active() {
                return Err("已拦截 Windows 回车键。请先在遥控器设置中取消拦截，再向当前应用发送回车。".into());
            }
            let keys = [
                keyboard_event(VK_RETURN, false),
                keyboard_event(VK_RETURN, true),
            ];
            if unsafe {
                SendInput(
                    keys.len() as u32,
                    keys.as_ptr(),
                    std::mem::size_of::<INPUT>() as i32,
                )
            } != keys.len() as u32
            {
                // The key-down might already have submitted. Only release the
                // key; never retry it or fall back to pasting command text.
                let release = [keyboard_event(VK_RETURN, true)];
                unsafe {
                    SendInput(1, release.as_ptr(), std::mem::size_of::<INPUT>() as i32);
                }
                return Err("系统未完整接收回车，发送结果未知；不会自动重试".into());
            }
            Ok(())
        }
        pub fn clear(&self) -> Result<bool, String> {
            if !editable_focus() {
                return Ok(false);
            }
            if self.modifiers_down() {
                return Err("请先松开修饰键，再清空输入框。".into());
            }
            let keys = [
                keyboard_event(VK_CONTROL, false),
                keyboard_event(b'A' as u16, false),
                keyboard_event(b'A' as u16, true),
                keyboard_event(VK_CONTROL, true),
                keyboard_event(VK_BACK, false),
                keyboard_event(VK_BACK, true),
            ];
            if unsafe {
                SendInput(
                    keys.len() as u32,
                    keys.as_ptr(),
                    std::mem::size_of::<INPUT>() as i32,
                )
            } != keys.len() as u32
            {
                let releases = [
                    keyboard_event(b'A' as u16, true),
                    keyboard_event(VK_CONTROL, true),
                    keyboard_event(VK_BACK, true),
                ];
                unsafe {
                    SendInput(
                        releases.len() as u32,
                        releases.as_ptr(),
                        std::mem::size_of::<INPUT>() as i32,
                    );
                }
                return Err("系统未完整接收清空按键，结果未知；不会自动重试".into());
            }
            Ok(true)
        }
    }

    unsafe fn window_class_name(hwnd: windows_sys::Win32::Foundation::HWND) -> String {
        if hwnd.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 96];
        let len = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if len <= 0 {
            String::new()
        } else {
            String::from_utf16_lossy(&buf[..len as usize])
        }
    }

    unsafe fn active_gui_focus() -> Option<(windows_sys::Win32::Foundation::HWND, GUITHREADINFO)> {
        let foreground = GetForegroundWindow();
        if foreground.is_null() {
            return None;
        }
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // Query `0` (the active foreground input thread) rather than the top-level
        // window's host thread so out-of-process child HWNDs (WebView2, UWP/WinUI)
        // report their true focused window and caret.
        if GetGUIThreadInfo(0, &mut info) == 0
            || info.flags
                & (GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE | GUI_INMOVESIZE)
                != 0
            || info.hwndFocus.is_null()
            || (info.hwndFocus != foreground && GetAncestor(info.hwndFocus, GA_ROOT) != foreground)
        {
            return None;
        }
        Some((foreground, info))
    }

    fn has_insertion_caret(info: &GUITHREADINFO) -> bool {
        if info.hwndCaret.is_null() || info.hwndCaret != info.hwndFocus {
            return false;
        }
        let r = info.rcCaret;
        r.bottom
            .checked_sub(r.top)
            .is_some_and(|h| (2..=256).contains(&h))
            && r.right
                .checked_sub(r.left)
                .is_some_and(|w| (0..=128).contains(&w))
    }

    // Read only role/flags, never the value or selection. UIA timeouts keep an
    // unresponsive provider from indefinitely blocking the BLE event loop.
    fn editable_focus() -> bool {
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_MULTITHREADED,
        };
        use windows::Win32::UI::Accessibility::{
            CUIAutomation8, IUIAutomation2, IUIAutomationValuePattern, UIA_CustomControlTypeId,
            UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_GroupControlTypeId,
            UIA_PaneControlTypeId, UIA_ValuePatternId, UIA_WindowControlTypeId,
        };
        unsafe {
            let Some((foreground, info)) = active_gui_focus() else {
                return false;
            };
            let focus_class = window_class_name(info.hwndFocus);
            let fg_class = window_class_name(foreground);
            let is_chromium = focus_class.starts_with("Chrome_") || fg_class.starts_with("Chrome_");
            let is_richedit = focus_class.to_ascii_lowercase().contains("richedit");
            if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                return false;
            }
            let result = (|| -> windows::core::Result<bool> {
                let automation: IUIAutomation2 =
                    CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
                automation.SetConnectionTimeout(500)?;
                automation.SetTransactionTimeout(500)?;
                let max_attempts = if is_chromium { 20 } else { 1 };
                for attempt in 0..max_attempts {
                    if attempt > 0 {
                        thread::sleep(Duration::from_millis(60));
                        let Some((cur_fg, cur_info)) = active_gui_focus() else {
                            return Ok(false);
                        };
                        if cur_fg != foreground || cur_info.hwndFocus != info.hwndFocus {
                            return Ok(false);
                        }
                    }
                    let Ok(focus) = automation.GetFocusedElement() else {
                        if is_chromium && attempt + 1 < max_attempts {
                            continue;
                        }
                        return Ok(false);
                    };
                    if !focus.CurrentHasKeyboardFocus()?.as_bool()
                        || !focus.CurrentIsEnabled()?.as_bool()
                        || focus.CurrentIsPassword()?.as_bool()
                    {
                        return Ok(false);
                    }
                    let role = focus.CurrentControlType()?;
                    if let Ok(value) =
                        focus.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    {
                        if value.CurrentIsReadOnly()?.as_bool() {
                            return Ok(false);
                        }
                        if [
                            UIA_EditControlTypeId,
                            UIA_DocumentControlTypeId,
                            UIA_CustomControlTypeId,
                        ]
                        .contains(&role)
                        {
                            return Ok(active_gui_focus().is_some_and(|(after_fg, after_info)| {
                                after_fg == foreground && after_info.hwndFocus == info.hwndFocus
                            }));
                        }
                    }
                    if role == UIA_EditControlTypeId
                        || ([
                            UIA_DocumentControlTypeId,
                            UIA_CustomControlTypeId,
                            UIA_PaneControlTypeId,
                        ]
                        .contains(&role)
                            && (has_insertion_caret(&info) || is_richedit))
                    {
                        return Ok(active_gui_focus().is_some_and(|(after_fg, after_info)| {
                            after_fg == foreground && after_info.hwndFocus == info.hwndFocus
                        }));
                    }
                    // Cold Chromium/Electron windows initially expose a Pane/Document/Window
                    // wrapper while building the renderer accessibility tree asynchronously.
                    let pending_chromium = is_chromium
                        && [
                            UIA_PaneControlTypeId,
                            UIA_DocumentControlTypeId,
                            UIA_WindowControlTypeId,
                            UIA_GroupControlTypeId,
                        ]
                        .contains(&role);
                    if !pending_chromium {
                        return Ok(false);
                    }
                }
                Ok(false)
            })()
            .unwrap_or(false);
            CoUninitialize();
            result
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    pub struct Input;
    impl Input {
        pub fn new() -> Result<Self, String> {
            Err("遥控器语音输入目前支持 Windows 和 macOS".into())
        }
        pub fn start(&self) -> Result<(), String> {
            Err("当前平台不支持系统语音输入".into())
        }
        pub fn stop(&self) {}
        pub fn modifiers_down(&self) -> bool {
            true
        }
        pub fn copy(&self, _: &str) -> Result<(), String> {
            Err("当前平台不支持系统剪贴板".into())
        }
        pub fn paste(&self) -> Result<(), String> {
            Err("当前平台不支持系统粘贴".into())
        }
        pub fn submit(&self) -> Result<(), String> {
            Err("当前平台不支持系统回车输入".into())
        }
        pub fn clear(&self) -> Result<bool, String> {
            Err("当前平台不支持清空输入框".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    #[cfg(all(windows, feature = "tv-probe"))]
    #[test]
    #[ignore = "requires a Windows desktop with a physical RC003"]
    fn live_tv_key_probe() {
        let listener = super::super::home_windows::HomeListener::start().unwrap();
        let input = NativeInput::new().unwrap();
        input.enable_remote_buttons().unwrap();
        let status = listener.status();
        eprintln!("TV SOURCE ready={} {}", status.ready, status.error);
        eprintln!("按遥控器 TV 键和普通键盘反引号键，探针将在 20 秒后退出。");
        std::thread::sleep(std::time::Duration::from_secs(20));
        drop(input);
        drop(listener);
    }

    struct FakeBackend<'a> {
        enabled: &'a AtomicBool,
        clipboard: RefCell<Vec<String>>,
        paste_attempts: Cell<usize>,
        submit_attempts: Cell<usize>,
        clear_attempts: Cell<usize>,
        editable: Cell<bool>,
        clear_error: bool,
        modifiers: RefCell<VecDeque<bool>>,
        modifier_checks: Cell<usize>,
        stop_on_check: Option<usize>,
        stop_on_copy: bool,
        copy_error: bool,
        paste_error: bool,
        submit_error: bool,
        current_focus: Cell<u8>,
        delivered_to: RefCell<Vec<u8>>,
        submitted_to: RefCell<Vec<u8>>,
    }
    impl<'a> FakeBackend<'a> {
        fn new(enabled: &'a AtomicBool) -> Self {
            Self {
                enabled,
                clipboard: RefCell::new(vec![]),
                paste_attempts: Cell::new(0),
                submit_attempts: Cell::new(0),
                clear_attempts: Cell::new(0),
                editable: Cell::new(true),
                clear_error: false,
                modifiers: RefCell::new(VecDeque::from([false, false])),
                modifier_checks: Cell::new(0),
                stop_on_check: None,
                stop_on_copy: false,
                copy_error: false,
                paste_error: false,
                submit_error: false,
                current_focus: Cell::new(1),
                delivered_to: RefCell::new(vec![]),
                submitted_to: RefCell::new(vec![]),
            }
        }
        fn assert_no_side_effects(&self) {
            assert!(self.clipboard.borrow().is_empty());
            assert_eq!(self.paste_attempts.get(), 0);
            assert_eq!(self.submit_attempts.get(), 0);
            assert_eq!(self.clear_attempts.get(), 0);
            assert!(self.delivered_to.borrow().is_empty());
            assert!(self.submitted_to.borrow().is_empty());
        }
    }
    impl DeliveryBackend for FakeBackend<'_> {
        fn modifiers_down(&self) -> bool {
            let check = self.modifier_checks.get() + 1;
            self.modifier_checks.set(check);
            if self.stop_on_check == Some(check) {
                self.enabled.store(false, Ordering::Release);
            }
            self.modifiers.borrow_mut().pop_front().unwrap_or(false)
        }
        fn copy(&self, text: &str) -> Result<(), String> {
            self.clipboard.borrow_mut().push(text.to_string());
            if self.stop_on_copy {
                self.enabled.store(false, Ordering::Release);
            }
            if self.copy_error {
                return Err("clipboard unavailable".into());
            }
            Ok(())
        }
        fn paste(&self) -> Result<(), String> {
            self.paste_attempts.set(self.paste_attempts.get() + 1);
            self.delivered_to
                .borrow_mut()
                .push(self.current_focus.get());
            if self.paste_error {
                return Err("uncertain native paste".into());
            }
            Ok(())
        }
        fn submit(&self) -> Result<(), String> {
            self.submit_attempts.set(self.submit_attempts.get() + 1);
            self.submitted_to
                .borrow_mut()
                .push(self.current_focus.get());
            if self.submit_error {
                return Err("uncertain native submit".into());
            }
            Ok(())
        }
        fn clear(&self) -> Result<bool, String> {
            self.clear_attempts.set(self.clear_attempts.get() + 1);
            if self.clear_error {
                return Err("uncertain native clear".into());
            }
            Ok(self.editable.get())
        }
    }

    #[test]
    fn current_focus_pastes_once_without_an_accessibility_selection_snapshot() {
        let enabled = AtomicBool::new(true);
        let backend = FakeBackend::new(&enabled);
        backend.current_focus.set(2); // User selected this input during recognition.
        assert_eq!(
            deliver_current(&enabled, &backend, "当前输入框").unwrap(),
            Delivery::Pasted
        );
        assert_eq!(&*backend.clipboard.borrow(), &["当前输入框"]);
        assert_eq!(backend.paste_attempts.get(), 1);
        assert_eq!(&*backend.delivered_to.borrow(), &[2]);
        assert_eq!(backend.submit_attempts.get(), 0);
    }

    #[test]
    fn disabled_empty_or_invalid_text_never_touches_clipboard_or_input() {
        let disabled = AtomicBool::new(false);
        let backend = FakeBackend::new(&disabled);
        assert_eq!(
            deliver_current(&disabled, &backend, "private transcript").unwrap(),
            Delivery::Cancelled
        );
        backend.assert_no_side_effects();
        for text in ["", " \n\t"] {
            let enabled = AtomicBool::new(true);
            let backend = FakeBackend::new(&enabled);
            assert_eq!(
                deliver_current(&enabled, &backend, text).unwrap(),
                Delivery::Cancelled
            );
            backend.assert_no_side_effects();
        }
        for text in ["invalid\0text".to_string(), "x".repeat(64_001)] {
            let enabled = AtomicBool::new(true);
            let backend = FakeBackend::new(&enabled);
            assert!(deliver_current(&enabled, &backend, &text).is_err());
            backend.assert_no_side_effects();
        }
    }

    #[test]
    fn a_modifier_held_before_delivery_prevents_both_clipboard_write_and_paste() {
        let enabled = AtomicBool::new(true);
        let backend = FakeBackend::new(&enabled);
        *backend.modifiers.borrow_mut() = VecDeque::from([true]);
        assert_eq!(
            deliver_current(&enabled, &backend, "text").unwrap(),
            Delivery::ModifiersHeld
        );
        backend.assert_no_side_effects();
    }

    #[test]
    fn stop_during_clipboard_acquisition_cannot_paste_or_retry() {
        let enabled = AtomicBool::new(true);
        let mut backend = FakeBackend::new(&enabled);
        backend.stop_on_copy = true;
        assert_eq!(
            deliver_current(&enabled, &backend, "text").unwrap(),
            Delivery::Cancelled
        );
        assert_eq!(backend.clipboard.borrow().len(), 1);
        assert_eq!(backend.paste_attempts.get(), 0);
        assert_eq!(
            deliver_current(&enabled, &backend, "late result").unwrap(),
            Delivery::Cancelled
        );
        assert_eq!(backend.clipboard.borrow().len(), 1);
    }

    #[test]
    fn stop_during_either_modifier_check_prevents_the_next_mutation() {
        for check in [1, 2] {
            let enabled = AtomicBool::new(true);
            let mut backend = FakeBackend::new(&enabled);
            backend.stop_on_check = Some(check);
            assert_eq!(
                deliver_current(&enabled, &backend, "text").unwrap(),
                Delivery::Cancelled
            );
            assert_eq!(backend.clipboard.borrow().len(), check - 1);
            assert_eq!(backend.paste_attempts.get(), 0);
        }
    }

    #[test]
    fn modifier_pressed_during_copy_prevents_the_paste_and_is_reported_explicitly() {
        let enabled = AtomicBool::new(true);
        let backend = FakeBackend::new(&enabled);
        *backend.modifiers.borrow_mut() = VecDeque::from([false, true]);
        assert_eq!(
            deliver_current(&enabled, &backend, "text").unwrap(),
            Delivery::ModifiersHeld
        );
        assert_eq!(backend.clipboard.borrow().len(), 1);
        assert_eq!(backend.paste_attempts.get(), 0);
    }

    #[test]
    fn clipboard_and_uncertain_paste_failures_are_never_retried() {
        let enabled = AtomicBool::new(true);
        let mut clipboard_failure = FakeBackend::new(&enabled);
        clipboard_failure.copy_error = true;
        assert!(deliver_current(&enabled, &clipboard_failure, "text").is_err());
        assert_eq!(clipboard_failure.clipboard.borrow().len(), 1);
        assert_eq!(clipboard_failure.paste_attempts.get(), 0);
        let mut paste_failure = FakeBackend::new(&enabled);
        paste_failure.paste_error = true;
        assert!(deliver_current(&enabled, &paste_failure, "text").is_err());
        assert_eq!(paste_failure.clipboard.borrow().len(), 1);
        assert_eq!(paste_failure.paste_attempts.get(), 1);
        assert_eq!(paste_failure.delivered_to.borrow().len(), 1);
    }

    #[test]
    fn a_stopped_native_instance_has_no_system_side_effects() {
        #[cfg(windows)]
        let _guard = super::super::home_windows::suppression_test();
        #[cfg(any(target_os = "macos", windows))]
        {
            let input = NativeInput::new().unwrap();
            assert_eq!(
                input.deliver("private transcript").unwrap(),
                Delivery::Cancelled
            );
            input.stop();
            assert_eq!(
                input.deliver("late transcript").unwrap(),
                Delivery::Cancelled
            );
            assert_eq!(input.deliver("发送提示词").unwrap(), Delivery::Cancelled);
        }
    }

    #[test]
    fn exact_send_command_with_only_allowed_terminal_punctuation_submits_once_without_copy_or_paste(
    ) {
        for command in [
            "发送提示词",
            " 发送提示词 \n",
            "\u{3000}发送提示词。\u{3000}",
            "发送提示词．",
            "发送提示词.",
            "发送提示词！",
            "发送提示词!",
            "发送提示词？",
            "发送提示词?",
            "发送提示词？！",
            "发送提示词...",
            "发送提示词 。 \n",
        ] {
            let enabled = AtomicBool::new(true);
            let backend = FakeBackend::new(&enabled);
            backend.current_focus.set(3);
            assert_eq!(
                deliver_current(&enabled, &backend, command).unwrap(),
                Delivery::Submitted,
                "{command:?}"
            );
            assert!(backend.clipboard.borrow().is_empty());
            assert_eq!(backend.paste_attempts.get(), 0);
            assert_eq!(backend.submit_attempts.get(), 1);
            assert_eq!(&*backend.submitted_to.borrow(), &[3]);
        }
    }

    #[test]
    fn recovered_prefix_can_only_be_pasted_even_if_it_matches_a_command() {
        for text in ["发送提示词。", "清除提示词"] {
            let enabled = AtomicBool::new(true);
            let backend = FakeBackend::new(&enabled);
            assert_eq!(
                deliver_transcript(&enabled, &backend, text, false).unwrap(),
                Delivery::Pasted
            );
            assert_eq!(backend.paste_attempts.get(), 1);
            assert_eq!(&*backend.clipboard.borrow(), &[text]);
        }
    }

    #[test]
    fn embedded_command_quotes_internal_spaces_and_nonterminal_punctuation_remain_plain_dictation()
    {
        for text in [
            "不要发送提示词",
            "请把发送提示词写下来",
            "发送提示词以后再修改",
            "发送 提示词",
            "。发送提示词",
            "“发送提示词”",
            "\"发送提示词\"",
            "发送提示词…",
            "发送提示词，",
            "发送提示词,",
            "发送提示词；",
            "发送提示词;",
            "发送提示词：",
            "发送提示词:",
            "发送提示词\n再修改",
        ] {
            let enabled = AtomicBool::new(true);
            let backend = FakeBackend::new(&enabled);
            assert_eq!(
                deliver_current(&enabled, &backend, text).unwrap(),
                Delivery::Pasted,
                "{text:?}"
            );
            assert_eq!(&*backend.clipboard.borrow(), &[text]);
            assert_eq!(backend.paste_attempts.get(), 1);
            assert_eq!(backend.submit_attempts.get(), 0);
        }
    }

    #[test]
    fn stopped_invalid_or_modifier_held_commands_never_touch_clipboard_or_submit() {
        let enabled = AtomicBool::new(false);
        let backend = FakeBackend::new(&enabled);
        assert_eq!(
            deliver_current(&enabled, &backend, "发送提示词").unwrap(),
            Delivery::Cancelled
        );
        backend.assert_no_side_effects();
        for text in ["发送提示词\0".to_string(), "发送提示词".repeat(20_000)] {
            let enabled = AtomicBool::new(true);
            let backend = FakeBackend::new(&enabled);
            assert!(deliver_current(&enabled, &backend, &text).is_err());
            backend.assert_no_side_effects();
        }
        for checks in [VecDeque::from([true]), VecDeque::from([false, true])] {
            let enabled = AtomicBool::new(true);
            let backend = FakeBackend::new(&enabled);
            *backend.modifiers.borrow_mut() = checks;
            assert_eq!(
                deliver_current(&enabled, &backend, "发送提示词").unwrap(),
                Delivery::ModifiersHeld
            );
            backend.assert_no_side_effects();
        }
    }

    #[test]
    fn stop_during_either_command_guard_prevents_submission_and_any_fallback_paste() {
        for check in [1, 2] {
            let enabled = AtomicBool::new(true);
            let mut backend = FakeBackend::new(&enabled);
            backend.stop_on_check = Some(check);
            assert_eq!(
                deliver_current(&enabled, &backend, "发送提示词").unwrap(),
                Delivery::Cancelled
            );
            backend.assert_no_side_effects();
        }
    }

    #[test]
    fn uncertain_submit_failure_is_attempted_once_without_retry_or_dictation_fallback() {
        let enabled = AtomicBool::new(true);
        let mut backend = FakeBackend::new(&enabled);
        backend.submit_error = true;
        assert!(deliver_current(&enabled, &backend, "发送提示词。").is_err());
        assert_eq!(backend.submit_attempts.get(), 1);
        assert_eq!(backend.submitted_to.borrow().len(), 1);
        assert!(backend.clipboard.borrow().is_empty());
        assert_eq!(backend.paste_attempts.get(), 0);
    }

    #[test]
    fn clear_command_only_clears_the_current_editable_input_without_clipboard_or_return() {
        for text in [
            "清除提示词",
            " 清除提示词。 ",
            "清除提示词？！",
            "\u{3000}清除提示词\n",
        ] {
            let enabled = AtomicBool::new(true);
            let backend = FakeBackend::new(&enabled);
            assert_eq!(
                deliver_current(&enabled, &backend, text).unwrap(),
                Delivery::Cleared
            );
            assert_eq!(backend.clear_attempts.get(), 1);
            assert!(backend.clipboard.borrow().is_empty());
            assert_eq!(backend.submit_attempts.get(), 0);
            assert_eq!(backend.paste_attempts.get(), 0);
        }
        for text in [
            "不要清除提示词",
            "“清除提示词”",
            "清除 提示词",
            "清除提示词，",
            "清除提示词后重写",
        ] {
            let enabled = AtomicBool::new(true);
            let backend = FakeBackend::new(&enabled);
            assert_eq!(
                deliver_current(&enabled, &backend, text).unwrap(),
                Delivery::Pasted
            );
            assert_eq!(backend.clear_attempts.get(), 0);
        }
    }

    #[test]
    fn clear_respects_stop_modifiers_editability_and_never_retries_uncertain_deletion() {
        let enabled = AtomicBool::new(false);
        let backend = FakeBackend::new(&enabled);
        assert_eq!(
            clear_current(&enabled, &backend).unwrap(),
            Delivery::Cancelled
        );
        backend.assert_no_side_effects();
        enabled.store(true, Ordering::Release);
        *backend.modifiers.borrow_mut() = VecDeque::from([true]);
        assert_eq!(
            clear_current(&enabled, &backend).unwrap(),
            Delivery::ModifiersHeld
        );
        backend.assert_no_side_effects();
        backend.editable.set(false);
        assert_eq!(
            clear_current(&enabled, &backend).unwrap(),
            Delivery::NotEditable
        );
        assert_eq!(backend.clear_attempts.get(), 1);
        assert!(backend.clipboard.borrow().is_empty());
        assert_eq!(backend.submit_attempts.get(), 0);
        assert_eq!(backend.paste_attempts.get(), 0);
        let mut failure = FakeBackend::new(&enabled);
        failure.clear_error = true;
        assert!(clear_current(&enabled, &failure).is_err());
        assert_eq!(failure.clear_attempts.get(), 1);
        assert!(failure.clipboard.borrow().is_empty());
        assert_eq!(failure.submit_attempts.get(), 0);
        assert_eq!(failure.paste_attempts.get(), 0);
    }

    async fn final_asr_text_fixture(
        partial: &'static str,
        final_text: &'static str,
        text_in_done: bool,
    ) -> String {
        use futures_util::{SinkExt, StreamExt};
        use tokio::net::TcpListener;
        use tokio::sync::watch;
        use tokio_tungstenite::tungstenite::Message;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!(
            "ws://{}/speech?asr_format=pcm&asr_rate=16000",
            listener.local_addr().unwrap()
        );
        let peer = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            socket
                .send(Message::Text(r#"{"type":"ready"}"#.into()))
                .await
                .unwrap();
            while let Some(message) = socket.next().await {
                if let Message::Text(text) = message.unwrap() {
                    assert_eq!(
                        serde_json::from_str::<serde_json::Value>(&text).unwrap()["type"],
                        "asr_end"
                    );
                    break;
                }
            }
            socket
                .send(Message::Text(
                    serde_json::json!({"type":"asr", "event":"result", "text":partial}).to_string(),
                ))
                .await
                .unwrap();
            if text_in_done {
                socket
                    .send(Message::Text(
                        serde_json::json!({"type":"asr", "event":"done", "text":final_text})
                            .to_string(),
                    ))
                    .await
                    .unwrap();
            } else {
                socket
                    .send(Message::Text(
                        serde_json::json!({"type":"asr", "event":"result", "text":final_text})
                            .to_string(),
                    ))
                    .await
                    .unwrap();
                socket
                    .send(Message::Text(r#"{"type":"asr","event":"done"}"#.into()))
                    .await
                    .unwrap();
            }
        });
        let (_owner, cancel) = watch::channel(false);
        let text = super::super::asr::transcribe_fixture(&[16, -16], cancel, &endpoint)
            .await
            .unwrap();
        peer.await.unwrap();
        text
    }

    #[tokio::test]
    async fn partial_asr_command_followed_by_a_long_final_sentence_pastes_without_submitting() {
        let text = final_asr_text_fixture("发送提示词", "请把发送提示词写下来", false).await;
        assert_eq!(text, "请把发送提示词写下来");
        let enabled = AtomicBool::new(true);
        let backend = FakeBackend::new(&enabled);
        assert_eq!(
            deliver_current(&enabled, &backend, &text).unwrap(),
            Delivery::Pasted
        );
        assert_eq!(&*backend.clipboard.borrow(), &[text]);
        assert_eq!(backend.paste_attempts.get(), 1);
        assert_eq!(backend.submit_attempts.get(), 0);
    }

    #[tokio::test]
    async fn only_the_final_asr_command_submits_once_without_copy_or_paste() {
        let text = final_asr_text_fixture("请先等一下", "发送提示词！", true).await;
        let enabled = AtomicBool::new(true);
        let backend = FakeBackend::new(&enabled);
        assert_eq!(
            deliver_current(&enabled, &backend, &text).unwrap(),
            Delivery::Submitted
        );
        assert!(backend.clipboard.borrow().is_empty());
        assert_eq!(backend.paste_attempts.get(), 0);
        assert_eq!(backend.submit_attempts.get(), 1);
    }

    #[test]
    fn two_independent_completed_commands_are_not_text_deduplicated() {
        let enabled = AtomicBool::new(true);
        let backend = FakeBackend::new(&enabled);
        assert_eq!(
            deliver_current(&enabled, &backend, "发送提示词").unwrap(),
            Delivery::Submitted
        );
        assert_eq!(
            deliver_current(&enabled, &backend, "发送提示词").unwrap(),
            Delivery::Submitted
        );
        assert_eq!(backend.submit_attempts.get(), 2);
        assert!(backend.clipboard.borrow().is_empty());
        assert_eq!(backend.paste_attempts.get(), 0);
    }
}
