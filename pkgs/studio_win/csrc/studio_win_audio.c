// Windows C23 WASAPI audio engine: dual outputs (User 1 direct + Studio Monitor capture-only),
// one-way Talkback with 5ms click-free gate & ducking, dedicated Hot Record input,
// and Full Record mixed tap (0.7 ducking + soft-clip).
#ifdef _WIN32

#include "studio_win_internal.h"

#include <initguid.h>
#include <mmdeviceapi.h>
#include <audioclient.h>
#include <functiondiscoverykeys_devpkey.h>
#include <ksmedia.h>

// Windows SDK mmdeviceapi.h / audioclient.h declare these EXTERN_C without
// providing definitions in uuid.lib for pure C builds.
static const GUID SW_CLSID_MMDeviceEnumerator = { 0xbcde0395u, 0xe52fu, 0x467cu, { 0x8eu, 0x3du, 0xc4u, 0x57u, 0x92u, 0x91u, 0x69u, 0x2eu } };
static const GUID SW_IID_IMMDeviceEnumerator  = { 0xa95664d2u, 0x9614u, 0x4f35u, { 0xa7u, 0x46u, 0xdeu, 0x8du, 0xb6u, 0x36u, 0x17u, 0xe6u } };
static const GUID SW_IID_IAudioClient         = { 0x1cb9ad4cu, 0xdbfau, 0x4c32u, { 0xb1u, 0x78u, 0xc2u, 0xf5u, 0x68u, 0xa7u, 0x03u, 0xb2u } };
static const GUID SW_IID_IAudioCaptureClient  = { 0xc8adbd64u, 0xe71eu, 0x48a0u, { 0xa4u, 0xdeu, 0x18u, 0x5cu, 0x39u, 0x5cu, 0xd3u, 0x17u } };
static const GUID SW_IID_IAudioRenderClient   = { 0xf294acfcu, 0x3146u, 0x4483u, { 0xa7u, 0xbfu, 0xadu, 0xdcu, 0xa7u, 0xc2u, 0x60u, 0xe2u } };

#define AUDIO_RATE 48000u
#define RB_FRAMES  16384u // stereo ring buffer capacity in frames (~340ms @ 48 kHz)

typedef struct {
    float data[RB_FRAMES * 2u];
    volatile LONG write_idx;
    volatile LONG read_idx;
} StereoRing;

static void rb_clear(StereoRing *rb) {
    InterlockedExchange(&rb->read_idx, 0);
    InterlockedExchange(&rb->write_idx, 0);
}

static void rb_push(StereoRing *rb, const float *stereo, size_t frames) {
    LONG w = rb->write_idx;
    LONG r = rb->read_idx;
    for (size_t i = 0; i < frames; i++) {
        LONG next = (w + 1) & (LONG)(RB_FRAMES - 1u);
        if (next == r) break; // drop oldest overflow rather than block
        rb->data[w * 2]     = stereo[i * 2];
        rb->data[w * 2 + 1] = stereo[i * 2 + 1];
        w = next;
    }
    InterlockedExchange(&rb->write_idx, w);
}

static size_t rb_pop(StereoRing *rb, float *out_stereo, size_t max_frames) {
    LONG r = rb->read_idx;
    LONG w = rb->write_idx;
    size_t got = 0;
    while (got < max_frames && r != w) {
        out_stereo[got * 2]     = rb->data[r * 2];
        out_stereo[got * 2 + 1] = rb->data[r * 2 + 1];
        r = (r + 1) & (LONG)(RB_FRAMES - 1u);
        got++;
    }
    InterlockedExchange(&rb->read_idx, r);
    return got;
}

float sw_soft_clip(float x) {
    float ax = fabsf(x);
    if (ax <= 0.9f) return x;
    float s = x >= 0.0f ? 1.0f : -1.0f;
    float excess = (ax - 0.9f) / 0.1f;
    return s * (0.9f + 0.1f * tanhf(excess));
}

void sw_resampler_init(SwResampler *r, uint32_t in_rate, uint32_t out_rate) {
    uint32_t ir = in_rate > 0 ? in_rate : 1u;
    uint32_t orate = out_rate > 0 ? out_rate : 1u;
    r->ratio = (double)ir / (double)orate;
    r->frac = 0.0;
    r->prev_l = 0.0f;
    r->prev_r = 0.0f;
    r->initialized = false;
    r->passthrough = (ir == orate);
}

static CRITICAL_SECTION g_aud_cs;
static volatile LONG g_aud_inited = 0;
static volatile LONG g_aud_cfg_rev = 1;

// Desired config
static char g_in_dev[256] = "";
static char g_u1_out[256] = "";
static char g_mon_out[256] = "";
static char g_tb_in[256] = "";
static char g_tb_out[256] = "";
static char g_rec_in[256] = "";

static volatile LONG g_passthrough = 0;
static volatile LONG g_gain_bits = 0x3F800000; // 1.0f
static volatile LONG g_muted = 0;
static volatile LONG g_mon_en = 0;
static volatile LONG g_mon_gain_bits = 0x3F800000;
static volatile LONG g_mon_muted = 0;
static volatile LONG g_tb_en = 0;
static volatile LONG g_tb_ptt_mode = 0;
static volatile LONG g_tb_ptt_held = 0;
static volatile LONG g_tb_gain_bits = 0x3F800000;
static volatile LONG g_tb_duck_bits = 0x3F000000; // 0.5f

static volatile LONG g_main_peak_bits = 0;
static volatile LONG g_tb_peak_bits = 0;
static volatile LONG g_tb_live_out = 0;

// Ring buffers feeding render & recorder taps
static StereoRing g_rb_main_to_u1;
static StereoRing g_rb_main_to_mon;
static StereoRing g_rb_tb_to_u1;
static StereoRing g_rb_tb_to_out;
static StereoRing g_rb_hot_rec;
static StereoRing g_rb_full_main;
static StereoRing g_rb_full_tb;
static volatile LONG g_hot_tap_on = 0;
static volatile LONG g_full_tap_on = 0;

static float atomic_get_f32(volatile LONG *p) {
    LONG b = InterlockedCompareExchange(p, 0, 0);
    float v = 0.0f;
    memcpy(&v, &b, sizeof(v));
    return v;
}

static void atomic_set_f32(volatile LONG *p, float v) {
    LONG b = 0;
    memcpy(&b, &v, sizeof(b));
    InterlockedExchange(p, b);
}

static bool tb_is_live(void) {
    if (g_tb_in[0] == '\0') return false;
    if (InterlockedCompareExchange(&g_tb_ptt_mode, 0, 0)) {
        return InterlockedCompareExchange(&g_tb_ptt_held, 0, 0) != 0;
    }
    return InterlockedCompareExchange(&g_tb_en, 0, 0) != 0;
}

static void copy_dev_str(char *dst, size_t cap, const uint8_t *src, size_t len) {
    size_t n = len < cap - 1 ? len : cap - 1;
    if (src && n > 0) memcpy(dst, src, n);
    dst[n] = '\0';
}

static size_t list_wasapi_json(EDataFlow flow, uint8_t *out, size_t cap) {
    SwStrBuf sb;
    sw_sb_init(&sb, 512);
    sw_sb_append_str(&sb, "[");
    int emitted = 0;

    CoInitializeEx(NULL, COINIT_MULTITHREADED);
    IMMDeviceEnumerator *en = NULL;
    if (SUCCEEDED(CoCreateInstance(&SW_CLSID_MMDeviceEnumerator, NULL, CLSCTX_ALL, &SW_IID_IMMDeviceEnumerator, (void **)&en)) && en) {
        char def_name[256] = {0};
        IMMDevice *def_dev = NULL;
        if (SUCCEEDED(IMMDeviceEnumerator_GetDefaultAudioEndpoint(en, flow, eConsole, &def_dev)) && def_dev) {
            IPropertyStore *ps = NULL;
            if (SUCCEEDED(IMMDevice_OpenPropertyStore(def_dev, STGM_READ, &ps)) && ps) {
                PROPVARIANT pv;
                PropVariantInit(&pv);
                if (SUCCEEDED(IPropertyStore_GetValue(ps, &PKEY_Device_FriendlyName, &pv)) && pv.vt == VT_LPWSTR && pv.pwszVal) {
                    size_t n = sw_wide_to_utf8(pv.pwszVal, (uint8_t *)def_name, sizeof(def_name) - 1);
                    def_name[n] = '\0';
                }
                PropVariantClear(&pv);
                IPropertyStore_Release(ps);
            }
            IMMDevice_Release(def_dev);
        }

        IMMDeviceCollection *col = NULL;
        if (SUCCEEDED(IMMDeviceEnumerator_EnumAudioEndpoints(en, flow, DEVICE_STATE_ACTIVE, &col)) && col) {
            UINT count = 0;
            IMMDeviceCollection_GetCount(col, &count);
            for (UINT i = 0; i < count; i++) {
                IMMDevice *dev = NULL;
                if (FAILED(IMMDeviceCollection_Item(col, i, &dev)) || !dev) continue;
                IPropertyStore *ps = NULL;
                char name[256] = {0};
                if (SUCCEEDED(IMMDevice_OpenPropertyStore(dev, STGM_READ, &ps)) && ps) {
                    PROPVARIANT pv;
                    PropVariantInit(&pv);
                    if (SUCCEEDED(IPropertyStore_GetValue(ps, &PKEY_Device_FriendlyName, &pv)) && pv.vt == VT_LPWSTR && pv.pwszVal) {
                        size_t n = sw_wide_to_utf8(pv.pwszVal, (uint8_t *)name, sizeof(name) - 1);
                        name[n] = '\0';
                    }
                    PropVariantClear(&pv);
                    IPropertyStore_Release(ps);
                }
                IMMDevice_Release(dev);
                if (name[0]) {
                    bool is_def = (def_name[0] && strcmp(name, def_name) == 0);
                    if (emitted > 0) sw_sb_append_str(&sb, ",");
                    sw_sb_append_str(&sb, "{\"name\":");
                    sw_sb_append_json_str(&sb, name);
                    sw_sb_append_str(&sb, is_def ? ",\"is_default\":true}" : ",\"is_default\":false}");
                    emitted++;
                }
            }
            IMMDeviceCollection_Release(col);
        }
        IMMDeviceEnumerator_Release(en);
    }
    sw_sb_append_str(&sb, "]");
    return sw_sb_finish_copy(&sb, out, cap);
}

static IMMDevice *find_wasapi_device(IMMDeviceEnumerator *en, EDataFlow flow, const char *target_name) {
    if (!target_name || target_name[0] == '\0') {
        IMMDevice *d = NULL;
        if (SUCCEEDED(IMMDeviceEnumerator_GetDefaultAudioEndpoint(en, flow, eConsole, &d))) return d;
        return NULL;
    }
    IMMDeviceCollection *col = NULL;
    if (FAILED(IMMDeviceEnumerator_EnumAudioEndpoints(en, flow, DEVICE_STATE_ACTIVE, &col)) || !col) return NULL;
    UINT count = 0;
    IMMDeviceCollection_GetCount(col, &count);
    IMMDevice *found = NULL;
    for (UINT i = 0; i < count; i++) {
        IMMDevice *dev = NULL;
        if (FAILED(IMMDeviceCollection_Item(col, i, &dev)) || !dev) continue;
        IPropertyStore *ps = NULL;
        char name[256] = {0};
        if (SUCCEEDED(IMMDevice_OpenPropertyStore(dev, STGM_READ, &ps)) && ps) {
            PROPVARIANT pv;
            PropVariantInit(&pv);
            if (SUCCEEDED(IPropertyStore_GetValue(ps, &PKEY_Device_FriendlyName, &pv)) && pv.vt == VT_LPWSTR && pv.pwszVal) {
                size_t n = sw_wide_to_utf8(pv.pwszVal, (uint8_t *)name, sizeof(name) - 1);
                name[n] = '\0';
            }
            PropVariantClear(&pv);
            IPropertyStore_Release(ps);
        }
        if (strcmp(name, target_name) == 0) {
            found = dev;
            break;
        }
        IMMDevice_Release(dev);
    }
    IMMDeviceCollection_Release(col);
    return found;
}

static void convert_to_stereo_f32(const BYTE *raw, UINT32 frames, const WAVEFORMATEX *wf, float *out_stereo) {
    WORD ch = wf->nChannels;
    bool is_float = (wf->wFormatTag == WAVE_FORMAT_IEEE_FLOAT);
    if (wf->wFormatTag == WAVE_FORMAT_EXTENSIBLE && wf->cbSize >= 22) {
        const WAVEFORMATEXTENSIBLE *wfe = (const WAVEFORMATEXTENSIBLE *)wf;
        is_float = IsEqualGUID(&wfe->SubFormat, &KSDATAFORMAT_SUBTYPE_IEEE_FLOAT);
    }
    for (UINT32 i = 0; i < frames; i++) {
        float l = 0.0f, r = 0.0f;
        if (is_float && wf->wBitsPerSample == 32) {
            const float *p = (const float *)raw + (size_t)i * ch;
            l = ch >= 1 ? p[0] : 0.0f;
            r = ch >= 2 ? p[1] : l;
        } else if (wf->wBitsPerSample == 16) {
            const int16_t *p = (const int16_t *)raw + (size_t)i * ch;
            l = ch >= 1 ? (float)p[0] / 32768.0f : 0.0f;
            r = ch >= 2 ? (float)p[1] / 32768.0f : l;
        } else if (wf->wBitsPerSample == 32) {
            const int32_t *p = (const int32_t *)raw + (size_t)i * ch;
            l = ch >= 1 ? (float)p[0] / 2147483648.0f : 0.0f;
            r = ch >= 2 ? (float)p[1] / 2147483648.0f : l;
        }
        out_stereo[i * 2] = l;
        out_stereo[i * 2 + 1] = r;
    }
}

static void write_stereo_f32_to_render(BYTE *dst, UINT32 frames, const WAVEFORMATEX *wf, const float *stereo) {
    WORD ch = wf->nChannels;
    bool is_float = (wf->wFormatTag == WAVE_FORMAT_IEEE_FLOAT);
    if (wf->wFormatTag == WAVE_FORMAT_EXTENSIBLE && wf->cbSize >= 22) {
        const WAVEFORMATEXTENSIBLE *wfe = (const WAVEFORMATEXTENSIBLE *)wf;
        is_float = IsEqualGUID(&wfe->SubFormat, &KSDATAFORMAT_SUBTYPE_IEEE_FLOAT);
    }
    if (is_float && wf->wBitsPerSample == 32) {
        float *p = (float *)dst;
        for (UINT32 i = 0; i < frames; i++) {
            float l = stereo[i * 2], r = stereo[i * 2 + 1];
            if (ch >= 1) p[i * ch] = l;
            if (ch >= 2) p[i * ch + 1] = r;
            for (WORD c = 2; c < ch; c++) p[i * ch + c] = 0.0f;
        }
    } else if (wf->wBitsPerSample == 16) {
        int16_t *p = (int16_t *)dst;
        for (UINT32 i = 0; i < frames; i++) {
            int16_t l = (int16_t)lroundf(fmaxf(-1.0f, fminf(1.0f, stereo[i * 2])) * 32767.0f);
            int16_t r = (int16_t)lroundf(fmaxf(-1.0f, fminf(1.0f, stereo[i * 2 + 1])) * 32767.0f);
            if (ch >= 1) p[i * ch] = l;
            if (ch >= 2) p[i * ch + 1] = r;
            for (WORD c = 2; c < ch; c++) p[i * ch + c] = 0;
        }
    } else {
        memset(dst, 0, (size_t)frames * wf->nBlockAlign);
    }
}

typedef enum {
    CAP_ROLE_MAIN = 0,
    CAP_ROLE_TALKBACK = 1,
    CAP_ROLE_RECORD = 2,
} CapRole;

typedef struct {
    CapRole role;
    char dev_name[256];
    volatile LONG *stop_flag;
} CapThreadArg;

static DWORD WINAPI cap_thread_proc(LPVOID lp) {
    CapThreadArg *arg = (CapThreadArg *)lp;
    CapRole role = arg->role;
    char dev_name[256];
    strncpy_s(dev_name, sizeof(dev_name), arg->dev_name, _TRUNCATE);
    volatile LONG *stop_flag = arg->stop_flag;
    free(arg);

    CoInitializeEx(NULL, COINIT_MULTITHREADED);
    IMMDeviceEnumerator *en = NULL;
    if (FAILED(CoCreateInstance(&SW_CLSID_MMDeviceEnumerator, NULL, CLSCTX_ALL, &SW_IID_IMMDeviceEnumerator, (void **)&en)) || !en) {
        return 0;
    }
    IMMDevice *dev = find_wasapi_device(en, eCapture, dev_name);
    IMMDeviceEnumerator_Release(en);
    if (!dev) return 0;

    IAudioClient *ac = NULL;
    HRESULT hr = IMMDevice_Activate(dev, &SW_IID_IAudioClient, CLSCTX_ALL, NULL, (void **)&ac);
    IMMDevice_Release(dev);
    if (FAILED(hr) || !ac) return 0;

    WAVEFORMATEX *wf = NULL;
    if (FAILED(IAudioClient_GetMixFormat(ac, &wf)) || !wf) {
        IAudioClient_Release(ac);
        return 0;
    }
    if (FAILED(IAudioClient_Initialize(ac, AUDCLNT_SHAREMODE_SHARED, 0, 200000, 0, wf, NULL))) {
        CoTaskMemFree(wf);
        IAudioClient_Release(ac);
        return 0;
    }
    IAudioCaptureClient *cc = NULL;
    if (FAILED(IAudioClient_GetService(ac, &SW_IID_IAudioCaptureClient, (void **)&cc)) || !cc) {
        CoTaskMemFree(wf);
        IAudioClient_Release(ac);
        return 0;
    }
    IAudioClient_Start(ac);

    SwResampler rs;
    sw_resampler_init(&rs, wf->nSamplesPerSec, AUDIO_RATE);
    float raw_stereo[4096 * 2];
    float res_stereo[8192 * 2];
    float peak_hold = 0.0f;

    while (!InterlockedCompareExchange(stop_flag, 0, 0)) {
        Sleep(5);
        UINT32 pkt = 0;
        while (SUCCEEDED(IAudioCaptureClient_GetNextPacketSize(cc, &pkt)) && pkt > 0) {
            BYTE *data = NULL;
            UINT32 frames = 0;
            DWORD flags = 0;
            if (FAILED(IAudioCaptureClient_GetBuffer(cc, &data, &frames, &flags, NULL, NULL))) break;
            UINT32 n = frames < 4096 ? frames : 4096;
            if (flags & AUDCLNT_BUFFERFLAGS_SILENT) {
                memset(raw_stereo, 0, (size_t)n * 2u * sizeof(float));
            } else {
                convert_to_stereo_f32(data, n, wf, raw_stereo);
            }
            IAudioCaptureClient_ReleaseBuffer(cc, frames);

            size_t out_n = 0;
            float block_peak = 0.0f;
            for (UINT32 i = 0; i < n && out_n < 8192; i++) {
                float l = raw_stereo[i * 2], r = raw_stereo[i * 2 + 1];
                float m = fmaxf(fabsf(l), fabsf(r));
                if (m > block_peak) block_peak = m;
                if (rs.passthrough) {
                    res_stereo[out_n * 2] = l;
                    res_stereo[out_n * 2 + 1] = r;
                    out_n++;
                } else {
                    if (!rs.initialized) {
                        rs.prev_l = l; rs.prev_r = r; rs.frac = rs.ratio; rs.initialized = true;
                        res_stereo[out_n * 2] = l; res_stereo[out_n * 2 + 1] = r; out_n++;
                    } else {
                        while (rs.frac < 1.0 && out_n < 8192) {
                            float t = (float)rs.frac;
                            res_stereo[out_n * 2]     = rs.prev_l + (l - rs.prev_l) * t;
                            res_stereo[out_n * 2 + 1] = rs.prev_r + (r - rs.prev_r) * t;
                            out_n++;
                            rs.frac += rs.ratio;
                        }
                        rs.frac -= 1.0;
                        rs.prev_l = l;
                        rs.prev_r = r;
                    }
                }
            }
            peak_hold = fmaxf(block_peak, peak_hold * 0.85f);

            if (role == CAP_ROLE_MAIN) {
                atomic_set_f32(&g_main_peak_bits, peak_hold);
                if (InterlockedCompareExchange(&g_passthrough, 0, 0)) rb_push(&g_rb_main_to_u1, res_stereo, out_n);
                if (InterlockedCompareExchange(&g_mon_en, 0, 0)) rb_push(&g_rb_main_to_mon, res_stereo, out_n);
                if (InterlockedCompareExchange(&g_full_tap_on, 0, 0)) rb_push(&g_rb_full_main, res_stereo, out_n);
                // If no dedicated record device is configured, main capture feeds hot record cleanly (still capture-only, NO talkback!)
                if (InterlockedCompareExchange(&g_hot_tap_on, 0, 0) && g_rec_in[0] == '\0') {
                    rb_push(&g_rb_hot_rec, res_stereo, out_n);
                }
            } else if (role == CAP_ROLE_TALKBACK) {
                atomic_set_f32(&g_tb_peak_bits, peak_hold);
                bool live = tb_is_live();
                InterlockedExchange(&g_tb_live_out, live ? 1 : 0);
                if (live) {
                    rb_push(&g_rb_tb_to_u1, res_stereo, out_n);
                    rb_push(&g_rb_tb_to_out, res_stereo, out_n);
                    if (InterlockedCompareExchange(&g_full_tap_on, 0, 0)) rb_push(&g_rb_full_tb, res_stereo, out_n);
                }
            } else if (role == CAP_ROLE_RECORD) {
                if (InterlockedCompareExchange(&g_hot_tap_on, 0, 0)) {
                    rb_push(&g_rb_hot_rec, res_stereo, out_n);
                }
            }
        }
    }

    IAudioClient_Stop(ac);
    IAudioCaptureClient_Release(cc);
    CoTaskMemFree(wf);
    IAudioClient_Release(ac);
    return 0;
}

typedef enum {
    REN_ROLE_USER1 = 0,
    REN_ROLE_MONITOR = 1,
    REN_ROLE_TB_SEPARATE = 2,
} RenRole;

typedef struct {
    RenRole role;
    char dev_name[256];
    volatile LONG *stop_flag;
} RenThreadArg;

static DWORD WINAPI ren_thread_proc(LPVOID lp) {
    RenThreadArg *arg = (RenThreadArg *)lp;
    RenRole role = arg->role;
    char dev_name[256];
    strncpy_s(dev_name, sizeof(dev_name), arg->dev_name, _TRUNCATE);
    volatile LONG *stop_flag = arg->stop_flag;
    free(arg);

    CoInitializeEx(NULL, COINIT_MULTITHREADED);
    IMMDeviceEnumerator *en = NULL;
    if (FAILED(CoCreateInstance(&SW_CLSID_MMDeviceEnumerator, NULL, CLSCTX_ALL, &SW_IID_IMMDeviceEnumerator, (void **)&en)) || !en) {
        return 0;
    }
    IMMDevice *dev = find_wasapi_device(en, eRender, dev_name);
    IMMDeviceEnumerator_Release(en);
    if (!dev) return 0;

    IAudioClient *ac = NULL;
    HRESULT hr = IMMDevice_Activate(dev, &SW_IID_IAudioClient, CLSCTX_ALL, NULL, (void **)&ac);
    IMMDevice_Release(dev);
    if (FAILED(hr) || !ac) return 0;

    WAVEFORMATEX *wf = NULL;
    if (FAILED(IAudioClient_GetMixFormat(ac, &wf)) || !wf) {
        IAudioClient_Release(ac);
        return 0;
    }
    if (FAILED(IAudioClient_Initialize(ac, AUDCLNT_SHAREMODE_SHARED, 0, 400000, 0, wf, NULL))) {
        CoTaskMemFree(wf);
        IAudioClient_Release(ac);
        return 0;
    }
    UINT32 buf_frames = 0;
    IAudioClient_GetBufferSize(ac, &buf_frames);
    IAudioRenderClient *rc = NULL;
    if (FAILED(IAudioClient_GetService(ac, &SW_IID_IAudioRenderClient, (void **)&rc)) || !rc) {
        CoTaskMemFree(wf);
        IAudioClient_Release(ac);
        return 0;
    }
    IAudioClient_Start(ac);

    float main_blk[2048 * 2];
    float tb_blk[2048 * 2];
    float out_blk[2048 * 2];
    float gate_env = 0.0f;
    float duck_env = 1.0f;
    const float ramp_step = 1.0f / (0.005f * (float)(wf->nSamplesPerSec > 0 ? wf->nSamplesPerSec : AUDIO_RATE));

    while (!InterlockedCompareExchange(stop_flag, 0, 0)) {
        UINT32 padding = 0;
        if (FAILED(IAudioClient_GetCurrentPadding(ac, &padding))) break;
        UINT32 avail = buf_frames > padding ? buf_frames - padding : 0;
        if (avail == 0) { Sleep(4); continue; }
        if (avail > 2048) avail = 2048;

        BYTE *dst = NULL;
        if (FAILED(IAudioRenderClient_GetBuffer(rc, avail, &dst)) || !dst) { Sleep(4); continue; }

        if (role == REN_ROLE_USER1) {
            size_t got_m = rb_pop(&g_rb_main_to_u1, main_blk, avail);
            size_t got_t = rb_pop(&g_rb_tb_to_u1, tb_blk, avail);
            bool main_ok = InterlockedCompareExchange(&g_passthrough, 0, 0) && !InterlockedCompareExchange(&g_muted, 0, 0);
            float main_g = main_ok ? atomic_get_f32(&g_gain_bits) : 0.0f;
            float tb_g = atomic_get_f32(&g_tb_gain_bits);
            float duck_target = tb_is_live() ? (1.0f - atomic_get_f32(&g_tb_duck_bits)) : 1.0f;
            if (duck_target < 0.05f) duck_target = 0.05f;
            bool tb_live = tb_is_live();

            for (UINT32 i = 0; i < avail; i++) {
                float ml = i < got_m ? main_blk[i * 2] : 0.0f;
                float mr = i < got_m ? main_blk[i * 2 + 1] : 0.0f;
                float tl = i < got_t ? tb_blk[i * 2] : 0.0f;
                float tr = i < got_t ? tb_blk[i * 2 + 1] : 0.0f;
                float target_gate = tb_live ? 1.0f : 0.0f;
                if (gate_env < target_gate) gate_env = fminf(target_gate, gate_env + ramp_step);
                else if (gate_env > target_gate) gate_env = fmaxf(target_gate, gate_env - ramp_step);
                if (duck_env < duck_target) duck_env = fminf(duck_target, duck_env + ramp_step);
                else if (duck_env > duck_target) duck_env = fmaxf(duck_target, duck_env - ramp_step);
                out_blk[i * 2]     = sw_soft_clip(ml * main_g * duck_env + tl * tb_g * gate_env);
                out_blk[i * 2 + 1] = sw_soft_clip(mr * main_g * duck_env + tr * tb_g * gate_env);
            }
        } else if (role == REN_ROLE_MONITOR) {
            // HARD INVARIANT: Studio Monitor (System 2) receives capture-only audio — NEVER Talkback!
            size_t got_m = rb_pop(&g_rb_main_to_mon, main_blk, avail);
            bool mon_ok = InterlockedCompareExchange(&g_mon_en, 0, 0) && !InterlockedCompareExchange(&g_mon_muted, 0, 0);
            float mon_g = mon_ok ? atomic_get_f32(&g_mon_gain_bits) : 0.0f;
            for (UINT32 i = 0; i < avail; i++) {
                float ml = i < got_m ? main_blk[i * 2] : 0.0f;
                float mr = i < got_m ? main_blk[i * 2 + 1] : 0.0f;
                out_blk[i * 2]     = sw_soft_clip(ml * mon_g);
                out_blk[i * 2 + 1] = sw_soft_clip(mr * mon_g);
            }
        } else {
            size_t got_t = rb_pop(&g_rb_tb_to_out, tb_blk, avail);
            float tb_g = atomic_get_f32(&g_tb_gain_bits);
            bool tb_live = tb_is_live();
            for (UINT32 i = 0; i < avail; i++) {
                float tl = i < got_t ? tb_blk[i * 2] : 0.0f;
                float tr = i < got_t ? tb_blk[i * 2 + 1] : 0.0f;
                float target_gate = tb_live ? 1.0f : 0.0f;
                if (gate_env < target_gate) gate_env = fminf(target_gate, gate_env + ramp_step);
                else if (gate_env > target_gate) gate_env = fmaxf(target_gate, gate_env - ramp_step);
                out_blk[i * 2]     = sw_soft_clip(tl * tb_g * gate_env);
                out_blk[i * 2 + 1] = sw_soft_clip(tr * tb_g * gate_env);
            }
        }

        write_stereo_f32_to_render(dst, avail, wf, out_blk);
        IAudioRenderClient_ReleaseBuffer(rc, avail, 0);
        Sleep(4);
    }

    IAudioClient_Stop(ac);
    IAudioRenderClient_Release(rc);
    CoTaskMemFree(wf);
    IAudioClient_Release(ac);
    return 0;
}

static volatile LONG g_stop_epoch[6] = {0};
static HANDLE g_threads[6] = {0};

static void stop_all_workers(void) {
    for (int i = 0; i < 6; i++) InterlockedExchange(&g_stop_epoch[i], 1);
    for (int i = 0; i < 6; i++) {
        if (g_threads[i]) {
            WaitForSingleObject(g_threads[i], 1500);
            CloseHandle(g_threads[i]);
            g_threads[i] = NULL;
        }
    }
    for (int i = 0; i < 6; i++) InterlockedExchange(&g_stop_epoch[i], 0);
}

static void spawn_cap(int slot, CapRole role, const char *name) {
    CapThreadArg *a = (CapThreadArg *)calloc(1, sizeof(*a));
    if (!a) return;
    a->role = role;
    strncpy_s(a->dev_name, sizeof(a->dev_name), name, _TRUNCATE);
    a->stop_flag = &g_stop_epoch[slot];
    g_threads[slot] = CreateThread(NULL, 0, cap_thread_proc, a, 0, NULL);
}

static void spawn_ren(int slot, RenRole role, const char *name) {
    RenThreadArg *a = (RenThreadArg *)calloc(1, sizeof(*a));
    if (!a) return;
    a->role = role;
    strncpy_s(a->dev_name, sizeof(a->dev_name), name, _TRUNCATE);
    a->stop_flag = &g_stop_epoch[slot];
    g_threads[slot] = CreateThread(NULL, 0, ren_thread_proc, a, 0, NULL);
}

static DWORD WINAPI audio_supervisor_proc(LPVOID param) {
    (void)param;
    LONG applied_rev = 0;
    for (;;) {
        LONG rev = InterlockedCompareExchange(&g_aud_cfg_rev, 0, 0);
        if (rev != applied_rev) {
            stop_all_workers();
            rb_clear(&g_rb_main_to_u1);
            rb_clear(&g_rb_main_to_mon);
            rb_clear(&g_rb_tb_to_u1);
            rb_clear(&g_rb_tb_to_out);

            char in_d[256], u1_o[256], mon_o[256], tb_i[256], tb_o[256], rec_i[256];
            EnterCriticalSection(&g_aud_cs);
            strncpy_s(in_d, sizeof(in_d), g_in_dev, _TRUNCATE);
            strncpy_s(u1_o, sizeof(u1_o), g_u1_out, _TRUNCATE);
            strncpy_s(mon_o, sizeof(mon_o), g_mon_out, _TRUNCATE);
            strncpy_s(tb_i, sizeof(tb_i), g_tb_in, _TRUNCATE);
            strncpy_s(tb_o, sizeof(tb_o), g_tb_out, _TRUNCATE);
            strncpy_s(rec_i, sizeof(rec_i), g_rec_in, _TRUNCATE);
            LeaveCriticalSection(&g_aud_cs);

            bool need_main = in_d[0] != '\0'
                || InterlockedCompareExchange(&g_passthrough, 0, 0) != 0
                || InterlockedCompareExchange(&g_mon_en, 0, 0) != 0
                || InterlockedCompareExchange(&g_hot_tap_on, 0, 0) != 0
                || InterlockedCompareExchange(&g_full_tap_on, 0, 0) != 0;
            if (need_main) spawn_cap(0, CAP_ROLE_MAIN, in_d);
            if (tb_i[0]) spawn_cap(1, CAP_ROLE_TALKBACK, tb_i);
            if (rec_i[0] && _stricmp(rec_i, in_d) != 0) spawn_cap(2, CAP_ROLE_RECORD, rec_i);

            char def_out[256] = {0};
            if (u1_o[0] == '\0' || mon_o[0] == '\0' || tb_o[0] == '\0') {
                CoInitializeEx(NULL, COINIT_MULTITHREADED);
                IMMDeviceEnumerator *en = NULL;
                if (SUCCEEDED(CoCreateInstance(&SW_CLSID_MMDeviceEnumerator, NULL, CLSCTX_ALL, &SW_IID_IMMDeviceEnumerator, (void **)&en)) && en) {
                    IMMDevice *dd = NULL;
                    if (SUCCEEDED(IMMDeviceEnumerator_GetDefaultAudioEndpoint(en, eRender, eConsole, &dd)) && dd) {
                        IPropertyStore *ps = NULL;
                        if (SUCCEEDED(IMMDevice_OpenPropertyStore(dd, STGM_READ, &ps)) && ps) {
                            PROPVARIANT pv;
                            PropVariantInit(&pv);
                            if (SUCCEEDED(IPropertyStore_GetValue(ps, &PKEY_Device_FriendlyName, &pv)) && pv.vt == VT_LPWSTR && pv.pwszVal) {
                                size_t n = sw_wide_to_utf8(pv.pwszVal, (uint8_t *)def_out, sizeof(def_out) - 1);
                                def_out[n] = '\0';
                            }
                            PropVariantClear(&pv);
                            IPropertyStore_Release(ps);
                        }
                        IMMDevice_Release(dd);
                    }
                    IMMDeviceEnumerator_Release(en);
                }
            }
            const char *eff_u1 = u1_o[0] ? u1_o : def_out;
            const char *eff_mon = mon_o[0] ? mon_o : def_out;

            if (InterlockedCompareExchange(&g_passthrough, 0, 0) || tb_i[0]) {
                spawn_ren(3, REN_ROLE_USER1, u1_o);
            }
            // Deduplicate Studio Monitor if it resolves to the same device as User 1 output.
            bool mon_same = (eff_mon[0] && eff_u1[0] && _stricmp(eff_mon, eff_u1) == 0);
            if (!mon_same && mon_o[0] == '\0' && u1_o[0] == '\0') mon_same = true;
            if (InterlockedCompareExchange(&g_mon_en, 0, 0) && !mon_same) {
                spawn_ren(4, REN_ROLE_MONITOR, mon_o);
            }
            bool tb_sep = (tb_o[0] && _stricmp(tb_o, eff_u1) != 0);
            if (tb_i[0] && tb_sep) {
                spawn_ren(5, REN_ROLE_TB_SEPARATE, tb_o);
            }
            applied_rev = rev;
        }
        Sleep(50);
    }
    return 0;
}

void sw_audio_init(void) {
    if (InterlockedCompareExchange(&g_aud_inited, 1, 0) == 0) {
        InitializeCriticalSection(&g_aud_cs);
        HANDLE th = CreateThread(NULL, 0, audio_supervisor_proc, NULL, 0, NULL);
        if (th) CloseHandle(th);
    }
}

void sw_audio_set_hot_rec_tap(bool active) {
    rb_clear(&g_rb_hot_rec);
    InterlockedExchange(&g_hot_tap_on, active ? 1 : 0);
    if (active && g_threads[0] == NULL) InterlockedIncrement(&g_aud_cfg_rev);
}

void sw_audio_set_full_rec_tap(bool active) {
    rb_clear(&g_rb_full_main);
    rb_clear(&g_rb_full_tb);
    InterlockedExchange(&g_full_tap_on, active ? 1 : 0);
    if (active && g_threads[0] == NULL) InterlockedIncrement(&g_aud_cfg_rev);
}

size_t sw_audio_pop_hot_frames(float *dst_stereo, size_t max_frames, uint32_t *out_rate) {
    if (out_rate) *out_rate = AUDIO_RATE;
    return rb_pop(&g_rb_hot_rec, dst_stereo, max_frames);
}

size_t sw_audio_pop_full_frames(float *dst_stereo, size_t max_frames, uint32_t *out_rate) {
    if (out_rate) *out_rate = AUDIO_RATE;
    float m[2048 * 2];
    float t[2048 * 2];
    size_t want = max_frames < 2048 ? max_frames : 2048;
    size_t gm = rb_pop(&g_rb_full_main, m, want);
    size_t gt = rb_pop(&g_rb_full_tb, t, want);
    size_t n = gm > gt ? gm : gt;
    float duck = gt > 0 ? 0.7f : 1.0f;
    for (size_t i = 0; i < n; i++) {
        float ml = i < gm ? m[i * 2] : 0.0f;
        float mr = i < gm ? m[i * 2 + 1] : 0.0f;
        float tl = i < gt ? t[i * 2] : 0.0f;
        float tr = i < gt ? t[i * 2 + 1] : 0.0f;
        dst_stereo[i * 2]     = sw_soft_clip(ml * duck + tl);
        dst_stereo[i * 2 + 1] = sw_soft_clip(mr * duck + tr);
    }
    return n;
}

// ---- Public ABI ----
size_t studio_win_audio_inputs_json(uint8_t *out, size_t cap) {
    sw_audio_init();
    return list_wasapi_json(eCapture, out, cap);
}

size_t studio_win_audio_outputs_json(uint8_t *out, size_t cap) {
    sw_audio_init();
    return list_wasapi_json(eRender, out, cap);
}

void studio_win_audio_configure(
    const uint8_t *input, size_t input_len,
    const uint8_t *user1_out, size_t user1_out_len,
    uint32_t passthrough, float gain, uint32_t muted,
    const uint8_t *mon_out, size_t mon_out_len,
    uint32_t mon_enabled, float mon_gain, uint32_t mon_muted
) {
    sw_audio_init();
    atomic_set_f32(&g_gain_bits, gain);
    InterlockedExchange(&g_muted, muted ? 1 : 0);
    atomic_set_f32(&g_mon_gain_bits, mon_gain);
    InterlockedExchange(&g_mon_muted, mon_muted ? 1 : 0);

    bool need_restart = false;
    char ni[256], nu[256], nm[256];
    copy_dev_str(ni, sizeof(ni), input, input_len);
    copy_dev_str(nu, sizeof(nu), user1_out, user1_out_len);
    copy_dev_str(nm, sizeof(nm), mon_out, mon_out_len);

    EnterCriticalSection(&g_aud_cs);
    if (strcmp(g_in_dev, ni) != 0 || strcmp(g_u1_out, nu) != 0 || strcmp(g_mon_out, nm) != 0 ||
        InterlockedCompareExchange(&g_passthrough, 0, 0) != (LONG)(passthrough ? 1 : 0) ||
        InterlockedCompareExchange(&g_mon_en, 0, 0) != (LONG)(mon_enabled ? 1 : 0)) {
        strncpy_s(g_in_dev, sizeof(g_in_dev), ni, _TRUNCATE);
        strncpy_s(g_u1_out, sizeof(g_u1_out), nu, _TRUNCATE);
        strncpy_s(g_mon_out, sizeof(g_mon_out), nm, _TRUNCATE);
        InterlockedExchange(&g_passthrough, passthrough ? 1 : 0);
        InterlockedExchange(&g_mon_en, mon_enabled ? 1 : 0);
        need_restart = true;
    }
    LeaveCriticalSection(&g_aud_cs);
    if (need_restart) InterlockedIncrement(&g_aud_cfg_rev);
}

void studio_win_talkback_configure(
    const uint8_t *input, size_t input_len,
    const uint8_t *output, size_t output_len,
    uint32_t enabled, uint32_t ptt_mode, float gain, float ducking
) {
    sw_audio_init();
    atomic_set_f32(&g_tb_gain_bits, gain);
    atomic_set_f32(&g_tb_duck_bits, ducking);
    InterlockedExchange(&g_tb_en, enabled ? 1 : 0);
    InterlockedExchange(&g_tb_ptt_mode, ptt_mode ? 1 : 0);

    bool need_restart = false;
    char ti[256], to[256];
    copy_dev_str(ti, sizeof(ti), input, input_len);
    copy_dev_str(to, sizeof(to), output, output_len);
    EnterCriticalSection(&g_aud_cs);
    if (strcmp(g_tb_in, ti) != 0 || strcmp(g_tb_out, to) != 0) {
        strncpy_s(g_tb_in, sizeof(g_tb_in), ti, _TRUNCATE);
        strncpy_s(g_tb_out, sizeof(g_tb_out), to, _TRUNCATE);
        need_restart = true;
    }
    InterlockedExchange(&g_tb_live_out, tb_is_live() ? 1 : 0);
    LeaveCriticalSection(&g_aud_cs);
    if (need_restart) InterlockedIncrement(&g_aud_cfg_rev);
}

void studio_win_talkback_set_ptt(uint32_t held) {
    InterlockedExchange(&g_tb_ptt_held, held ? 1 : 0);
    InterlockedExchange(&g_tb_live_out, tb_is_live() ? 1 : 0);
}

void studio_win_record_audio_input(const uint8_t *input, size_t input_len) {
    sw_audio_init();
    char ri[256];
    copy_dev_str(ri, sizeof(ri), input, input_len);
    bool need_restart = false;
    EnterCriticalSection(&g_aud_cs);
    if (strcmp(g_rec_in, ri) != 0) {
        strncpy_s(g_rec_in, sizeof(g_rec_in), ri, _TRUNCATE);
        need_restart = true;
    }
    LeaveCriticalSection(&g_aud_cs);
    if (need_restart) InterlockedIncrement(&g_aud_cfg_rev);
}

void studio_win_audio_peaks(float *out_main_peak, float *out_tb_peak, uint32_t *out_tb_live) {
    if (out_main_peak) *out_main_peak = atomic_get_f32(&g_main_peak_bits);
    if (out_tb_peak) *out_tb_peak = atomic_get_f32(&g_tb_peak_bits);
    if (out_tb_live) *out_tb_live = (uint32_t)InterlockedCompareExchange(&g_tb_live_out, 0, 0);
}

#endif // _WIN32
