// Windows C23 global hotkeys (RegisterHotKey + PTT hold poll) and Display 2 Cursor Shield
// (WH_MOUSE_LL + 16ms UIPI fallback clamp via SetCursorPos).
#ifdef _WIN32

#include "studio_win_internal.h"

#define ID_CLEAN_FEED 1
#define ID_TALKBACK   2
#define ID_HOT_RECORD 3

typedef struct {
    int left, top, right, bottom;
} SwRect;

static CRITICAL_SECTION g_hk_cs;
static CRITICAL_SECTION g_shield_cs;
static volatile LONG g_hooks_inited = 0;

// Hotkey desired config
static uint32_t g_cf_vk = 0, g_cf_mods = 0;
static uint32_t g_tb_vk = 0, g_tb_mods = 0, g_tb_ptt = 0;
static uint32_t g_hr_vk = 0, g_hr_mods = 0;
static uint32_t g_paused = 0;
static volatile LONG g_hk_rev = 1;
static volatile LONG g_cf_ok = 0, g_tb_ok = 0, g_hr_ok = 0;

// Ring queue of hotkey events
static uint32_t g_ev_q[64];
static uint32_t g_ev_head = 0, g_ev_tail = 0;

// Cursor shield state
static bool g_sh_enabled = false;
static bool g_sh_has_excluded = false;
static SwRect g_sh_excluded = {0};
static SwRect g_sh_allowed[16];
static size_t g_sh_allowed_count = 0;

static void push_hotkey_event(uint32_t code) {
    EnterCriticalSection(&g_hk_cs);
    uint32_t next = (g_ev_head + 1u) & 63u;
    if (next != g_ev_tail) {
        g_ev_q[g_ev_head] = code;
        g_ev_head = next;
    }
    LeaveCriticalSection(&g_hk_cs);
}

static bool clamp_point_outside(int x, int y, SwRect ex, const SwRect *allowed, size_t count, int *ox, int *oy) {
    if (count == 0) return false;
    if (x < ex.left || x >= ex.right || y < ex.top || y >= ex.bottom) return false;
    bool found = false;
    int64_t best_d2 = 0;
    int bx = x, by = y;
    for (size_t i = 0; i < count; i++) {
        SwRect r = allowed[i];
        if (r.right <= r.left || r.bottom <= r.top) continue;
        int cx = x < r.left ? r.left : (x > r.right - 1 ? r.right - 1 : x);
        int cy = y < r.top ? r.top : (y > r.bottom - 1 ? r.bottom - 1 : y);
        int64_t dx = (int64_t)(cx - x);
        int64_t dy = (int64_t)(cy - y);
        int64_t d2 = dx * dx + dy * dy;
        if (!found || d2 < best_d2) {
            found = true;
            best_d2 = d2;
            bx = cx;
            by = cy;
        }
    }
    if (!found) return false;
    *ox = bx;
    *oy = by;
    return true;
}

static LRESULT CALLBACK low_level_mouse_proc(int ncode, WPARAM wp, LPARAM lp) {
    if (ncode < 0) return CallNextHookEx(NULL, ncode, wp, lp);
    if (wp == WM_MOUSEMOVE || wp == WM_LBUTTONDOWN || wp == WM_RBUTTONDOWN || wp == WM_MBUTTONDOWN) {
        const MSLLHOOKSTRUCT *info = (const MSLLHOOKSTRUCT *)lp;
        if (info) {
            EnterCriticalSection(&g_shield_cs);
            bool en = g_sh_enabled && g_sh_has_excluded && g_sh_allowed_count > 0;
            SwRect ex = g_sh_excluded;
            SwRect allowed[16];
            size_t ac = g_sh_allowed_count;
            if (en) memcpy(allowed, g_sh_allowed, ac * sizeof(SwRect));
            LeaveCriticalSection(&g_shield_cs);
            if (en) {
                int cx = 0, cy = 0;
                if (clamp_point_outside(info->pt.x, info->pt.y, ex, allowed, ac, &cx, &cy)) {
                    SetCursorPos(cx, cy);
                    return 1;
                }
            }
        }
    }
    return CallNextHookEx(NULL, ncode, wp, lp);
}

static bool is_vk_down(int vk) {
    return ((uint16_t)GetAsyncKeyState(vk) & 0x8000u) != 0;
}

static bool is_ptt_pressed(uint32_t vk, uint32_t mods) {
    if (vk == 0) return false;
    if (!is_vk_down((int)vk)) return false;
    if ((mods & MOD_CONTROL) && !is_vk_down(VK_CONTROL)) return false;
    if ((mods & MOD_ALT) && !is_vk_down(VK_MENU)) return false;
    if ((mods & MOD_SHIFT) && !is_vk_down(VK_SHIFT)) return false;
    return true;
}

static DWORD WINAPI hotkey_thread_proc(LPVOID param) {
    (void)param;
    HHOOK mouse_hook = SetWindowsHookExW(WH_MOUSE_LL, low_level_mouse_proc, NULL, 0);
    LONG applied_rev = 0;
    uint32_t tb_vk = 0, tb_mods = 0, tb_ptt = 0, paused = 0;
    bool ptt_was_down = false;

    for (;;) {
        LONG cur_rev = InterlockedCompareExchange(&g_hk_rev, 0, 0);
        if (cur_rev != applied_rev) {
            UnregisterHotKey(NULL, ID_CLEAN_FEED);
            UnregisterHotKey(NULL, ID_TALKBACK);
            UnregisterHotKey(NULL, ID_HOT_RECORD);

            EnterCriticalSection(&g_hk_cs);
            uint32_t cf_vk = g_cf_vk, cf_mods = g_cf_mods;
            tb_vk = g_tb_vk; tb_mods = g_tb_mods; tb_ptt = g_tb_ptt;
            uint32_t hr_vk = g_hr_vk, hr_mods = g_hr_mods;
            paused = g_paused;
            LeaveCriticalSection(&g_hk_cs);

            LONG cf_ok = 0, tb_ok = 0, hr_ok = 0;
            if (!paused) {
                if (cf_vk != 0) cf_ok = RegisterHotKey(NULL, ID_CLEAN_FEED, (UINT)(cf_mods | MOD_NOREPEAT), (UINT)cf_vk) ? 1 : 0;
                if (tb_vk != 0) {
                    if (tb_ptt) {
                        tb_ok = 1; // PTT polled directly
                    } else {
                        tb_ok = RegisterHotKey(NULL, ID_TALKBACK, (UINT)(tb_mods | MOD_NOREPEAT), (UINT)tb_vk) ? 1 : 0;
                    }
                }
                if (hr_vk != 0) hr_ok = RegisterHotKey(NULL, ID_HOT_RECORD, (UINT)(hr_mods | MOD_NOREPEAT), (UINT)hr_vk) ? 1 : 0;
            }
            if (ptt_was_down && (!tb_ptt || paused)) {
                ptt_was_down = false;
                push_hotkey_event(4u);
            }
            InterlockedExchange(&g_cf_ok, cf_ok);
            InterlockedExchange(&g_tb_ok, tb_ok);
            InterlockedExchange(&g_hr_ok, hr_ok);
            applied_rev = cur_rev;
        }

        // Pump hook & hotkey messages with 16ms timeout for PTT polling & UIPI fallback.
        MsgWaitForMultipleObjects(0, NULL, FALSE, 16, QS_ALLINPUT);
        MSG msg;
        while (PeekMessageW(&msg, NULL, 0, 0, PM_REMOVE)) {
            if (msg.message == WM_HOTKEY) {
                if (msg.wParam == ID_CLEAN_FEED) push_hotkey_event(1u);
                else if (msg.wParam == ID_TALKBACK) push_hotkey_event(2u);
                else if (msg.wParam == ID_HOT_RECORD) push_hotkey_event(5u);
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // PTT hold polling
        if (!paused && tb_ptt && tb_vk != 0) {
            bool down = is_ptt_pressed(tb_vk, tb_mods);
            if (down != ptt_was_down) {
                ptt_was_down = down;
                push_hotkey_event(down ? 3u : 4u);
            }
        }

        // UIPI fallback cursor clamp
        EnterCriticalSection(&g_shield_cs);
        bool en = g_sh_enabled && g_sh_has_excluded && g_sh_allowed_count > 0;
        SwRect ex = g_sh_excluded;
        SwRect allowed[16];
        size_t ac = g_sh_allowed_count;
        if (en) memcpy(allowed, g_sh_allowed, ac * sizeof(SwRect));
        LeaveCriticalSection(&g_shield_cs);
        if (en) {
            POINT pt;
            if (GetCursorPos(&pt)) {
                int cx = 0, cy = 0;
                if (clamp_point_outside(pt.x, pt.y, ex, allowed, ac, &cx, &cy)) {
                    SetCursorPos(cx, cy);
                }
            }
        }
    }
    if (mouse_hook) UnhookWindowsHookEx(mouse_hook);
    return 0;
}

void sw_hooks_init(void) {
    if (InterlockedCompareExchange(&g_hooks_inited, 1, 0) == 0) {
        InitializeCriticalSection(&g_hk_cs);
        InitializeCriticalSection(&g_shield_cs);
        HANDLE th = CreateThread(NULL, 0, hotkey_thread_proc, NULL, 0, NULL);
        if (th) CloseHandle(th);
    }
}

void studio_win_hotkeys_update(
    uint32_t cf_vk, uint32_t cf_mods,
    uint32_t tb_vk, uint32_t tb_mods, uint32_t tb_ptt,
    uint32_t hr_vk, uint32_t hr_mods,
    uint32_t paused
) {
    sw_hooks_init();
    EnterCriticalSection(&g_hk_cs);
    bool changed = (g_cf_vk != cf_vk || g_cf_mods != cf_mods ||
                    g_tb_vk != tb_vk || g_tb_mods != tb_mods || g_tb_ptt != tb_ptt ||
                    g_hr_vk != hr_vk || g_hr_mods != hr_mods || g_paused != paused);
    g_cf_vk = cf_vk; g_cf_mods = cf_mods;
    g_tb_vk = tb_vk; g_tb_mods = tb_mods; g_tb_ptt = tb_ptt;
    g_hr_vk = hr_vk; g_hr_mods = hr_mods;
    g_paused = paused;
    LeaveCriticalSection(&g_hk_cs);
    if (changed) InterlockedIncrement(&g_hk_rev);
}

uint32_t studio_win_hotkeys_poll(void) {
    sw_hooks_init();
    uint32_t code = 0u;
    EnterCriticalSection(&g_hk_cs);
    if (g_ev_tail != g_ev_head) {
        code = g_ev_q[g_ev_tail];
        g_ev_tail = (g_ev_tail + 1u) & 63u;
    }
    LeaveCriticalSection(&g_hk_cs);
    return code;
}

void studio_win_hotkeys_status(uint32_t *out_cf_ok, uint32_t *out_tb_ok, uint32_t *out_hr_ok) {
    if (out_cf_ok) *out_cf_ok = (uint32_t)InterlockedCompareExchange(&g_cf_ok, 0, 0);
    if (out_tb_ok) *out_tb_ok = (uint32_t)InterlockedCompareExchange(&g_tb_ok, 0, 0);
    if (out_hr_ok) *out_hr_ok = (uint32_t)InterlockedCompareExchange(&g_hr_ok, 0, 0);
}

void studio_win_cursor_shield_update(
    uint32_t enabled,
    int32_t ex_l, int32_t ex_t, int32_t ex_r, int32_t ex_b,
    uint32_t has_excluded,
    const int32_t *allowed_rects, size_t allowed_count
) {
    sw_hooks_init();
    EnterCriticalSection(&g_shield_cs);
    g_sh_enabled = enabled != 0;
    g_sh_has_excluded = has_excluded != 0;
    g_sh_excluded.left = ex_l;
    g_sh_excluded.top = ex_t;
    g_sh_excluded.right = ex_r;
    g_sh_excluded.bottom = ex_b;
    // allowed_rects holds 4 int32_t values per rect (or allowed_count = number of int32_t entries / 4).
    // Note: Blood passes allowed_rects as [i32] where length is 4 * N rectangles.
    size_t n_rects = allowed_count / 4u;
    if (n_rects > 16) n_rects = 16;
    g_sh_allowed_count = 0;
    if (allowed_rects) {
        for (size_t i = 0; i < n_rects; i++) {
            g_sh_allowed[i].left = allowed_rects[i * 4 + 0];
            g_sh_allowed[i].top = allowed_rects[i * 4 + 1];
            g_sh_allowed[i].right = allowed_rects[i * 4 + 2];
            g_sh_allowed[i].bottom = allowed_rects[i * 4 + 3];
            g_sh_allowed_count++;
        }
    }
    LeaveCriticalSection(&g_shield_cs);
}

#endif // _WIN32
