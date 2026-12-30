// Windows C23 video capture: Media Foundation (NV12 / RGB32) + 1080p60 test pattern.
#ifdef _WIN32

#include "studio_win_internal.h"

#include <mfapi.h>
#include <mfidl.h>
#include <mfreadwrite.h>
#include <mferror.h>
#include <objbase.h>

static const char *TEST_PATTERN_ID = "__test_pattern__";

static CRITICAL_SECTION g_vid_cs;
static volatile LONG g_vid_inited = 0;
static volatile LONG g_vid_switch = 0;
static volatile LONG g_vid_locked = 0;
static volatile LONG g_vid_fps_bits = 0;
static volatile LONG g_vid_w = 0;
static volatile LONG g_vid_h = 0;
static char g_vid_desired[512] = "__test_pattern__";
static char g_vid_active[512] = "__test_pattern__";
static char g_vid_fmt[32] = "NV12";

static SwVideoFrame g_vid_latest = {0};

// Hot-record raw frame ring (small bounded queue of 4 frames to avoid unbounded RAM)
#define HOT_Q_CAP 4
static volatile LONG g_hot_tap_active = 0;
static SwVideoFrame g_hot_q[HOT_Q_CAP] = {{0}};
static uint32_t g_hot_head = 0, g_hot_tail = 0, g_hot_count = 0;

static void set_fps_atomic(float fps) {
    LONG bits = 0;
    memcpy(&bits, &fps, sizeof(bits));
    InterlockedExchange(&g_vid_fps_bits, bits);
}

static float get_fps_atomic(void) {
    LONG bits = InterlockedCompareExchange(&g_vid_fps_bits, 0, 0);
    float fps = 0.0f;
    memcpy(&fps, &bits, sizeof(fps));
    return fps;
}

static void store_frame_data(SwVideoFrame *dst, uint32_t w, uint32_t h, SwPixelFormat fmt, const uint8_t *data, size_t size, uint64_t seq, uint64_t ts100) {
    if (size > dst->cap) {
        uint8_t *p = (uint8_t *)realloc(dst->data, size);
        if (!p) return;
        dst->data = p;
        dst->cap = size;
    }
    memcpy(dst->data, data, size);
    dst->width = w;
    dst->height = h;
    dst->format = fmt;
    dst->size = size;
    dst->sequence = seq;
    dst->timestamp_100ns = ts100;
}

static void publish_frame(uint32_t w, uint32_t h, SwPixelFormat fmt, const uint8_t *data, size_t size, uint64_t seq, uint64_t ts100) {
    EnterCriticalSection(&g_vid_cs);
    store_frame_data(&g_vid_latest, w, h, fmt, data, size, seq, ts100);
    if (InterlockedCompareExchange(&g_hot_tap_active, 0, 0)) {
        if (g_hot_count < HOT_Q_CAP) {
            store_frame_data(&g_hot_q[g_hot_head], w, h, fmt, data, size, seq, ts100);
            g_hot_head = (g_hot_head + 1u) % HOT_Q_CAP;
            g_hot_count++;
        }
    }
    LeaveCriticalSection(&g_vid_cs);
    InterlockedExchange(&g_vid_w, (LONG)w);
    InterlockedExchange(&g_vid_h, (LONG)h);
    InterlockedExchange(&g_vid_locked, 1);
}

static void generate_test_nv12(uint8_t *nv12, uint32_t w, uint32_t h, uint32_t tick) {
    // 8 SMPTE-like color bars in BT.709 limited-range NV12 with animated moving bottom sweep.
    static const uint8_t bar_y[8]  = {235, 210, 170, 145, 106, 81, 41, 16};
    static const uint8_t bar_cb[8] = {128, 16,  166, 54,  202, 90, 240, 128};
    static const uint8_t bar_cr[8] = {128, 146, 16,  34,  222, 240, 110, 128};

    size_t y_plane = (size_t)w * h;
    uint32_t shift = (tick * 8u) % w;
    for (uint32_t y = 0; y < h; y++) {
        uint8_t *yrow = nv12 + (size_t)y * w;
        if (y < (h * 7u) / 8u) {
            for (uint32_t x = 0; x < w; x++) {
                uint32_t idx = (x * 8u) / w;
                if (idx > 7u) idx = 7u;
                yrow[x] = bar_y[idx];
            }
        } else {
            for (uint32_t x = 0; x < w; x++) {
                uint32_t bx = (x + shift) % w;
                yrow[x] = (uint8_t)(16u + (bx * 219u) / w);
            }
        }
    }
    for (uint32_t y = 0; y < h / 2u; y++) {
        uint8_t *uv = nv12 + y_plane + (size_t)y * w;
        if (y * 2u < (h * 7u) / 8u) {
            for (uint32_t x = 0; x < w; x += 2u) {
                uint32_t idx = (x * 8u) / w;
                if (idx > 7u) idx = 7u;
                uv[x] = bar_cb[idx];
                uv[x + 1u] = bar_cr[idx];
            }
        } else {
            memset(uv, 128, w);
        }
    }
}

static bool get_activate_str(IMFActivate *act, const GUID *key, char *out, size_t cap) {
    out[0] = '\0';
    LPWSTR ptr = NULL;
    UINT32 len = 0;
    if (SUCCEEDED(IMFActivate_GetAllocatedString(act, key, &ptr, &len)) && ptr) {
        size_t n = sw_wide_to_utf8(ptr, (uint8_t *)out, cap - 1);
        out[n] = '\0';
        CoTaskMemFree(ptr);
        return true;
    }
    return false;
}

static void run_test_pattern(uint64_t *seq) {
    const uint32_t w = 1280u, h = 720u;
    size_t sz = (size_t)w * h * 3u / 2u;
    uint8_t *buf = (uint8_t *)malloc(sz);
    if (!buf) return;
    EnterCriticalSection(&g_vid_cs);
    strncpy_s(g_vid_fmt, sizeof(g_vid_fmt), "NV12", _TRUNCATE);
    LeaveCriticalSection(&g_vid_cs);

    uint32_t tick = 0;
    uint32_t frames = 0;
    uint64_t fps_t0 = sw_now_ms();
    uint64_t next_frame = sw_now_ms();

    while (!InterlockedCompareExchange(&g_vid_switch, 0, 0)) {
        generate_test_nv12(buf, w, h, tick++);
        uint64_t ts100 = sw_now_ms() * 10000ULL;
        publish_frame(w, h, SW_FMT_NV12, buf, sz, ++(*seq), ts100);
        frames++;
        uint64_t now = sw_now_ms();
        if (now - fps_t0 >= 500) {
            set_fps_atomic((float)frames * 1000.0f / (float)(now - fps_t0));
            frames = 0;
            fps_t0 = now;
        }
        next_frame += 16; // ~60 fps
        if (next_frame > now) Sleep((DWORD)(next_frame - now));
        else next_frame = now;
    }
    free(buf);
}

static bool run_mf_capture(const char *dev_id, uint64_t *seq) {
    IMFAttributes *attrs = NULL;
    if (FAILED(MFCreateAttributes(&attrs, 2))) return false;
    IMFAttributes_SetGUID(attrs, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID);

    IMFActivate **devs = NULL;
    UINT32 count = 0;
    HRESULT hr = MFEnumDeviceSources(attrs, &devs, &count);
    IMFAttributes_Release(attrs);
    if (FAILED(hr) || !devs || count == 0) return false;

    IMFActivate *chosen = NULL;
    for (UINT32 i = 0; i < count; i++) {
        char link[512] = {0}, name[256] = {0};
        get_activate_str(devs[i], &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, link, sizeof(link));
        get_activate_str(devs[i], &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, name, sizeof(name));
        if (strcmp(link, dev_id) == 0 || strcmp(name, dev_id) == 0) {
            chosen = devs[i];
            IMFActivate_AddRef(chosen);
            break;
        }
    }
    for (UINT32 i = 0; i < count; i++) IMFActivate_Release(devs[i]);
    CoTaskMemFree(devs);
    if (!chosen) return false;

    IMFMediaSource *src = NULL;
    hr = IMFActivate_ActivateObject(chosen, &IID_IMFMediaSource, (void **)&src);
    IMFActivate_Release(chosen);
    if (FAILED(hr) || !src) return false;

    IMFAttributes *r_attrs = NULL;
    MFCreateAttributes(&r_attrs, 1);
    if (r_attrs) {
        IMFAttributes_SetUINT32(r_attrs, &MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, TRUE);
    }
    IMFSourceReader *reader = NULL;
    hr = MFCreateSourceReaderFromMediaSource(src, r_attrs, &reader);
    if (r_attrs) IMFAttributes_Release(r_attrs);
    if (FAILED(hr) || !reader) {
        IMFMediaSource_Shutdown(src);
        IMFMediaSource_Release(src);
        return false;
    }

    // Request NV12 first; fallback to RGB32 if driver refuses NV12.
    SwPixelFormat fmt = SW_FMT_NV12;
    IMFMediaType *mt = NULL;
    if (SUCCEEDED(MFCreateMediaType(&mt))) {
        IMFMediaType_SetGUID(mt, &MF_MT_MAJOR_TYPE, &MFMediaType_Video);
        IMFMediaType_SetGUID(mt, &MF_MT_SUBTYPE, &MFVideoFormat_NV12);
        hr = IMFSourceReader_SetCurrentMediaType(reader, (DWORD)MF_SOURCE_READER_FIRST_VIDEO_STREAM, NULL, mt);
        if (FAILED(hr)) {
            fmt = SW_FMT_BGRA;
            IMFMediaType_SetGUID(mt, &MF_MT_SUBTYPE, &MFVideoFormat_RGB32);
            hr = IMFSourceReader_SetCurrentMediaType(reader, (DWORD)MF_SOURCE_READER_FIRST_VIDEO_STREAM, NULL, mt);
        }
        IMFMediaType_Release(mt);
    }

    uint32_t w = 1280u, h = 720u;
    IMFMediaType *cur = NULL;
    if (SUCCEEDED(IMFSourceReader_GetCurrentMediaType(reader, (DWORD)MF_SOURCE_READER_FIRST_VIDEO_STREAM, &cur)) && cur) {
        UINT64 fs = 0;
        if (SUCCEEDED(IMFMediaType_GetUINT64(cur, &MF_MT_FRAME_SIZE, &fs))) {
            w = (uint32_t)(fs >> 32);
            h = (uint32_t)(fs & 0xFFFFFFFFu);
        }
        GUID sub = {0};
        if (SUCCEEDED(IMFMediaType_GetGUID(cur, &MF_MT_SUBTYPE, &sub))) {
            if (IsEqualGUID(&sub, &MFVideoFormat_NV12)) fmt = SW_FMT_NV12;
            else if (IsEqualGUID(&sub, &MFVideoFormat_RGB32)) fmt = SW_FMT_BGRA;
        }
        IMFMediaType_Release(cur);
    }

    EnterCriticalSection(&g_vid_cs);
    strncpy_s(g_vid_fmt, sizeof(g_vid_fmt), fmt == SW_FMT_NV12 ? "NV12" : "RGB32", _TRUNCATE);
    LeaveCriticalSection(&g_vid_cs);

    uint32_t frames = 0;
    uint64_t fps_t0 = sw_now_ms();
    uint8_t *tight = NULL;
    size_t tight_cap = 0;

    while (!InterlockedCompareExchange(&g_vid_switch, 0, 0)) {
        DWORD stream_idx = 0, flags = 0;
        LONGLONG ts = 0;
        IMFSample *sample = NULL;
        hr = IMFSourceReader_ReadSample(reader, (DWORD)MF_SOURCE_READER_FIRST_VIDEO_STREAM, 0, &stream_idx, &flags, &ts, &sample);
        if (FAILED(hr) || (flags & MF_SOURCE_READERF_ENDOFSTREAM)) {
            if (sample) IMFSample_Release(sample);
            break;
        }
        if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED) {
            IMFMediaType *nmt = NULL;
            if (SUCCEEDED(IMFSourceReader_GetCurrentMediaType(reader, (DWORD)MF_SOURCE_READER_FIRST_VIDEO_STREAM, &nmt)) && nmt) {
                UINT64 fs = 0;
                if (SUCCEEDED(IMFMediaType_GetUINT64(nmt, &MF_MT_FRAME_SIZE, &fs))) {
                    w = (uint32_t)(fs >> 32);
                    h = (uint32_t)(fs & 0xFFFFFFFFu);
                }
                IMFMediaType_Release(nmt);
            }
        }
        if (!sample) continue;

        IMFMediaBuffer *mb = NULL;
        if (SUCCEEDED(IMFSample_ConvertToContiguousBuffer(sample, &mb)) && mb) {
            BYTE *data = NULL;
            DWORD max_l = 0, cur_l = 0;
            if (SUCCEEDED(IMFMediaBuffer_Lock(mb, &data, &max_l, &cur_l)) && data && cur_l > 0) {
                size_t expect = (fmt == SW_FMT_NV12) ? ((size_t)w * h * 3u / 2u) : ((size_t)w * h * 4u);
                if (cur_l >= expect) {
                    publish_frame(w, h, fmt, data, expect, ++(*seq), (uint64_t)(ts > 0 ? ts : (LONGLONG)sw_now_ms() * 10000LL));
                    frames++;
                } else if (fmt == SW_FMT_NV12 && w > 0 && h > 0) {
                    if (expect > tight_cap) {
                        uint8_t *p = (uint8_t *)realloc(tight, expect);
                        if (p) { tight = p; tight_cap = expect; }
                    }
                    if (tight && cur_l <= tight_cap) {
                        memset(tight, 0, expect);
                        memcpy(tight, data, cur_l);
                        publish_frame(w, h, fmt, tight, expect, ++(*seq), (uint64_t)(ts > 0 ? ts : (LONGLONG)sw_now_ms() * 10000LL));
                        frames++;
                    }
                }
                IMFMediaBuffer_Unlock(mb);
            }
            IMFMediaBuffer_Release(mb);
        }
        IMFSample_Release(sample);

        uint64_t now = sw_now_ms();
        if (now - fps_t0 >= 500) {
            set_fps_atomic((float)frames * 1000.0f / (float)(now - fps_t0));
            frames = 0;
            fps_t0 = now;
        }
    }

    free(tight);
    IMFSourceReader_Release(reader);
    IMFMediaSource_Shutdown(src);
    IMFMediaSource_Release(src);
    return true;
}

static DWORD WINAPI video_thread_proc(LPVOID param) {
    (void)param;
    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    CoInitializeEx(NULL, COINIT_MULTITHREADED);
    MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET);

    uint64_t seq = 0;
    for (;;) {
        InterlockedExchange(&g_vid_switch, 0);
        char dev[512];
        EnterCriticalSection(&g_vid_cs);
        strncpy_s(dev, sizeof(dev), g_vid_desired, _TRUNCATE);
        strncpy_s(g_vid_active, sizeof(g_vid_active), dev, _TRUNCATE);
        LeaveCriticalSection(&g_vid_cs);

        if (dev[0] == '\0' || strcmp(dev, TEST_PATTERN_ID) == 0) {
            run_test_pattern(&seq);
        } else {
            if (!run_mf_capture(dev, &seq)) {
                InterlockedExchange(&g_vid_locked, 0);
                set_fps_atomic(0.0f);
                for (int i = 0; i < 10 && !InterlockedCompareExchange(&g_vid_switch, 0, 0); i++) {
                    Sleep(50);
                }
            }
        }
    }
    return 0;
}

void sw_video_init(void) {
    if (InterlockedCompareExchange(&g_vid_inited, 1, 0) == 0) {
        InitializeCriticalSection(&g_vid_cs);
        HANDLE th = CreateThread(NULL, 0, video_thread_proc, NULL, 0, NULL);
        if (th) CloseHandle(th);
    }
}

bool sw_video_copy_latest(SwVideoFrame *dst, uint64_t *io_last_seq) {
    sw_video_init();
    bool copied = false;
    EnterCriticalSection(&g_vid_cs);
    if (g_vid_latest.data && g_vid_latest.size > 0 &&
        (!io_last_seq || g_vid_latest.sequence != *io_last_seq)) {
        store_frame_data(dst, g_vid_latest.width, g_vid_latest.height, g_vid_latest.format,
                         g_vid_latest.data, g_vid_latest.size, g_vid_latest.sequence, g_vid_latest.timestamp_100ns);
        if (io_last_seq) *io_last_seq = g_vid_latest.sequence;
        copied = true;
    }
    LeaveCriticalSection(&g_vid_cs);
    return copied;
}

void sw_video_set_hot_rec_tap(bool active) {
    sw_video_init();
    EnterCriticalSection(&g_vid_cs);
    g_hot_head = 0;
    g_hot_tail = 0;
    g_hot_count = 0;
    InterlockedExchange(&g_hot_tap_active, active ? 1 : 0);
    LeaveCriticalSection(&g_vid_cs);
}

bool sw_video_pop_hot_frame(SwVideoFrame *dst) {
    sw_video_init();
    bool got = false;
    EnterCriticalSection(&g_vid_cs);
    if (g_hot_count > 0) {
        SwVideoFrame *src = &g_hot_q[g_hot_tail];
        store_frame_data(dst, src->width, src->height, src->format, src->data, src->size, src->sequence, src->timestamp_100ns);
        g_hot_tail = (g_hot_tail + 1u) % HOT_Q_CAP;
        g_hot_count--;
        got = true;
    }
    LeaveCriticalSection(&g_vid_cs);
    return got;
}

// ---- Public ABI ----
size_t studio_win_video_list_json(uint8_t *out, size_t cap) {
    sw_video_init();
    SwStrBuf sb;
    sw_sb_init(&sb, 512);
    sw_sb_append_str(&sb, "[");
    int emitted = 0;

    CoInitializeEx(NULL, COINIT_MULTITHREADED);
    if (SUCCEEDED(MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET))) {
        IMFAttributes *attrs = NULL;
        if (SUCCEEDED(MFCreateAttributes(&attrs, 1))) {
            IMFAttributes_SetGUID(attrs, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID);
            IMFActivate **devs = NULL;
            UINT32 count = 0;
            if (SUCCEEDED(MFEnumDeviceSources(attrs, &devs, &count)) && devs) {
                for (UINT32 i = 0; i < count; i++) {
                    char name[256] = {0}, id[512] = {0};
                    if (!get_activate_str(devs[i], &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, name, sizeof(name))) {
                        strncpy_s(name, sizeof(name), "Capture Device", _TRUNCATE);
                    }
                    if (!get_activate_str(devs[i], &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, id, sizeof(id))) {
                        strncpy_s(id, sizeof(id), name, _TRUNCATE);
                    }
                    if (emitted > 0) sw_sb_append_str(&sb, ",");
                    sw_sb_append_str(&sb, "{\"id\":");
                    sw_sb_append_json_str(&sb, id);
                    sw_sb_append_str(&sb, ",\"name\":");
                    sw_sb_append_json_str(&sb, name);
                    sw_sb_append_str(&sb, ",\"is_synthetic\":false}");
                    emitted++;
                    IMFActivate_Release(devs[i]);
                }
                CoTaskMemFree(devs);
            }
            IMFAttributes_Release(attrs);
        }
        MFShutdown();
    }

    if (emitted > 0) sw_sb_append_str(&sb, ",");
    sw_sb_append_str(&sb, "{\"id\":\"__test_pattern__\",\"name\":\"Test Pattern (1080p60)\",\"is_synthetic\":true}]");
    return sw_sb_finish_copy(&sb, out, cap);
}

uint32_t studio_win_video_select(const uint8_t *device_id, size_t len) {
    sw_video_init();
    char buf[512] = {0};
    size_t n = len < sizeof(buf) - 1 ? len : sizeof(buf) - 1;
    if (device_id && n > 0) memcpy(buf, device_id, n);
    buf[n] = '\0';
    EnterCriticalSection(&g_vid_cs);
    strncpy_s(g_vid_desired, sizeof(g_vid_desired), buf[0] ? buf : TEST_PATTERN_ID, _TRUNCATE);
    LeaveCriticalSection(&g_vid_cs);
    InterlockedExchange(&g_vid_switch, 1);
    return 1u;
}

size_t studio_win_video_active_id(uint8_t *out, size_t cap) {
    sw_video_init();
    char tmp[512];
    EnterCriticalSection(&g_vid_cs);
    strncpy_s(tmp, sizeof(tmp), g_vid_active, _TRUNCATE);
    LeaveCriticalSection(&g_vid_cs);
    return sw_copy_cstr(tmp, out, cap);
}

void studio_win_video_telemetry(float *out_fps, uint32_t *out_w, uint32_t *out_h, uint32_t *out_locked) {
    sw_video_init();
    if (out_fps) *out_fps = get_fps_atomic();
    if (out_w) *out_w = (uint32_t)InterlockedCompareExchange(&g_vid_w, 0, 0);
    if (out_h) *out_h = (uint32_t)InterlockedCompareExchange(&g_vid_h, 0, 0);
    if (out_locked) *out_locked = (uint32_t)InterlockedCompareExchange(&g_vid_locked, 0, 0);
}

size_t studio_win_video_pixel_format(uint8_t *out, size_t cap) {
    sw_video_init();
    char tmp[32];
    EnterCriticalSection(&g_vid_cs);
    strncpy_s(tmp, sizeof(tmp), g_vid_fmt, _TRUNCATE);
    LeaveCriticalSection(&g_vid_cs);
    return sw_copy_cstr(tmp, out, cap);
}

size_t studio_win_video_snapshot_rgba(uint8_t *out, size_t cap, uint32_t *out_w, uint32_t *out_h) {
    if (out_w) *out_w = 0;
    if (out_h) *out_h = 0;
    if (!out || cap == 0) return 0;
    SwVideoFrame f = {0};
    if (!sw_video_copy_latest(&f, NULL) || f.width == 0 || f.height == 0) {
        free(f.data);
        return 0;
    }
    size_t need = (size_t)f.width * f.height * 4u;
    if (out_w) *out_w = f.width;
    if (out_h) *out_h = f.height;
    size_t ret = 0;
    if (cap >= need) {
        if (f.format == SW_FMT_NV12) {
            sw_nv12_to_rgba(f.data, out, f.width, f.height);
            ret = need;
        } else if (f.format == SW_FMT_BGRA) {
            sw_bgra_to_rgba(f.data, out, f.width, f.height);
            ret = need;
        } else {
            memcpy(out, f.data, need);
            ret = need;
        }
    }
    free(f.data);
    return ret;
}

#endif // _WIN32
