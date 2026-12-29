use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use protocol::HotkeyBinding;
use tracing::{info, warn};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL,
    MOD_NOREPEAT, MOD_SHIFT, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, MSG, PM_REMOVE, WM_HOTKEY};

const ID_CLEAN_FEED: i32 = 1;
const ID_TALKBACK: i32 = 2;
const ID_HOT_RECORD: i32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    ToggleCleanFeed,
    ToggleTalkback,
    TalkbackPttChanged(bool),
    ToggleHotRecord,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HotkeyStatus {
    pub clean_feed_active: bool,
    pub clean_feed_error: Option<String>,
    pub talkback_active: bool,
    pub talkback_error: Option<String>,
    pub hot_record_active: bool,
    pub hot_record_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DesiredHotkeys {
    clean_feed: Option<HotkeyBinding>,
    talkback: Option<HotkeyBinding>,
    talkback_ptt: bool,
    hot_record: Option<HotkeyBinding>,
    suspended: bool,
}

pub struct GlobalHotkeyManager {
    desired: Arc<Mutex<DesiredHotkeys>>,
    revision: Arc<AtomicU64>,
    status: Arc<Mutex<HotkeyStatus>>,
    running: Arc<AtomicBool>,
    rx: mpsc::Receiver<HotkeyAction>,
    thread: Option<JoinHandle<()>>,
}

impl GlobalHotkeyManager {
    pub fn new(
        clean_feed: Option<HotkeyBinding>,
        talkback: Option<HotkeyBinding>,
        talkback_ptt: bool,
        hot_record: Option<HotkeyBinding>,
        wake_cb: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        let desired = Arc::new(Mutex::new(DesiredHotkeys {
            clean_feed,
            talkback,
            talkback_ptt,
            hot_record,
            suspended: false,
        }));
        let revision = Arc::new(AtomicU64::new(1));
        let status = Arc::new(Mutex::new(HotkeyStatus::default()));
        let running = Arc::new(AtomicBool::new(true));
        let (tx, rx) = mpsc::channel();

        let desired_c = Arc::clone(&desired);
        let rev_c = Arc::clone(&revision);
        let status_c = Arc::clone(&status);
        let running_c = Arc::clone(&running);

        let thread = std::thread::Builder::new()
            .name("win-global-hotkeys".into())
            .spawn(move || {
                hotkey_thread(desired_c, rev_c, status_c, running_c, tx, wake_cb);
            })
            .expect("spawn win-global-hotkeys thread");

        Self {
            desired,
            revision,
            status,
            running,
            rx,
            thread: Some(thread),
        }
    }

    pub fn update(
        &self,
        clean_feed: Option<HotkeyBinding>,
        talkback: Option<HotkeyBinding>,
        talkback_ptt: bool,
        hot_record: Option<HotkeyBinding>,
        suspended: bool,
    ) {
        let next = DesiredHotkeys {
            clean_feed,
            talkback,
            talkback_ptt,
            hot_record,
            suspended,
        };
        let mut g = self.desired.lock().unwrap();
        if *g != next {
            *g = next;
            self.revision.fetch_add(1, Ordering::Release);
        }
    }

    pub fn try_recv(&self) -> Option<HotkeyAction> {
        self.rx.try_recv().ok()
    }

    pub fn status(&self) -> HotkeyStatus {
        self.status.lock().unwrap().clone()
    }
}

impl Drop for GlobalHotkeyManager {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn binding_modifiers(b: &HotkeyBinding) -> HOT_KEY_MODIFIERS {
    let mut mods = MOD_NOREPEAT;
    if b.ctrl {
        mods |= MOD_CONTROL;
    }
    if b.alt {
        mods |= MOD_ALT;
    }
    if b.shift {
        mods |= MOD_SHIFT;
    }
    mods
}

fn is_vk_down(vk: i32) -> bool {
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

fn is_ptt_binding_pressed(b: &HotkeyBinding, vk: u32) -> bool {
    if !is_vk_down(vk as i32) {
        return false;
    }
    if b.ctrl && !is_vk_down(VK_CONTROL.0 as i32) {
        return false;
    }
    if b.alt && !is_vk_down(VK_MENU.0 as i32) {
        return false;
    }
    if b.shift && !is_vk_down(VK_SHIFT.0 as i32) {
        return false;
    }
    true
}

fn emit(
    tx: &mpsc::Sender<HotkeyAction>,
    wake_cb: &Option<Arc<dyn Fn() + Send + Sync>>,
    action: HotkeyAction,
) {
    let _ = tx.send(action);
    if let Some(ref cb) = wake_cb {
        cb();
    }
}

fn hotkey_thread(
    desired: Arc<Mutex<DesiredHotkeys>>,
    revision: Arc<AtomicU64>,
    status: Arc<Mutex<HotkeyStatus>>,
    running: Arc<AtomicBool>,
    tx: mpsc::Sender<HotkeyAction>,
    wake_cb: Option<Arc<dyn Fn() + Send + Sync>>,
) {
    let mut applied_rev = 0u64;
    let mut cf_registered = false;
    let mut tb_registered = false;
    let mut hr_registered = false;
    let mut active_ptt: Option<(HotkeyBinding, u32)> = None;
    let mut ptt_was_down = false;

    while running.load(Ordering::Acquire) {
        let cur_rev = revision.load(Ordering::Acquire);
        if cur_rev != applied_rev {
            applied_rev = cur_rev;
            let cfg = desired.lock().unwrap().clone();

            unsafe {
                if cf_registered {
                    let _ = UnregisterHotKey(HWND::default(), ID_CLEAN_FEED);
                    cf_registered = false;
                }
                if tb_registered {
                    let _ = UnregisterHotKey(HWND::default(), ID_TALKBACK);
                    tb_registered = false;
                }
                if hr_registered {
                    let _ = UnregisterHotKey(HWND::default(), ID_HOT_RECORD);
                    hr_registered = false;
                }
            }

            let mut next_status = HotkeyStatus::default();
            let mut next_ptt: Option<(HotkeyBinding, u32)> = None;

            if !cfg.suspended {
                if let Some(ref cf) = cfg.clean_feed {
                    match cf.to_win32_vk() {
                        Some(vk) => {
                            let res = unsafe {
                                RegisterHotKey(
                                    HWND::default(),
                                    ID_CLEAN_FEED,
                                    binding_modifiers(cf),
                                    vk,
                                )
                            };
                            match res {
                                Ok(()) => {
                                    cf_registered = true;
                                    next_status.clean_feed_active = true;
                                    info!(
                                        "Registered global Clean Feed hotkey: {}",
                                        cf.display_label()
                                    );
                                }
                                Err(e) => {
                                    let msg = format!(
                                        "{} in use or blocked ({})",
                                        cf.display_label(),
                                        e.message()
                                    );
                                    warn!("Failed to register Clean Feed hotkey: {msg}");
                                    next_status.clean_feed_error = Some(msg);
                                }
                            }
                        }
                        None => {
                            next_status.clean_feed_error =
                                Some(format!("Unsupported key: {}", cf.key));
                        }
                    }
                }

                if let Some(ref tb) = cfg.talkback {
                    match tb.to_win32_vk() {
                        Some(vk) => {
                            if cfg.talkback_ptt {
                                // Use GetAsyncKeyState polling in PTT mode so key-down & key-up both fire globally.
                                next_ptt = Some((tb.clone(), vk));
                                next_status.talkback_active = true;
                                info!(
                                    "Enabled global Talkback PTT hotkey: {}",
                                    tb.display_label()
                                );
                            } else {
                                let res = unsafe {
                                    RegisterHotKey(
                                        HWND::default(),
                                        ID_TALKBACK,
                                        binding_modifiers(tb),
                                        vk,
                                    )
                                };
                                match res {
                                    Ok(()) => {
                                        tb_registered = true;
                                        next_status.talkback_active = true;
                                        info!(
                                            "Registered global Talkback hotkey: {}",
                                            tb.display_label()
                                        );
                                    }
                                    Err(e) => {
                                        let msg = format!(
                                            "{} in use or blocked ({})",
                                            tb.display_label(),
                                            e.message()
                                        );
                                        warn!("Failed to register Talkback hotkey: {msg}");
                                        next_status.talkback_error = Some(msg);
                                    }
                                }
                            }
                        }
                        None => {
                            next_status.talkback_error =
                                Some(format!("Unsupported key: {}", tb.key));
                        }
                    }
                }

                if let Some(ref hr) = cfg.hot_record {
                    match hr.to_win32_vk() {
                        Some(vk) => {
                            let res = unsafe {
                                RegisterHotKey(
                                    HWND::default(),
                                    ID_HOT_RECORD,
                                    binding_modifiers(hr),
                                    vk,
                                )
                            };
                            match res {
                                Ok(()) => {
                                    hr_registered = true;
                                    next_status.hot_record_active = true;
                                    info!(
                                        "Registered global Hot Record hotkey: {}",
                                        hr.display_label()
                                    );
                                }
                                Err(e) => {
                                    let msg = format!(
                                        "{} in use or blocked ({})",
                                        hr.display_label(),
                                        e.message()
                                    );
                                    warn!("Failed to register Hot Record hotkey: {msg}");
                                    next_status.hot_record_error = Some(msg);
                                }
                            }
                        }
                        None => {
                            next_status.hot_record_error =
                                Some(format!("Unsupported key: {}", hr.key));
                        }
                    }
                }
            }

            if ptt_was_down && next_ptt.is_none() {
                ptt_was_down = false;
                emit(&tx, &wake_cb, HotkeyAction::TalkbackPttChanged(false));
            }
            active_ptt = next_ptt;
            *status.lock().unwrap() = next_status;
        }

        // Drain queued WM_HOTKEY thread messages
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_HOTKEY {
                    match msg.wParam.0 as i32 {
                        ID_CLEAN_FEED => emit(&tx, &wake_cb, HotkeyAction::ToggleCleanFeed),
                        ID_TALKBACK => emit(&tx, &wake_cb, HotkeyAction::ToggleTalkback),
                        ID_HOT_RECORD => emit(&tx, &wake_cb, HotkeyAction::ToggleHotRecord),
                        _ => {}
                    }
                }
            }
        }

        // Poll PTT key state when enabled
        if let Some((ref binding, vk)) = active_ptt {
            let is_down = is_ptt_binding_pressed(binding, vk);
            if is_down != ptt_was_down {
                ptt_was_down = is_down;
                emit(&tx, &wake_cb, HotkeyAction::TalkbackPttChanged(is_down));
            }
        }

        std::thread::sleep(Duration::from_millis(12));
    }

    if ptt_was_down {
        emit(&tx, &wake_cb, HotkeyAction::TalkbackPttChanged(false));
    }
    unsafe {
        if cf_registered {
            let _ = UnregisterHotKey(HWND::default(), ID_CLEAN_FEED);
        }
        if tb_registered {
            let _ = UnregisterHotKey(HWND::default(), ID_TALKBACK);
        }
        if hr_registered {
            let _ = UnregisterHotKey(HWND::default(), ID_HOT_RECORD);
        }
    }
}
