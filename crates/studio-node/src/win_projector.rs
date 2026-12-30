use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetCursorPos, GetWindowLongPtrW, MsgWaitForMultipleObjects, PeekMessageW,
    PostThreadMessageW, SetCursorPos, SetWindowLongPtrW, SetWindowPos, SetWindowsHookExW,
    UnhookWindowsHookEx, GWL_EXSTYLE, HHOOK, HWND_NOTOPMOST, HWND_TOPMOST, MSG, MSLLHOOKSTRUCT,
    PM_NOREMOVE, PM_REMOVE, QS_ALLINPUT, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    WH_MOUSE_LL, WM_APP, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_RBUTTONDOWN,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};
use winit::window::Window;

pub fn get_hwnd(window: &Window) -> Option<HWND> {
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => {
            Some(HWND(h.hwnd.get() as *mut std::ffi::c_void))
        }
        _ => None,
    }
}

/// Applies clean projector window styles: hidden from taskbar/Alt+Tab, no focus steal,
/// optional topmost z-order.
pub fn apply_projector_styles(window: &Window, topmost: bool) {
    let Some(hwnd) = get_hwnd(window) else {
        return;
    };
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let new_ex = ex | (WS_EX_TOOLWINDOW.0 as isize) | (WS_EX_NOACTIVATE.0 as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex);

        let insert_after = if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
        let _ = SetWindowPos(
            hwnd,
            insert_after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

pub fn set_keep_awake(active: bool) {
    unsafe {
        if active {
            let _ = SetThreadExecutionState(
                ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED,
            );
        } else {
            let _ = SetThreadExecutionState(ES_CONTINUOUS);
        }
    }
}

/// Returns `Some((cx, cy))` clamped to the nearest allowed monitor when `pt` falls inside
/// `excluded` (`(left, top, right, bottom)`), or `None` if `allowed` is empty or `pt` is already safe.
pub fn clamp_point_outside_monitor(
    pt: (i32, i32),
    excluded: (i32, i32, i32, i32),
    allowed: &[(i32, i32, i32, i32)],
) -> Option<(i32, i32)> {
    if allowed.is_empty() {
        return None;
    }
    let (x, y) = pt;
    let (el, et, er, eb) = excluded;
    if x < el || x >= er || y < et || y >= eb {
        return None;
    }

    let mut best: Option<((i32, i32), i64)> = None;
    for &(l, t, r, b) in allowed {
        if r <= l || b <= t {
            continue;
        }
        let cx = x.clamp(l, r - 1);
        let cy = y.clamp(t, b - 1);
        let dx = (cx - x) as i64;
        let dy = (cy - y) as i64;
        let dist2 = dx * dx + dy * dy;
        match best {
            None => best = Some(((cx, cy), dist2)),
            Some((_, best_d)) if dist2 < best_d => best = Some(((cx, cy), dist2)),
            _ => {}
        }
    }
    best.map(|(p, _)| p)
}

#[derive(Default)]
struct ShieldState {
    enabled: bool,
    excluded: Option<(i32, i32, i32, i32)>,
    allowed: Vec<(i32, i32, i32, i32)>,
}

fn shield_state() -> &'static Mutex<ShieldState> {
    static STATE: OnceLock<Mutex<ShieldState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(ShieldState::default()))
}

unsafe extern "system" fn low_level_mouse_proc(
    ncode: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if ncode < 0 {
        return CallNextHookEx(HHOOK::default(), ncode, wparam, lparam);
    }
    let msg = wparam.0 as u32;
    if matches!(
        msg,
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN
    ) && lparam.0 != 0
    {
        let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let clamped = if let Ok(st) = shield_state().try_lock() {
            if st.enabled {
                st.excluded.and_then(|ex| {
                    clamp_point_outside_monitor((info.pt.x, info.pt.y), ex, &st.allowed)
                })
            } else {
                None
            }
        } else {
            None
        };
        if let Some((cx, cy)) = clamped {
            let _ = SetCursorPos(cx, cy);
            return LRESULT(1);
        }
    }
    CallNextHookEx(HHOOK::default(), ncode, wparam, lparam)
}

/// System-wide low-level mouse shield that keeps System 2's cursor off the Display 2 projector
/// monitor even when the user switches focus to other apps. Only installs `WH_MOUSE_LL` while enabled.
pub struct Display2CursorShield {
    running: Arc<AtomicBool>,
    thread_id: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

impl Default for Display2CursorShield {
    fn default() -> Self {
        Self::new()
    }
}

impl Display2CursorShield {
    pub fn new() -> Self {
        let running = Arc::new(AtomicBool::new(true));
        let thread_id = Arc::new(AtomicU32::new(0));
        let running_c = Arc::clone(&running);
        let tid_c = Arc::clone(&thread_id);

        let thread = std::thread::Builder::new()
            .name("display2-cursor-shield".into())
            .spawn(move || {
                unsafe {
                    // Ensure thread message queue exists before publishing thread ID.
                    let mut msg = MSG::default();
                    let _ = PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_NOREMOVE);
                    tid_c.store(GetCurrentThreadId(), Ordering::Release);
                }
                let mut hook: Option<HHOOK> = None;

                while running_c.load(Ordering::Acquire) {
                    let (want_active, excluded, allowed) = {
                        let st = shield_state().lock().unwrap();
                        (
                            st.enabled && st.excluded.is_some() && !st.allowed.is_empty(),
                            st.excluded,
                            st.allowed.clone(),
                        )
                    };

                    if want_active && hook.is_none() {
                        unsafe {
                            if let Ok(h) = SetWindowsHookExW(
                                WH_MOUSE_LL,
                                Some(low_level_mouse_proc),
                                HINSTANCE::default(),
                                0,
                            ) {
                                hook = Some(h);
                            }
                        }
                    } else if !want_active {
                        if let Some(h) = hook.take() {
                            unsafe {
                                let _ = UnhookWindowsHookEx(h);
                            }
                        }
                    }

                    // 16ms UIPI fallback in case an elevated window drops hook delivery.
                    if want_active {
                        if let Some(ex) = excluded {
                            let mut pt = POINT::default();
                            unsafe {
                                if GetCursorPos(&mut pt).is_ok() {
                                    if let Some((cx, cy)) =
                                        clamp_point_outside_monitor((pt.x, pt.y), ex, &allowed)
                                    {
                                        let _ = SetCursorPos(cx, cy);
                                    }
                                }
                            }
                        }
                    }

                    unsafe {
                        let _ = MsgWaitForMultipleObjects(None, false, 16, QS_ALLINPUT);
                        let mut msg = MSG::default();
                        while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {}
                    }
                }

                if let Some(h) = hook.take() {
                    unsafe {
                        let _ = UnhookWindowsHookEx(h);
                    }
                }
            })
            .expect("spawn display2-cursor-shield thread");

        Self {
            running,
            thread_id,
            thread: Some(thread),
        }
    }

    pub fn update(
        &self,
        enabled: bool,
        excluded: Option<(i32, i32, i32, i32)>,
        allowed: Vec<(i32, i32, i32, i32)>,
    ) {
        let should_warp = {
            let mut st = shield_state().lock().unwrap();
            let active = enabled && excluded.is_some() && !allowed.is_empty();
            st.enabled = enabled;
            st.excluded = excluded;
            st.allowed = allowed.clone();
            if active {
                excluded
            } else {
                None
            }
        };

        if let Some(ex) = should_warp {
            unsafe {
                let mut pt = POINT::default();
                if GetCursorPos(&mut pt).is_ok() {
                    if let Some((cx, cy)) = clamp_point_outside_monitor((pt.x, pt.y), ex, &allowed)
                    {
                        let _ = SetCursorPos(cx, cy);
                    }
                }
            }
        }

        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_APP, WPARAM(0), LPARAM(0));
            }
        }
    }
}

impl Drop for Display2CursorShield {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
        {
            let mut st = shield_state().lock().unwrap();
            st.enabled = false;
        }
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_APP, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::clamp_point_outside_monitor;

    #[test]
    fn clamp_outside_monitor_handles_all_sides_and_multi_monitor() {
        let primary = (0, 0, 1920, 1080);

        // Display 2 to the right of primary
        let d2_right = (1920, 0, 3840, 1080);
        assert_eq!(
            clamp_point_outside_monitor((1950, 400), d2_right, &[primary]),
            Some((1919, 400))
        );
        assert_eq!(
            clamp_point_outside_monitor((1919, 400), d2_right, &[primary]),
            None
        );

        // Display 2 to the left of primary
        let d2_left = (-1920, 0, 0, 1080);
        assert_eq!(
            clamp_point_outside_monitor((-50, 300), d2_left, &[primary]),
            Some((0, 300))
        );

        // Display 2 above primary
        let d2_top = (0, -1080, 1920, 0);
        assert_eq!(
            clamp_point_outside_monitor((500, -12), d2_top, &[primary]),
            Some((500, 0))
        );

        // Display 2 below primary
        let d2_bottom = (0, 1080, 1920, 2160);
        assert_eq!(
            clamp_point_outside_monitor((500, 1100), d2_bottom, &[primary]),
            Some((500, 1079))
        );

        // 3 monitors: pick nearest allowed monitor (m3 on right of d2)
        let m3 = (3840, 0, 5760, 1080);
        assert_eq!(
            clamp_point_outside_monitor((3800, 250), d2_right, &[primary, m3]),
            Some((3840, 250))
        );

        // 1 monitor (no allowed monitors) -> safe no-op
        assert_eq!(
            clamp_point_outside_monitor((500, 500), primary, &[]),
            None
        );
    }
}

/// Returns local IPv4 addresses (excluding loopback) for display in the control panel.
pub fn detect_local_ips() -> Vec<String> {
    let mut ips = Vec::new();
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                let ip = addr.ip().to_string();
                if ip != "127.0.0.1" && ip != "0.0.0.0" {
                    ips.push(ip);
                }
            }
        }
    }
    if ips.is_empty() {
        ips.push("127.0.0.1".to_string());
    }
    ips
}
