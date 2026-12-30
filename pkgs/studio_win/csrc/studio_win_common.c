// Windows C23 common helpers: COM, UTF-8/UTF-16, JSON helpers, IP discovery,
// power management, shell/process launch, updater swap, clipboard, WinHTTP (proxy-aware).
#ifdef _WIN32

#include "studio_win_internal.h"

#include <commdlg.h>
#include <iphlpapi.h>
#include <shellapi.h>
#include <shlobj.h>
#include <shlwapi.h>
#include <winhttp.h>
#include <objbase.h>
#include <stdarg.h>

static volatile LONG g_initialized = 0;
static volatile LONG g_dl_progress_bits = 0;

static void set_dl_progress(float p) {
    if (p < 0.0f) p = 0.0f;
    if (p > 1.0f) p = 1.0f;
    LONG bits = 0;
    memcpy(&bits, &p, sizeof(bits));
    InterlockedExchange(&g_dl_progress_bits, bits);
}

float studio_win_download_progress(void) {
    LONG bits = InterlockedCompareExchange(&g_dl_progress_bits, 0, 0);
    float p = 0.0f;
    memcpy(&p, &bits, sizeof(p));
    return p;
}

uint64_t sw_now_ms(void) {
    return (uint64_t)GetTickCount64();
}

void sw_format_timestamp(wchar_t *out, size_t cap) {
    SYSTEMTIME st;
    GetLocalTime(&st);
    _snwprintf_s(out, cap, _TRUNCATE, L"%04u%02u%02u_%02u%02u%02u",
                 st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond);
}

int sw_utf8_to_wide(const uint8_t *src, size_t len, wchar_t *dst, int dst_cap) {
    if (!dst || dst_cap <= 0) return 0;
    dst[0] = L'\0';
    if (!src || len == 0) return 0;
    int n = MultiByteToWideChar(CP_UTF8, 0, (const char *)src, (int)len, dst, dst_cap - 1);
    if (n <= 0) {
        dst[0] = L'\0';
        return 0;
    }
    dst[n] = L'\0';
    return n;
}

wchar_t *sw_utf8_to_wide_alloc(const uint8_t *src, size_t len) {
    if (!src || len == 0) {
        wchar_t *empty = (wchar_t *)calloc(1, sizeof(wchar_t));
        return empty;
    }
    int needed = MultiByteToWideChar(CP_UTF8, 0, (const char *)src, (int)len, NULL, 0);
    if (needed <= 0) {
        return (wchar_t *)calloc(1, sizeof(wchar_t));
    }
    wchar_t *buf = (wchar_t *)calloc((size_t)needed + 1u, sizeof(wchar_t));
    if (!buf) return NULL;
    MultiByteToWideChar(CP_UTF8, 0, (const char *)src, (int)len, buf, needed);
    buf[needed] = L'\0';
    return buf;
}

size_t sw_wide_to_utf8(const wchar_t *src, uint8_t *dst, size_t dst_cap) {
    if (!src || !dst || dst_cap == 0) return 0;
    int wlen = (int)wcslen(src);
    if (wlen == 0) return 0;
    int n = WideCharToMultiByte(CP_UTF8, 0, src, wlen, (char *)dst, (int)dst_cap, NULL, NULL);
    return n > 0 ? (size_t)n : 0;
}

size_t sw_copy_cstr(const char *src, uint8_t *out, size_t cap) {
    if (!src || !out || cap == 0) return 0;
    size_t n = strlen(src);
    if (n > cap) n = cap;
    memcpy(out, src, n);
    return n;
}

void sw_ensure_dir_wide(const wchar_t *dir) {
    if (!dir || dir[0] == L'\0') return;
    wchar_t full[MAX_PATH * 2];
    if (!GetFullPathNameW(dir, (DWORD)(MAX_PATH * 2), full, NULL)) {
        wcsncpy_s(full, MAX_PATH * 2, dir, _TRUNCATE);
    }
    SHCreateDirectoryExW(NULL, full, NULL);
}

// ---- Dynamic string builder ----
void sw_sb_init(SwStrBuf *sb, size_t initial_cap) {
    if (initial_cap < 64) initial_cap = 64;
    sb->buf = (char *)malloc(initial_cap);
    sb->len = 0;
    sb->cap = sb->buf ? initial_cap : 0;
    if (sb->buf) sb->buf[0] = '\0';
}

void sw_sb_free(SwStrBuf *sb) {
    free(sb->buf);
    sb->buf = NULL;
    sb->len = 0;
    sb->cap = 0;
}

static void sw_sb_reserve(SwStrBuf *sb, size_t add) {
    if (sb->len + add + 1 <= sb->cap) return;
    size_t next = sb->cap ? sb->cap * 2 : 128;
    while (next < sb->len + add + 1) next *= 2;
    char *p = (char *)realloc(sb->buf, next);
    if (!p) return;
    sb->buf = p;
    sb->cap = next;
}

void sw_sb_append_len(SwStrBuf *sb, const char *s, size_t n) {
    if (!s || n == 0) return;
    sw_sb_reserve(sb, n);
    if (sb->len + n + 1 > sb->cap) return;
    memcpy(sb->buf + sb->len, s, n);
    sb->len += n;
    sb->buf[sb->len] = '\0';
}

void sw_sb_append_str(SwStrBuf *sb, const char *s) {
    if (!s) return;
    sw_sb_append_len(sb, s, strlen(s));
}

void sw_sb_append_json_str(SwStrBuf *sb, const char *s) {
    sw_sb_append_str(sb, "\"");
    if (s) {
        for (const unsigned char *p = (const unsigned char *)s; *p; p++) {
            unsigned char c = *p;
            switch (c) {
                case '"':  sw_sb_append_str(sb, "\\\""); break;
                case '\\': sw_sb_append_str(sb, "\\\\"); break;
                case '\b': sw_sb_append_str(sb, "\\b"); break;
                case '\f': sw_sb_append_str(sb, "\\f"); break;
                case '\n': sw_sb_append_str(sb, "\\n"); break;
                case '\r': sw_sb_append_str(sb, "\\r"); break;
                case '\t': sw_sb_append_str(sb, "\\t"); break;
                default:
                    if (c < 0x20) {
                        char esc[8];
                        snprintf(esc, sizeof(esc), "\\u%04x", c);
                        sw_sb_append_str(sb, esc);
                    } else {
                        sw_sb_append_len(sb, (const char *)p, 1);
                    }
                    break;
            }
        }
    }
    sw_sb_append_str(sb, "\"");
}

void sw_sb_append_fmt(SwStrBuf *sb, const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    va_list ap2;
    va_copy(ap2, ap);
    int needed = vsnprintf(NULL, 0, fmt, ap);
    va_end(ap);
    if (needed > 0) {
        sw_sb_reserve(sb, (size_t)needed);
        if (sb->len + (size_t)needed + 1 <= sb->cap) {
            vsnprintf(sb->buf + sb->len, (size_t)needed + 1, fmt, ap2);
            sb->len += (size_t)needed;
        }
    }
    va_end(ap2);
}

size_t sw_sb_finish_copy(SwStrBuf *sb, uint8_t *out, size_t cap) {
    size_t n = 0;
    if (out && cap > 0 && sb->buf && sb->len > 0) {
        n = sb->len < cap ? sb->len : cap;
        memcpy(out, sb->buf, n);
    }
    sw_sb_free(sb);
    return n;
}

// ---- Minimal JSON field extraction ----
static void skip_ws(const char **p, const char *end) {
    while (*p < end && (**p == ' ' || **p == '\t' || **p == '\r' || **p == '\n')) (*p)++;
}

static void skip_json_value(const char **p, const char *end) {
    skip_ws(p, end);
    if (*p >= end) return;
    char c = **p;
    if (c == '"') {
        (*p)++;
        while (*p < end) {
            if (**p == '\\' && *p + 1 < end) { (*p) += 2; continue; }
            if (**p == '"') { (*p)++; break; }
            (*p)++;
        }
    } else if (c == '{' || c == '[') {
        char open = c, close = (c == '{') ? '}' : ']';
        int depth = 1;
        (*p)++;
        while (*p < end && depth > 0) {
            if (**p == '"') {
                (*p)++;
                while (*p < end) {
                    if (**p == '\\' && *p + 1 < end) { (*p) += 2; continue; }
                    if (**p == '"') { (*p)++; break; }
                    (*p)++;
                }
            } else {
                if (**p == open) depth++;
                else if (**p == close) depth--;
                (*p)++;
            }
        }
    } else {
        while (*p < end && **p != ',' && **p != '}' && **p != ']' && **p != ' ' && **p != '\n' && **p != '\r' && **p != '\t') {
            (*p)++;
        }
    }
}

bool sw_json_find_key(const char *json, size_t len, const char *key, const char **out_val, size_t *out_len) {
    if (!json || !key) return false;
    const char *p = json;
    const char *end = json + len;
    skip_ws(&p, end);
    if (p >= end || *p != '{') return false;
    p++;
    size_t klen = strlen(key);
    while (p < end) {
        skip_ws(&p, end);
        if (p >= end || *p == '}') return false;
        if (*p == ',') { p++; continue; }
        if (*p != '"') return false;
        p++;
        const char *ks = p;
        while (p < end && *p != '"') {
            if (*p == '\\' && p + 1 < end) p++;
            p++;
        }
        size_t cur_klen = (size_t)(p - ks);
        if (p < end && *p == '"') p++;
        skip_ws(&p, end);
        if (p >= end || *p != ':') return false;
        p++;
        skip_ws(&p, end);
        const char *vs = p;
        skip_json_value(&p, end);
        if (cur_klen == klen && memcmp(ks, key, klen) == 0) {
            if (out_val) *out_val = vs;
            if (out_len) *out_len = (size_t)(p - vs);
            return true;
        }
    }
    return false;
}

bool sw_json_parse_string(const char *val, size_t max_len, char *out, size_t out_cap) {
    if (!val || !out || out_cap == 0 || max_len < 2 || val[0] != '"') return false;
    size_t oi = 0;
    const char *p = val + 1;
    const char *end = val + max_len;
    while (p < end && *p != '"') {
        if (*p == '\\' && p + 1 < end) {
            p++;
            char ch = *p++;
            char emit = ch;
            if (ch == 'n') emit = '\n';
            else if (ch == 'r') emit = '\r';
            else if (ch == 't') emit = '\t';
            else if (ch == 'b') emit = '\b';
            else if (ch == 'f') emit = '\f';
            else if (ch == 'u' && p + 4 <= end) {
                char hex[5] = { p[0], p[1], p[2], p[3], '\0' };
                p += 4;
                unsigned long cp = strtoul(hex, NULL, 16);
                if (cp < 0x80) {
                    if (oi + 1 < out_cap) out[oi++] = (char)cp;
                } else if (cp < 0x800) {
                    if (oi + 2 < out_cap) {
                        out[oi++] = (char)(0xC0 | (cp >> 6));
                        out[oi++] = (char)(0x80 | (cp & 0x3F));
                    }
                } else {
                    if (oi + 3 < out_cap) {
                        out[oi++] = (char)(0xE0 | (cp >> 12));
                        out[oi++] = (char)(0x80 | ((cp >> 6) & 0x3F));
                        out[oi++] = (char)(0x80 | (cp & 0x3F));
                    }
                }
                continue;
            }
            if (oi + 1 < out_cap) out[oi++] = emit;
        } else {
            if (oi + 1 < out_cap) out[oi++] = *p;
            p++;
        }
    }
    out[oi] = '\0';
    return true;
}

bool sw_json_parse_number(const char *val, size_t max_len, double *out_num) {
    if (!val || max_len == 0 || !out_num) return false;
    char tmp[64];
    size_t n = max_len < sizeof(tmp) - 1 ? max_len : sizeof(tmp) - 1;
    memcpy(tmp, val, n);
    tmp[n] = '\0';
    char *endp = NULL;
    double d = strtod(tmp, &endp);
    if (endp == tmp) return false;
    *out_num = d;
    return true;
}

bool sw_json_parse_bool(const char *val, size_t max_len, bool *out_bool) {
    if (!val || !out_bool) return false;
    if (max_len >= 4 && memcmp(val, "true", 4) == 0) { *out_bool = true; return true; }
    if (max_len >= 5 && memcmp(val, "false", 5) == 0) { *out_bool = false; return true; }
    return false;
}

bool sw_json_parse_color4(const char *val, size_t max_len, float out_rgba[4]) {
    if (!val || max_len < 2 || val[0] != '[') return false;
    const char *p = val + 1;
    const char *end = val + max_len;
    for (int i = 0; i < 4; i++) {
        skip_ws(&p, end);
        char *endp = NULL;
        double d = strtod(p, &endp);
        if (endp == p) return false;
        out_rgba[i] = (float)d;
        p = endp;
        skip_ws(&p, end);
        if (i < 3) {
            if (p >= end || *p != ',') return false;
            p++;
        }
    }
    return true;
}

// ---- Color conversion helpers ----
void sw_bgra_to_rgba(const uint8_t *src, uint8_t *dst, uint32_t w, uint32_t h) {
    size_t pixels = (size_t)w * h;
    for (size_t i = 0; i < pixels; i++) {
        dst[i * 4 + 0] = src[i * 4 + 2];
        dst[i * 4 + 1] = src[i * 4 + 1];
        dst[i * 4 + 2] = src[i * 4 + 0];
        dst[i * 4 + 3] = 255u;
    }
}

void sw_nv12_to_rgba(const uint8_t *nv12, uint8_t *rgba, uint32_t w, uint32_t h) {
    if (!nv12 || !rgba || w == 0 || h == 0) return;
    size_t y_plane = (size_t)w * h;
    for (uint32_t y = 0; y < h; y++) {
        const uint8_t *yrow = nv12 + (size_t)y * w;
        const uint8_t *uvrow = nv12 + y_plane + (size_t)(y / 2u) * w;
        uint8_t *out = rgba + (size_t)y * w * 4u;
        for (uint32_t x = 0; x < w; x++) {
            float yf = ((float)yrow[x] - 16.0f) * (255.0f / 219.0f);
            if (yf < 0.0f) yf = 0.0f;
            uint32_t ux = x & ~1u;
            float uf = ((float)uvrow[ux + 0] - 128.0f) * (255.0f / 224.0f);
            float vf = ((float)uvrow[ux + 1] - 128.0f) * (255.0f / 224.0f);
            int r = (int)lroundf(yf + 1.5748f * vf);
            int g = (int)lroundf(yf - 0.1873f * uf - 0.4681f * vf);
            int b = (int)lroundf(yf + 1.8556f * uf);
            out[x * 4 + 0] = (uint8_t)(r < 0 ? 0 : (r > 255 ? 255 : r));
            out[x * 4 + 1] = (uint8_t)(g < 0 ? 0 : (g > 255 ? 255 : g));
            out[x * 4 + 2] = (uint8_t)(b < 0 ? 0 : (b > 255 ? 255 : b));
            out[x * 4 + 3] = 255u;
        }
    }
}

static void pixels_to_nv12_impl(const uint8_t *src, uint8_t *nv12, uint32_t w, uint32_t h, int r_off, int b_off) {
    uint32_t ew = w & ~1u;
    uint32_t eh = h & ~1u;
    if (ew == 0 || eh == 0) return;
    size_t y_len = (size_t)ew * eh;
    for (uint32_t y = 0; y < eh; y++) {
        const uint8_t *srow = src + (size_t)y * w * 4u;
        uint8_t *drow = nv12 + (size_t)y * ew;
        for (uint32_t x = 0; x < ew; x++) {
            int r = srow[x * 4 + r_off];
            int g = srow[x * 4 + 1];
            int b = srow[x * 4 + b_off];
            int luma = 16 + ((47 * r + 157 * g + 16 * b + 128) >> 8);
            if (luma < 16) luma = 16;
            if (luma > 235) luma = 235;
            drow[x] = (uint8_t)luma;
        }
    }
    for (uint32_t y = 0; y < eh; y += 2u) {
        const uint8_t *r0 = src + (size_t)y * w * 4u;
        const uint8_t *r1 = src + (size_t)(y + 1u) * w * 4u;
        uint8_t *uv = nv12 + y_len + (size_t)(y / 2u) * ew;
        for (uint32_t x = 0; x < ew; x += 2u) {
            size_t p00 = (size_t)x * 4u;
            size_t p01 = (size_t)(x + 1u) * 4u;
            int r = (r0[p00 + r_off] + r0[p01 + r_off] + r1[p00 + r_off] + r1[p01 + r_off] + 2) >> 2;
            int g = (r0[p00 + 1] + r0[p01 + 1] + r1[p00 + 1] + r1[p01 + 1] + 2) >> 2;
            int b = (r0[p00 + b_off] + r0[p01 + b_off] + r1[p00 + b_off] + r1[p01 + b_off] + 2) >> 2;
            int cb = 128 + ((-26 * r - 86 * g + 112 * b + 128) >> 8);
            int cr = 128 + ((112 * r - 102 * g - 10 * b + 128) >> 8);
            uv[x]     = (uint8_t)(cb < 16 ? 16 : (cb > 240 ? 240 : cb));
            uv[x + 1] = (uint8_t)(cr < 16 ? 16 : (cr > 240 ? 240 : cr));
        }
    }
}

void sw_rgba_to_nv12(const uint8_t *rgba, uint8_t *nv12, uint32_t w, uint32_t h) {
    pixels_to_nv12_impl(rgba, nv12, w, h, 0, 2);
}

void sw_bgra_to_nv12(const uint8_t *bgra, uint8_t *nv12, uint32_t w, uint32_t h) {
    pixels_to_nv12_impl(bgra, nv12, w, h, 2, 0);
}

void sw_rgba_downscale_bilinear(const uint8_t *src, uint32_t sw, uint32_t sh, uint8_t *dst, uint32_t dw, uint32_t dh) {
    if (!src || !dst || sw == 0 || sh == 0 || dw == 0 || dh == 0) return;
    if (sw == dw && sh == dh) {
        memcpy(dst, src, (size_t)sw * sh * 4u);
        return;
    }
    for (uint32_t y = 0; y < dh; y++) {
        float sy = ((float)y + 0.5f) * ((float)sh / (float)dh) - 0.5f;
        if (sy < 0.0f) sy = 0.0f;
        uint32_t y0 = (uint32_t)sy;
        uint32_t y1 = y0 + 1u < sh ? y0 + 1u : sh - 1u;
        float fy = sy - (float)y0;
        for (uint32_t x = 0; x < dw; x++) {
            float sx = ((float)x + 0.5f) * ((float)sw / (float)dw) - 0.5f;
            if (sx < 0.0f) sx = 0.0f;
            uint32_t x0 = (uint32_t)sx;
            uint32_t x1 = x0 + 1u < sw ? x0 + 1u : sw - 1u;
            float fx = sx - (float)x0;
            const uint8_t *p00 = src + ((size_t)y0 * sw + x0) * 4u;
            const uint8_t *p01 = src + ((size_t)y0 * sw + x1) * 4u;
            const uint8_t *p10 = src + ((size_t)y1 * sw + x0) * 4u;
            const uint8_t *p11 = src + ((size_t)y1 * sw + x1) * 4u;
            uint8_t *out = dst + ((size_t)y * dw + x) * 4u;
            for (int c = 0; c < 4; c++) {
                float top = (float)p00[c] * (1.0f - fx) + (float)p01[c] * fx;
                float bot = (float)p10[c] * (1.0f - fx) + (float)p11[c] * fx;
                float v = top * (1.0f - fy) + bot * fy;
                int iv = (int)lroundf(v);
                out[c] = (uint8_t)(iv < 0 ? 0 : (iv > 255 ? 255 : iv));
            }
        }
    }
}

// ---- Public ABI: Common ----
uint32_t studio_win_init(void) {
    if (InterlockedCompareExchange(&g_initialized, 1, 0) == 0) {
        CoInitializeEx(NULL, COINIT_MULTITHREADED);
        WSADATA wsa;
        WSAStartup(MAKEWORD(2, 2), &wsa);
        sw_video_init();
        sw_audio_init();
        sw_recorder_init();
        sw_hooks_init();
    }
    return 1u;
}

void studio_win_set_keep_awake(uint32_t enable) {
    if (enable) {
        SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
    } else {
        SetThreadExecutionState(ES_CONTINUOUS);
    }
}

size_t studio_win_local_ips_json(uint8_t *out, size_t cap) {
    SwStrBuf sb;
    sw_sb_init(&sb, 256);
    sw_sb_append_str(&sb, "[");
    ULONG buf_len = 16384;
    PIP_ADAPTER_ADDRESSES addrs = (PIP_ADAPTER_ADDRESSES)malloc(buf_len);
    int count = 0;
    if (addrs) {
        ULONG ret = GetAdaptersAddresses(AF_INET, GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER, NULL, addrs, &buf_len);
        if (ret == ERROR_BUFFER_OVERFLOW) {
            free(addrs);
            addrs = (PIP_ADAPTER_ADDRESSES)malloc(buf_len);
            if (addrs) ret = GetAdaptersAddresses(AF_INET, GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER, NULL, addrs, &buf_len);
        }
        if (addrs && ret == NO_ERROR) {
            for (PIP_ADAPTER_ADDRESSES a = addrs; a; a = a->Next) {
                if (a->OperStatus != IfOperStatusUp || a->IfType == IF_TYPE_SOFTWARE_LOOPBACK) continue;
                for (PIP_ADAPTER_UNICAST_ADDRESS u = a->FirstUnicastAddress; u; u = u->Next) {
                    if (u->Address.lpSockaddr && u->Address.lpSockaddr->sa_family == AF_INET) {
                        struct sockaddr_in *sa = (struct sockaddr_in *)u->Address.lpSockaddr;
                        char ip[64] = {0};
                        if (InetNtopA(AF_INET, &sa->sin_addr, ip, sizeof(ip))) {
                            if (strcmp(ip, "127.0.0.1") != 0 && strncmp(ip, "169.254.", 8) != 0) {
                                if (count > 0) sw_sb_append_str(&sb, ",");
                                sw_sb_append_json_str(&sb, ip);
                                count++;
                            }
                        }
                    }
                }
            }
        }
        free(addrs);
    }
    if (count == 0) sw_sb_append_str(&sb, "\"127.0.0.1\"");
    sw_sb_append_str(&sb, "]");
    return sw_sb_finish_copy(&sb, out, cap);
}

void studio_win_open_folder(const uint8_t *path, size_t len) {
    wchar_t *wp = sw_utf8_to_wide_alloc(path, len);
    if (!wp) return;
    wchar_t full[MAX_PATH * 2];
    if (GetFullPathNameW(wp, (DWORD)(MAX_PATH * 2), full, NULL)) {
        sw_ensure_dir_wide(full);
        ShellExecuteW(NULL, L"open", full, NULL, NULL, SW_SHOWNORMAL);
    } else {
        ShellExecuteW(NULL, L"open", wp, NULL, NULL, SW_SHOWNORMAL);
    }
    free(wp);
}

uint32_t studio_win_relaunch_self(void) {
    wchar_t *cmdline = GetCommandLineW();
    wchar_t exe[MAX_PATH * 2];
    if (!GetModuleFileNameW(NULL, exe, (DWORD)(MAX_PATH * 2))) return 0u;
    size_t clen = wcslen(cmdline) + 1;
    wchar_t *cmd_copy = (wchar_t *)malloc(clen * sizeof(wchar_t));
    if (!cmd_copy) return 0u;
    memcpy(cmd_copy, cmdline, clen * sizeof(wchar_t));
    STARTUPINFOW si = {0};
    si.cb = sizeof(si);
    PROCESS_INFORMATION pi = {0};
    BOOL ok = CreateProcessW(exe, cmd_copy, NULL, NULL, FALSE, 0, NULL, NULL, &si, &pi);
    free(cmd_copy);
    if (ok) {
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
        return 1u;
    }
    return 0u;
}

size_t studio_win_exe_dir(uint8_t *out, size_t cap) {
    wchar_t exe[MAX_PATH * 2];
    DWORD n = GetModuleFileNameW(NULL, exe, (DWORD)(MAX_PATH * 2));
    if (n == 0) return sw_copy_cstr(".", out, cap);
    PathRemoveFileSpecW(exe);
    return sw_wide_to_utf8(exe, out, cap);
}

uint32_t studio_win_replace_exe_and_readme(const uint8_t *staging_dir, size_t len) {
    wchar_t *wstage = sw_utf8_to_wide_alloc(staging_dir, len);
    if (!wstage) return 0u;
    wchar_t exe_path[MAX_PATH * 2];
    if (!GetModuleFileNameW(NULL, exe_path, (DWORD)(MAX_PATH * 2))) {
        free(wstage);
        return 0u;
    }
    wchar_t exe_dir[MAX_PATH * 2];
    wcsncpy_s(exe_dir, MAX_PATH * 2, exe_path, _TRUNCATE);
    PathRemoveFileSpecW(exe_dir);

    const wchar_t *cur_name = PathFindFileNameW(exe_path);
    wchar_t cur_staged[MAX_PATH * 2];
    _snwprintf_s(cur_staged, MAX_PATH * 2, _TRUNCATE, L"%s\\%s", wstage, cur_name);
    WIN32_FILE_ATTRIBUTE_DATA fad;
    if (!GetFileAttributesExW(cur_staged, GetFileExInfoStandard, &fad)) {
        free(wstage);
        return 0u;
    }
    uint64_t fsize = ((uint64_t)fad.nFileSizeHigh << 32) | fad.nFileSizeLow;
    if (fsize <= 65536u) {
        free(wstage);
        return 0u;
    }

    const wchar_t *names[2] = { L"studio-node.exe", L"operator-desk.exe" };
    wchar_t swapped_target[2][MAX_PATH * 2] = {{0}};
    wchar_t swapped_backup[2][MAX_PATH * 2] = {{0}};
    bool had_existing[2] = {false, false};
    int swapped_count = 0;

    for (int i = 0; i < 2; i++) {
        wchar_t staged[MAX_PATH * 2], target[MAX_PATH * 2], backup[MAX_PATH * 2];
        _snwprintf_s(staged, MAX_PATH * 2, _TRUNCATE, L"%s\\%s", wstage, names[i]);
        if (GetFileAttributesW(staged) == INVALID_FILE_ATTRIBUTES) continue;
        _snwprintf_s(target, MAX_PATH * 2, _TRUNCATE, L"%s\\%s", exe_dir, names[i]);
        _snwprintf_s(backup, MAX_PATH * 2, _TRUNCATE, L"%s\\%s.old", exe_dir, names[i]);
        DeleteFileW(backup);
        bool exists = (GetFileAttributesW(target) != INVALID_FILE_ATTRIBUTES);
        if (exists) {
            if (!MoveFileExW(target, backup, MOVEFILE_REPLACE_EXISTING)) {
                // Rollback previous swaps.
                for (int r = swapped_count - 1; r >= 0; r--) {
                    DeleteFileW(swapped_target[r]);
                    if (had_existing[r]) MoveFileExW(swapped_backup[r], swapped_target[r], MOVEFILE_REPLACE_EXISTING);
                }
                free(wstage);
                return 0u;
            }
        }
        if (!CopyFileW(staged, target, FALSE)) {
            if (exists) MoveFileExW(backup, target, MOVEFILE_REPLACE_EXISTING);
            for (int r = swapped_count - 1; r >= 0; r--) {
                DeleteFileW(swapped_target[r]);
                if (had_existing[r]) MoveFileExW(swapped_backup[r], swapped_target[r], MOVEFILE_REPLACE_EXISTING);
            }
            free(wstage);
            return 0u;
        }
        wcsncpy_s(swapped_target[swapped_count], MAX_PATH * 2, target, _TRUNCATE);
        wcsncpy_s(swapped_backup[swapped_count], MAX_PATH * 2, backup, _TRUNCATE);
        had_existing[swapped_count] = exists;
        swapped_count++;
    }

    // Optional README copy
    wchar_t rm_src[MAX_PATH * 2], rm_dst[MAX_PATH * 2];
    _snwprintf_s(rm_src, MAX_PATH * 2, _TRUNCATE, L"%s\\README.md", wstage);
    _snwprintf_s(rm_dst, MAX_PATH * 2, _TRUNCATE, L"%s\\README.md", exe_dir);
    if (GetFileAttributesW(rm_src) != INVALID_FILE_ATTRIBUTES) {
        CopyFileW(rm_src, rm_dst, FALSE);
    }

    free(wstage);
    return swapped_count > 0 ? 1u : 0u;
}

size_t studio_win_pick_folder(const uint8_t *title, size_t title_len, uint8_t *out, size_t cap) {
    if (!out || cap == 0) return 0u;
    wchar_t *wtitle = sw_utf8_to_wide_alloc(title, title_len);
    BROWSEINFOW bi = {0};
    bi.lpszTitle = wtitle ? wtitle : L"Select folder";
    bi.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_USENEWUI;
    LPITEMIDLIST pidl = SHBrowseForFolderW(&bi);
    free(wtitle);
    if (!pidl) return 0u;
    wchar_t path[MAX_PATH * 2] = {0};
    size_t n = 0u;
    if (SHGetPathFromIDListW(pidl, path)) {
        n = sw_wide_to_utf8(path, out, cap);
    }
    CoTaskMemFree(pidl);
    return n;
}

size_t studio_win_pick_file(const uint8_t *title, size_t title_len, const uint8_t *ext_filter, size_t filter_len, uint8_t *out, size_t cap) {
    if (!out || cap == 0) return 0u;
    wchar_t *wtitle = sw_utf8_to_wide_alloc(title, title_len);
    // ext_filter format: "png;jpg;jpeg" or "bin" or "" for all files.
    wchar_t filter_buf[512];
    memset(filter_buf, 0, sizeof(filter_buf));
    if (ext_filter && filter_len > 0) {
        char ftmp[128] = {0};
        size_t fl = filter_len < sizeof(ftmp) - 1 ? filter_len : sizeof(ftmp) - 1;
        memcpy(ftmp, ext_filter, fl);
        ftmp[fl] = '\0';
        wchar_t pattern[256] = {0};
        size_t pi = 0;
        const char *p = ftmp;
        while (*p && pi < 230) {
            if (*p == ';' || *p == ',' || *p == ' ') { p++; continue; }
            if (pi > 0 && pi + 1 < 230) pattern[pi++] = L';';
            if (pi + 2 < 230) { pattern[pi++] = L'*'; pattern[pi++] = L'.'; }
            while (*p && *p != ';' && *p != ',' && *p != ' ' && pi < 230) {
                pattern[pi++] = (wchar_t)(unsigned char)*p++;
            }
        }
        pattern[pi] = L'\0';
        int pos = _snwprintf_s(filter_buf, 512, _TRUNCATE, L"Supported Files (%s)", pattern);
        if (pos > 0 && pos < 250) {
            size_t o = (size_t)pos + 1u;
            size_t plen = wcslen(pattern);
            if (o + plen + 2u < 500) {
                memcpy(filter_buf + o, pattern, (plen + 1u) * sizeof(wchar_t));
                o += plen + 1u;
                const wchar_t all[] = L"All Files (*.*)\0*.*\0";
                memcpy(filter_buf + o, all, sizeof(all));
            }
        }
    } else {
        const wchar_t all[] = L"All Files (*.*)\0*.*\0";
        memcpy(filter_buf, all, sizeof(all));
    }

    wchar_t file_buf[MAX_PATH * 2] = {0};
    OPENFILENAMEW ofn = {0};
    ofn.lStructSize = sizeof(ofn);
    ofn.lpstrFilter = filter_buf;
    ofn.lpstrFile = file_buf;
    ofn.nMaxFile = (DWORD)(MAX_PATH * 2);
    ofn.lpstrTitle = wtitle ? wtitle : L"Select file";
    ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    BOOL ok = GetOpenFileNameW(&ofn);
    free(wtitle);
    if (!ok) return 0u;
    return sw_wide_to_utf8(file_buf, out, cap);
}

// ---- Clipboard ----
size_t studio_win_clipboard_get_text(uint8_t *out, size_t cap) {
    if (!out || cap == 0) return 0;
    if (!OpenClipboard(NULL)) return 0;
    size_t n = 0;
    HANDLE h = GetClipboardData(CF_UNICODETEXT);
    if (h) {
        const wchar_t *ws = (const wchar_t *)GlobalLock(h);
        if (ws) {
            n = sw_wide_to_utf8(ws, out, cap);
            GlobalUnlock(h);
        }
    }
    CloseClipboard();
    return n;
}

uint32_t studio_win_clipboard_set_text(const uint8_t *text, size_t len) {
    wchar_t *ws = sw_utf8_to_wide_alloc(text, len);
    if (!ws) return 0u;
    size_t bytes = (wcslen(ws) + 1) * sizeof(wchar_t);
    HGLOBAL hg = GlobalAlloc(GMEM_MOVEABLE, bytes);
    if (!hg) { free(ws); return 0u; }
    void *dst = GlobalLock(hg);
    memcpy(dst, ws, bytes);
    GlobalUnlock(hg);
    free(ws);
    if (!OpenClipboard(NULL)) { GlobalFree(hg); return 0u; }
    EmptyClipboard();
    SetClipboardData(CF_UNICODETEXT, hg);
    CloseClipboard();
    return 1u;
}

uint32_t studio_win_clipboard_set_rgba(const uint8_t *rgba, size_t len, uint32_t w, uint32_t h) {
    if (!rgba || w == 0 || h == 0 || len < (size_t)w * h * 4u) return 0u;
    size_t img_bytes = (size_t)w * h * 4u;
    size_t total = sizeof(BITMAPINFOHEADER) + img_bytes;
    HGLOBAL hg = GlobalAlloc(GMEM_MOVEABLE, total);
    if (!hg) return 0u;
    uint8_t *mem = (uint8_t *)GlobalLock(hg);
    BITMAPINFOHEADER *bih = (BITMAPINFOHEADER *)mem;
    memset(bih, 0, sizeof(*bih));
    bih->biSize = sizeof(BITMAPINFOHEADER);
    bih->biWidth = (LONG)w;
    bih->biHeight = (LONG)h; // bottom-up DIB for maximum Windows app compatibility
    bih->biPlanes = 1;
    bih->biBitCount = 32;
    bih->biCompression = BI_RGB;
    bih->biSizeImage = (DWORD)img_bytes;
    uint8_t *dst = mem + sizeof(BITMAPINFOHEADER);
    for (uint32_t y = 0; y < h; y++) {
        const uint8_t *srow = rgba + (size_t)(h - 1u - y) * w * 4u;
        uint8_t *drow = dst + (size_t)y * w * 4u;
        for (uint32_t x = 0; x < w; x++) {
            drow[x * 4 + 0] = srow[x * 4 + 2]; // B
            drow[x * 4 + 1] = srow[x * 4 + 1]; // G
            drow[x * 4 + 2] = srow[x * 4 + 0]; // R
            drow[x * 4 + 3] = 255u;
        }
    }
    GlobalUnlock(hg);
    if (!OpenClipboard(NULL)) { GlobalFree(hg); return 0u; }
    EmptyClipboard();
    SetClipboardData(CF_DIB, hg);
    CloseClipboard();
    return 1u;
}

size_t studio_win_clipboard_get_rgba(uint8_t *out, size_t cap, uint32_t *out_w, uint32_t *out_h) {
    if (out_w) *out_w = 0;
    if (out_h) *out_h = 0;
    if (!OpenClipboard(NULL)) return 0;
    size_t written = 0;
    HANDLE h = GetClipboardData(CF_DIB);
    if (h) {
        const uint8_t *mem = (const uint8_t *)GlobalLock(h);
        if (mem) {
            const BITMAPINFOHEADER *bih = (const BITMAPINFOHEADER *)mem;
            int w = bih->biWidth;
            int abs_h = bih->biHeight < 0 ? -bih->biHeight : bih->biHeight;
            bool top_down = bih->biHeight < 0;
            if (w > 0 && abs_h > 0 && (bih->biBitCount == 32 || bih->biBitCount == 24) && bih->biCompression == BI_RGB) {
                size_t need = (size_t)w * (size_t)abs_h * 4u;
                if (out_w) *out_w = (uint32_t)w;
                if (out_h) *out_h = (uint32_t)abs_h;
                if (out && cap >= need) {
                    size_t stride = (((size_t)w * (size_t)bih->biBitCount + 31u) / 32u) * 4u;
                    const uint8_t *bits = mem + bih->biSize;
                    int bpp = bih->biBitCount / 8;
                    for (int y = 0; y < abs_h; y++) {
                        int sy = top_down ? y : (abs_h - 1 - y);
                        const uint8_t *srow = bits + (size_t)sy * stride;
                        uint8_t *drow = out + (size_t)y * (size_t)w * 4u;
                        for (int x = 0; x < w; x++) {
                            drow[x * 4 + 0] = srow[x * bpp + 2];
                            drow[x * 4 + 1] = srow[x * bpp + 1];
                            drow[x * 4 + 2] = srow[x * bpp + 0];
                            drow[x * 4 + 3] = (bpp == 4 && srow[x * bpp + 3] != 0) ? srow[x * bpp + 3] : 255u;
                        }
                    }
                    written = need;
                }
            }
            GlobalUnlock(h);
        }
    }
    CloseClipboard();
    return written;
}

// ---- WinHTTP (Proxy-aware HTTPS GET / streaming download + NO_PROXY localhost POST) ----
static bool crack_url(const uint8_t *url, size_t url_len, wchar_t *host, size_t host_cap, wchar_t *path, size_t path_cap, INTERNET_PORT *out_port, bool *out_tls) {
    wchar_t *wurl = sw_utf8_to_wide_alloc(url, url_len);
    if (!wurl) return false;
    URL_COMPONENTS uc = {0};
    uc.dwStructSize = sizeof(uc);
    uc.lpszHostName = host;
    uc.dwHostNameLength = (DWORD)host_cap;
    uc.lpszUrlPath = path;
    uc.dwUrlPathLength = (DWORD)path_cap;
    wchar_t extra[1024] = {0};
    uc.lpszExtraInfo = extra;
    uc.dwExtraInfoLength = 1024;
    BOOL ok = WinHttpCrackUrl(wurl, 0, 0, &uc);
    free(wurl);
    if (!ok) return false;
    if (extra[0]) wcsncat_s(path, path_cap, extra, _TRUNCATE);
    if (out_port) *out_port = uc.nPort;
    if (out_tls) *out_tls = (uc.nScheme == INTERNET_SCHEME_HTTPS);
    return true;
}

size_t studio_win_http_get(const uint8_t *url, size_t url_len, uint8_t *out, size_t cap, uint32_t *out_status) {
    if (out_status) *out_status = 0;
    wchar_t host[512] = {0}, path[2048] = {0};
    INTERNET_PORT port = 0;
    bool tls = true;
    if (!crack_url(url, url_len, host, 512, path, 2048, &port, &tls)) return 0;

    HINTERNET sess = WinHttpOpen(L"studio-rs/0.6.0-blood.1", WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_NO_PROXY_NAME, WINHTTP_NO_PROXY_BYPASS, 0);
    if (!sess) return 0;
    WinHttpSetTimeouts(sess, 15000, 15000, 30000, 30000);
    HINTERNET conn = WinHttpConnect(sess, host, port, 0);
    if (!conn) { WinHttpCloseHandle(sess); return 0; }
    HINTERNET req = WinHttpOpenRequest(conn, L"GET", path, NULL, WINHTTP_NO_REFERER, WINHTTP_DEFAULT_ACCEPT_TYPES, tls ? WINHTTP_FLAG_SECURE : 0);
    if (!req) { WinHttpCloseHandle(conn); WinHttpCloseHandle(sess); return 0; }
    DWORD redir = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
    WinHttpSetOption(req, WINHTTP_OPTION_REDIRECT_POLICY, &redir, sizeof(redir));
    WinHttpAddRequestHeaders(req, L"Accept: application/vnd.github+json\r\n", (DWORD)-1, WINHTTP_ADDREQ_FLAG_ADD);

    size_t total = 0;
    if (WinHttpSendRequest(req, WINHTTP_NO_ADDITIONAL_HEADERS, 0, WINHTTP_NO_REQUEST_DATA, 0, 0, 0) &&
        WinHttpReceiveResponse(req, NULL)) {
        DWORD status = 0, slen = sizeof(status);
        WinHttpQueryHeaders(req, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_HEADER_NAME_BY_INDEX, &status, &slen, WINHTTP_NO_HEADER_INDEX);
        if (out_status) *out_status = (uint32_t)status;
        for (;;) {
            DWORD avail = 0;
            if (!WinHttpQueryDataAvailable(req, &avail) || avail == 0) break;
            DWORD to_read = avail;
            if (total + to_read > cap) {
                if (total >= cap) break;
                to_read = (DWORD)(cap - total);
            }
            DWORD got = 0;
            if (!WinHttpReadData(req, out + total, to_read, &got) || got == 0) break;
            total += got;
        }
    }
    WinHttpCloseHandle(req);
    WinHttpCloseHandle(conn);
    WinHttpCloseHandle(sess);
    return total;
}

uint32_t studio_win_http_download_file(const uint8_t *url, size_t url_len, const uint8_t *dest, size_t dest_len, uint64_t expected_bytes) {
    set_dl_progress(0.0f);
    wchar_t host[512] = {0}, path[2048] = {0};
    INTERNET_PORT port = 0;
    bool tls = true;
    if (!crack_url(url, url_len, host, 512, path, 2048, &port, &tls)) return 0u;
    wchar_t *wdest = sw_utf8_to_wide_alloc(dest, dest_len);
    if (!wdest) return 0u;

    HINTERNET sess = WinHttpOpen(L"studio-rs/0.6.0-blood.1", WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_NO_PROXY_NAME, WINHTTP_NO_PROXY_BYPASS, 0);
    if (!sess) { free(wdest); return 0u; }
    WinHttpSetTimeouts(sess, 20000, 20000, 120000, 120000);
    HINTERNET conn = WinHttpConnect(sess, host, port, 0);
    if (!conn) { WinHttpCloseHandle(sess); free(wdest); return 0u; }
    HINTERNET req = WinHttpOpenRequest(conn, L"GET", path, NULL, WINHTTP_NO_REFERER, WINHTTP_DEFAULT_ACCEPT_TYPES, tls ? WINHTTP_FLAG_SECURE : 0);
    if (!req) { WinHttpCloseHandle(conn); WinHttpCloseHandle(sess); free(wdest); return 0u; }
    DWORD redir = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
    WinHttpSetOption(req, WINHTTP_OPTION_REDIRECT_POLICY, &redir, sizeof(redir));

    uint32_t ok = 0u;
    if (WinHttpSendRequest(req, WINHTTP_NO_ADDITIONAL_HEADERS, 0, WINHTTP_NO_REQUEST_DATA, 0, 0, 0) &&
        WinHttpReceiveResponse(req, NULL)) {
        DWORD status = 0, slen = sizeof(status);
        WinHttpQueryHeaders(req, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_HEADER_NAME_BY_INDEX, &status, &slen, WINHTTP_NO_HEADER_INDEX);
        if (status >= 200 && status < 300) {
            wchar_t cl_buf[64] = {0};
            DWORD cl_len = sizeof(cl_buf);
            uint64_t total = expected_bytes;
            if (WinHttpQueryHeaders(req, WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_HEADER_NAME_BY_INDEX, cl_buf, &cl_len, WINHTTP_NO_HEADER_INDEX)) {
                uint64_t parsed = _wcstoui64(cl_buf, NULL, 10);
                if (parsed > 0) total = parsed;
            }
            HANDLE f = CreateFileW(wdest, GENERIC_WRITE, 0, NULL, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
            if (f != INVALID_HANDLE_VALUE) {
                uint8_t buf[65536];
                uint64_t written = 0;
                bool io_ok = true;
                for (;;) {
                    DWORD avail = 0;
                    if (!WinHttpQueryDataAvailable(req, &avail)) { io_ok = false; break; }
                    if (avail == 0) break;
                    DWORD want = avail < sizeof(buf) ? avail : (DWORD)sizeof(buf);
                    DWORD got = 0;
                    if (!WinHttpReadData(req, buf, want, &got) || got == 0) break;
                    DWORD bw = 0;
                    if (!WriteFile(f, buf, got, &bw, NULL) || bw != got) { io_ok = false; break; }
                    written += bw;
                    if (total > 0) set_dl_progress((float)((double)written / (double)total));
                }
                CloseHandle(f);
                if (io_ok && written > 0) {
                    set_dl_progress(1.0f);
                    ok = 1u;
                }
            }
        }
    }
    WinHttpCloseHandle(req);
    WinHttpCloseHandle(conn);
    WinHttpCloseHandle(sess);
    free(wdest);
    return ok;
}

size_t studio_win_http_post_local(uint16_t port, const uint8_t *path, size_t path_len, const uint8_t *ctype, size_t ctype_len, const uint8_t *body, size_t body_len, uint8_t *out, size_t cap, uint32_t *out_status) {
    if (out_status) *out_status = 0;
    wchar_t *wpath = sw_utf8_to_wide_alloc(path, path_len);
    wchar_t *wctype = sw_utf8_to_wide_alloc(ctype, ctype_len);
    if (!wpath || !wctype) { free(wpath); free(wctype); return 0; }

    HINTERNET sess = WinHttpOpen(L"studio-rs-whisper", WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_NO_PROXY_NAME, WINHTTP_NO_PROXY_BYPASS, 0);
    if (!sess) { free(wpath); free(wctype); return 0; }
    WinHttpSetTimeouts(sess, 5000, 10000, 300000, 300000);
    HINTERNET conn = WinHttpConnect(sess, L"127.0.0.1", (INTERNET_PORT)port, 0);
    if (!conn) { WinHttpCloseHandle(sess); free(wpath); free(wctype); return 0; }
    HINTERNET req = WinHttpOpenRequest(conn, L"POST", wpath, NULL, WINHTTP_NO_REFERER, WINHTTP_DEFAULT_ACCEPT_TYPES, 0);
    size_t total = 0;
    if (req) {
        wchar_t hdr[512];
        _snwprintf_s(hdr, 512, _TRUNCATE, L"Content-Type: %s\r\n", wctype);
        if (WinHttpSendRequest(req, hdr, (DWORD)-1, (LPVOID)body, (DWORD)body_len, (DWORD)body_len, 0) &&
            WinHttpReceiveResponse(req, NULL)) {
            DWORD status = 0, slen = sizeof(status);
            WinHttpQueryHeaders(req, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_HEADER_NAME_BY_INDEX, &status, &slen, WINHTTP_NO_HEADER_INDEX);
            if (out_status) *out_status = (uint32_t)status;
            for (;;) {
                DWORD avail = 0;
                if (!WinHttpQueryDataAvailable(req, &avail) || avail == 0) break;
                DWORD to_read = avail;
                if (total + to_read > cap) {
                    if (total >= cap) break;
                    to_read = (DWORD)(cap - total);
                }
                DWORD got = 0;
                if (!WinHttpReadData(req, out + total, to_read, &got) || got == 0) break;
                total += got;
            }
        }
        WinHttpCloseHandle(req);
    }
    WinHttpCloseHandle(conn);
    WinHttpCloseHandle(sess);
    free(wpath);
    free(wctype);
    return total;
}

// ---- Hidden Process Launch (CREATE_NO_WINDOW) ----
uint64_t studio_win_spawn_hidden(const uint8_t *cmdline, size_t len, const uint8_t *workdir, size_t workdir_len) {
    wchar_t *wcmd = sw_utf8_to_wide_alloc(cmdline, len);
    wchar_t *wdir = (workdir && workdir_len > 0) ? sw_utf8_to_wide_alloc(workdir, workdir_len) : NULL;
    if (!wcmd) { free(wdir); return 0; }
    STARTUPINFOW si = {0};
    si.cb = sizeof(si);
    si.dwFlags = STARTF_USESHOWWINDOW;
    si.wShowWindow = SW_HIDE;
    PROCESS_INFORMATION pi = {0};
    BOOL ok = CreateProcessW(NULL, wcmd, NULL, NULL, FALSE, CREATE_NO_WINDOW, NULL, wdir, &si, &pi);
    free(wcmd);
    free(wdir);
    if (!ok) return 0;
    CloseHandle(pi.hThread);
    return (uint64_t)(uintptr_t)pi.hProcess;
}

uint32_t studio_win_process_alive(uint64_t proc_handle) {
    if (proc_handle == 0) return 0u;
    HANDLE h = (HANDLE)(uintptr_t)proc_handle;
    DWORD code = 0;
    if (!GetExitCodeProcess(h, &code)) return 0u;
    return code == STILL_ACTIVE ? 1u : 0u;
}

void studio_win_kill_process(uint64_t proc_handle) {
    if (proc_handle == 0) return;
    HANDLE h = (HANDLE)(uintptr_t)proc_handle;
    TerminateProcess(h, 0);
    WaitForSingleObject(h, 2000);
    CloseHandle(h);
}

#endif // _WIN32
