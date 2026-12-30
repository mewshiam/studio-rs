// Windows C23 window enumeration & capture via PrintWindow(PW_RENDERFULLCONTENT).
#ifdef _WIN32

#include "studio_win_internal.h"

#ifndef PW_RENDERFULLCONTENT
#define PW_RENDERFULLCONTENT 0x00000002
#endif

typedef struct {
    SwStrBuf sb;
    int count;
} WinEnumCtx;

static BOOL CALLBACK enum_windows_cb(HWND hwnd, LPARAM lp) {
    if (!IsWindowVisible(hwnd) || IsIconic(hwnd)) return TRUE;
    int len = GetWindowTextLengthW(hwnd);
    if (len <= 0) return TRUE;
    RECT rc = {0};
    if (!GetWindowRect(hwnd, &rc)) return TRUE;
    int w = rc.right - rc.left;
    int h = rc.bottom - rc.top;
    if (w < 64 || h < 64) return TRUE;

    wchar_t *wtitle = (wchar_t *)calloc((size_t)len + 1u, sizeof(wchar_t));
    if (!wtitle) return TRUE;
    int copied = GetWindowTextW(hwnd, wtitle, len + 1);
    if (copied <= 0) { free(wtitle); return TRUE; }
    if (wcscmp(wtitle, L"Program Manager") == 0 || wcscmp(wtitle, L"Windows Input Experience") == 0) {
        free(wtitle);
        return TRUE;
    }

    uint8_t utf8[1024];
    size_t ulen = sw_wide_to_utf8(wtitle, utf8, sizeof(utf8) - 1);
    utf8[ulen] = '\0';
    free(wtitle);

    WinEnumCtx *ctx = (WinEnumCtx *)(uintptr_t)lp;
    if (ctx->count > 0) sw_sb_append_str(&ctx->sb, ",");
    sw_sb_append_fmt(&ctx->sb, "{\"hwnd\":%lld,\"title\":", (long long)(intptr_t)hwnd);
    sw_sb_append_json_str(&ctx->sb, (const char *)utf8);
    sw_sb_append_fmt(&ctx->sb, ",\"width\":%d,\"height\":%d}", w, h);
    ctx->count++;
    return TRUE;
}

size_t studio_win_wincap_list_json(uint8_t *out, size_t cap) {
    WinEnumCtx ctx;
    sw_sb_init(&ctx.sb, 512);
    ctx.count = 0;
    sw_sb_append_str(&ctx.sb, "[");
    EnumWindows(enum_windows_cb, (LPARAM)(uintptr_t)&ctx);
    sw_sb_append_str(&ctx.sb, "]");
    return sw_sb_finish_copy(&ctx.sb, out, cap);
}

size_t studio_win_wincap_capture_rgba(int64_t hwnd_raw, uint32_t max_w, uint32_t max_h, uint8_t *out, size_t cap, uint32_t *out_w, uint32_t *out_h) {
    if (out_w) *out_w = 0;
    if (out_h) *out_h = 0;
    if (!out || cap == 0) return 0;

    HWND hwnd = (HWND)(intptr_t)hwnd_raw;
    if (!IsWindow(hwnd) || IsIconic(hwnd)) return 0;
    RECT rc = {0};
    if (!GetWindowRect(hwnd, &rc)) return 0;
    int w = rc.right - rc.left;
    int h = rc.bottom - rc.top;
    if (w <= 0 || h <= 0 || w > 7680 || h > 4320) return 0;

    HDC screen_dc = GetDC(hwnd);
    if (!screen_dc) return 0;
    HDC mem_dc = CreateCompatibleDC(screen_dc);
    if (!mem_dc) { ReleaseDC(hwnd, screen_dc); return 0; }

    BITMAPINFO bmi = {0};
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h; // top-down
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    void *bits = NULL;
    HBITMAP bmp = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &bits, NULL, 0);
    if (!bmp || !bits) {
        if (bmp) DeleteObject(bmp);
        DeleteDC(mem_dc);
        ReleaseDC(hwnd, screen_dc);
        return 0;
    }

    HGDIOBJ old = SelectObject(mem_dc, bmp);
    BOOL ok = PrintWindow(hwnd, mem_dc, PW_RENDERFULLCONTENT);
    SelectObject(mem_dc, old);

    size_t written = 0;
    if (ok) {
        uint32_t dw = (uint32_t)w;
        uint32_t dh = (uint32_t)h;
        if (max_w > 0 && max_h > 0 && (dw > max_w || dh > max_h)) {
            double scale_x = (double)max_w / (double)dw;
            double scale_y = (double)max_h / (double)dh;
            double s = scale_x < scale_y ? scale_x : scale_y;
            dw = (uint32_t)((double)dw * s);
            dh = (uint32_t)((double)dh * s);
            if (dw < 1) dw = 1;
            if (dh < 1) dh = 1;
        }
        size_t full_bytes = (size_t)w * (size_t)h * 4u;
        size_t need = (size_t)dw * (size_t)dh * 4u;
        if (cap >= need) {
            if (dw == (uint32_t)w && dh == (uint32_t)h) {
                sw_bgra_to_rgba((const uint8_t *)bits, out, dw, dh);
            } else {
                uint8_t *tmp = (uint8_t *)malloc(full_bytes);
                if (tmp) {
                    sw_bgra_to_rgba((const uint8_t *)bits, tmp, (uint32_t)w, (uint32_t)h);
                    sw_rgba_downscale_bilinear(tmp, (uint32_t)w, (uint32_t)h, out, dw, dh);
                    free(tmp);
                } else {
                    need = 0;
                }
            }
            if (need > 0) {
                if (out_w) *out_w = dw;
                if (out_h) *out_h = dh;
                written = need;
            }
        }
    }

    DeleteObject(bmp);
    DeleteDC(mem_dc);
    ReleaseDC(hwnd, screen_dc);
    return written;
}

#endif // _WIN32
