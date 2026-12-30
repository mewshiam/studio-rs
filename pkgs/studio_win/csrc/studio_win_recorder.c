// Windows C23 dual recorder: Media Foundation IMFSinkWriter (H.264 8 Mbps + AAC 48 kHz MP4)
// plus 16 kHz mono PCM WAV writer for Whisper transcription.
// Supports simultaneous HotRecorder (raw video + capture-only audio) and FullRecorder (composited + mixed).
#ifdef _WIN32

#include "studio_win_internal.h"

#include <mfapi.h>
#include <mfidl.h>
#include <mfreadwrite.h>
#include <objbase.h>

#define WHISPER_RATE 16000u

typedef struct {
    FILE *f;
    uint64_t samples;
    SwResampler rs;
} SwWavWriter;

static bool wav_open(SwWavWriter *w, const wchar_t *path, uint32_t in_rate) {
    memset(w, 0, sizeof(*w));
    if (_wfopen_s(&w->f, path, L"wb") != 0 || !w->f) return false;
    uint8_t zero[44] = {0};
    fwrite(zero, 1, 44, w->f);
    sw_resampler_init(&w->rs, in_rate, WHISPER_RATE);
    return true;
}

static void wav_push_stereo(SwWavWriter *w, const float *stereo, size_t frames) {
    if (!w->f) return;
    int16_t pcm[2048];
    size_t pn = 0;
    for (size_t i = 0; i < frames; i++) {
        float mono = (stereo[i * 2] + stereo[i * 2 + 1]) * 0.5f;
        if (w->rs.passthrough) {
            float c = mono < -1.0f ? -1.0f : (mono > 1.0f ? 1.0f : mono);
            pcm[pn++] = (int16_t)lroundf(c * 32767.0f);
            w->samples++;
        } else if (!w->rs.initialized) {
            w->rs.prev_l = mono;
            w->rs.frac = w->rs.ratio;
            w->rs.initialized = true;
            float c = mono < -1.0f ? -1.0f : (mono > 1.0f ? 1.0f : mono);
            pcm[pn++] = (int16_t)lroundf(c * 32767.0f);
            w->samples++;
        } else {
            while (w->rs.frac < 1.0) {
                float t = (float)w->rs.frac;
                float s = w->rs.prev_l + (mono - w->rs.prev_l) * t;
                float c = s < -1.0f ? -1.0f : (s > 1.0f ? 1.0f : s);
                pcm[pn++] = (int16_t)lroundf(c * 32767.0f);
                w->samples++;
                w->rs.frac += w->rs.ratio;
                if (pn >= 2048) { fwrite(pcm, 2, pn, w->f); pn = 0; }
            }
            w->rs.frac -= 1.0;
            w->rs.prev_l = mono;
        }
        if (pn >= 2048) { fwrite(pcm, 2, pn, w->f); pn = 0; }
    }
    if (pn > 0) fwrite(pcm, 2, pn, w->f);
}

static void wav_close(SwWavWriter *w) {
    if (!w->f) return;
    uint32_t data_bytes = (uint32_t)((w->samples * 2ULL) > 0xFFFFFFDAULL ? 0xFFFFFFDAULL : (w->samples * 2ULL));
    uint32_t riff_size = data_bytes + 36u;
    uint8_t hdr[44];
    memcpy(hdr + 0, "RIFF", 4);
    memcpy(hdr + 4, &riff_size, 4);
    memcpy(hdr + 8, "WAVE", 4);
    memcpy(hdr + 12, "fmt ", 4);
    uint32_t fmt_sz = 16u; uint16_t pcm_fmt = 1u, ch = 1u, align = 2u, bps = 16u;
    uint32_t rate = WHISPER_RATE, byte_rate = WHISPER_RATE * 2u;
    memcpy(hdr + 16, &fmt_sz, 4);
    memcpy(hdr + 20, &pcm_fmt, 2);
    memcpy(hdr + 22, &ch, 2);
    memcpy(hdr + 24, &rate, 4);
    memcpy(hdr + 28, &byte_rate, 4);
    memcpy(hdr + 32, &align, 2);
    memcpy(hdr + 34, &bps, 2);
    memcpy(hdr + 36, "data", 4);
    memcpy(hdr + 40, &data_bytes, 4);
    fseek(w->f, 0, SEEK_SET);
    fwrite(hdr, 1, 44, w->f);
    fclose(w->f);
    w->f = NULL;
}

typedef struct {
    IMFSinkWriter *writer;
    DWORD video_stream;
    DWORD audio_stream;
    uint32_t width;
    uint32_t height;
    uint32_t fps;
    uint64_t start_100ns;
    int64_t audio_cursor_100ns;
    bool has_audio;
    bool mf_ready;
} SwMp4Writer;

static bool mp4_open(SwMp4Writer *m, const wchar_t *path, uint32_t w, uint32_t h, uint32_t fps) {
    memset(m, 0, sizeof(*m));
    w &= ~1u; h &= ~1u;
    if (w == 0 || h == 0) return false;
    m->width = w; m->height = h; m->fps = fps > 0 ? fps : 30u;

    IMFAttributes *attrs = NULL;
    MFCreateAttributes(&attrs, 1);
    if (attrs) IMFAttributes_SetUINT32(attrs, &MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, TRUE);
    HRESULT hr = MFCreateSinkWriterFromURL(path, NULL, attrs, &m->writer);
    if (attrs) IMFAttributes_Release(attrs);
    if (FAILED(hr) || !m->writer) return false;

    // Output video: H.264 8 Mbps
    IMFMediaType *vout = NULL;
    MFCreateMediaType(&vout);
    IMFMediaType_SetGUID(vout, &MF_MT_MAJOR_TYPE, &MFMediaType_Video);
    IMFMediaType_SetGUID(vout, &MF_MT_SUBTYPE, &MFVideoFormat_H264);
    IMFMediaType_SetUINT32(vout, &MF_MT_AVG_BITRATE, 8000000u);
    IMFMediaType_SetUINT32(vout, &MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive);
    IMFMediaType_SetUINT64(vout, &MF_MT_FRAME_SIZE, ((UINT64)w << 32) | h);
    IMFMediaType_SetUINT64(vout, &MF_MT_FRAME_RATE, ((UINT64)m->fps << 32) | 1u);
    IMFMediaType_SetUINT64(vout, &MF_MT_PIXEL_ASPECT_RATIO, ((UINT64)1u << 32) | 1u);
    hr = IMFSinkWriter_AddStream(m->writer, vout, &m->video_stream);
    IMFMediaType_Release(vout);
    if (FAILED(hr)) { IMFSinkWriter_Release(m->writer); m->writer = NULL; return false; }

    IMFMediaType *vin = NULL;
    MFCreateMediaType(&vin);
    IMFMediaType_SetGUID(vin, &MF_MT_MAJOR_TYPE, &MFMediaType_Video);
    IMFMediaType_SetGUID(vin, &MF_MT_SUBTYPE, &MFVideoFormat_NV12);
    IMFMediaType_SetUINT32(vin, &MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive);
    IMFMediaType_SetUINT64(vin, &MF_MT_FRAME_SIZE, ((UINT64)w << 32) | h);
    IMFMediaType_SetUINT64(vin, &MF_MT_FRAME_RATE, ((UINT64)m->fps << 32) | 1u);
    IMFMediaType_SetUINT64(vin, &MF_MT_PIXEL_ASPECT_RATIO, ((UINT64)1u << 32) | 1u);
    hr = IMFSinkWriter_SetInputMediaType(m->writer, m->video_stream, vin, NULL);
    IMFMediaType_Release(vin);
    if (FAILED(hr)) { IMFSinkWriter_Release(m->writer); m->writer = NULL; return false; }

    // Output audio: AAC 48 kHz stereo 192 kbps (optional fallback if unsupported)
    IMFMediaType *aout = NULL;
    if (SUCCEEDED(MFCreateMediaType(&aout))) {
        IMFMediaType_SetGUID(aout, &MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
        IMFMediaType_SetGUID(aout, &MF_MT_SUBTYPE, &MFAudioFormat_AAC);
        IMFMediaType_SetUINT32(aout, &MF_MT_AUDIO_BITS_PER_SAMPLE, 16u);
        IMFMediaType_SetUINT32(aout, &MF_MT_AUDIO_SAMPLES_PER_SECOND, 48000u);
        IMFMediaType_SetUINT32(aout, &MF_MT_AUDIO_NUM_CHANNELS, 2u);
        IMFMediaType_SetUINT32(aout, &MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24000u);
        if (SUCCEEDED(IMFSinkWriter_AddStream(m->writer, aout, &m->audio_stream))) {
            IMFMediaType *ain = NULL;
            if (SUCCEEDED(MFCreateMediaType(&ain))) {
                IMFMediaType_SetGUID(ain, &MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
                IMFMediaType_SetGUID(ain, &MF_MT_SUBTYPE, &MFAudioFormat_PCM);
                IMFMediaType_SetUINT32(ain, &MF_MT_AUDIO_BITS_PER_SAMPLE, 16u);
                IMFMediaType_SetUINT32(ain, &MF_MT_AUDIO_SAMPLES_PER_SECOND, 48000u);
                IMFMediaType_SetUINT32(ain, &MF_MT_AUDIO_NUM_CHANNELS, 2u);
                IMFMediaType_SetUINT32(ain, &MF_MT_AUDIO_BLOCK_ALIGNMENT, 4u);
                IMFMediaType_SetUINT32(ain, &MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 48000u * 4u);
                if (SUCCEEDED(IMFSinkWriter_SetInputMediaType(m->writer, m->audio_stream, ain, NULL))) {
                    m->has_audio = true;
                }
                IMFMediaType_Release(ain);
            }
        }
        IMFMediaType_Release(aout);
    }

    if (FAILED(IMFSinkWriter_BeginWriting(m->writer))) {
        IMFSinkWriter_Release(m->writer);
        m->writer = NULL;
        return false;
    }
    m->mf_ready = true;
    return true;
}

static void mp4_write_nv12(SwMp4Writer *m, const uint8_t *nv12, size_t len, int64_t ts_100ns) {
    if (!m->writer) return;
    IMFMediaBuffer *mb = NULL;
    if (FAILED(MFCreateMemoryBuffer((DWORD)len, &mb)) || !mb) return;
    BYTE *dst = NULL;
    if (SUCCEEDED(IMFMediaBuffer_Lock(mb, &dst, NULL, NULL))) {
        memcpy(dst, nv12, len);
        IMFMediaBuffer_Unlock(mb);
        IMFMediaBuffer_SetCurrentLength(mb, (DWORD)len);
    }
    IMFSample *sample = NULL;
    if (SUCCEEDED(MFCreateSample(&sample)) && sample) {
        IMFSample_AddBuffer(sample, mb);
        IMFSample_SetSampleTime(sample, ts_100ns);
        IMFSample_SetSampleDuration(sample, (LONGLONG)(10000000ULL / m->fps));
        IMFSinkWriter_WriteSample(m->writer, m->video_stream, sample);
        IMFSample_Release(sample);
    }
    IMFMediaBuffer_Release(mb);
}

static void mp4_write_audio_f32(SwMp4Writer *m, const float *stereo, size_t frames) {
    if (!m->writer || !m->has_audio || frames == 0) return;
    DWORD bytes = (DWORD)(frames * 4u);
    IMFMediaBuffer *mb = NULL;
    if (FAILED(MFCreateMemoryBuffer(bytes, &mb)) || !mb) return;
    BYTE *dst = NULL;
    if (SUCCEEDED(IMFMediaBuffer_Lock(mb, &dst, NULL, NULL))) {
        int16_t *p = (int16_t *)dst;
        for (size_t i = 0; i < frames * 2u; i++) {
            float v = stereo[i] < -1.0f ? -1.0f : (stereo[i] > 1.0f ? 1.0f : stereo[i]);
            p[i] = (int16_t)lroundf(v * 32767.0f);
        }
        IMFMediaBuffer_Unlock(mb);
        IMFMediaBuffer_SetCurrentLength(mb, bytes);
    }
    IMFSample *sample = NULL;
    if (SUCCEEDED(MFCreateSample(&sample)) && sample) {
        IMFSample_AddBuffer(sample, mb);
        LONGLONG dur = (LONGLONG)((uint64_t)frames * 10000000ULL / 48000ULL);
        IMFSample_SetSampleTime(sample, m->audio_cursor_100ns);
        IMFSample_SetSampleDuration(sample, dur);
        m->audio_cursor_100ns += dur;
        IMFSinkWriter_WriteSample(m->writer, m->audio_stream, sample);
        IMFSample_Release(sample);
    }
    IMFMediaBuffer_Release(mb);
}

static void mp4_close(SwMp4Writer *m) {
    if (!m->writer) return;
    IMFSinkWriter_Finalize(m->writer);
    IMFSinkWriter_Release(m->writer);
    m->writer = NULL;
    m->mf_ready = false;
}

// ---- Recorder State ----
static CRITICAL_SECTION g_rec_cs;
static volatile LONG g_rec_inited = 0;

// Hot recorder
static volatile LONG g_hot_active = 0;
static volatile LONG g_hot_stop = 0;
static uint64_t g_hot_start_ms = 0;
static HANDLE g_hot_thread = NULL;
static char g_hot_mp4_path[512] = "";
static char g_hot_wav_path[512] = "";
static bool g_hot_done_ready = false;
static char g_hot_done_mp4[512] = "";
static char g_hot_done_wav[512] = "";
static float g_hot_done_dur = 0.0f;

// Full recorder
static volatile LONG g_full_active = 0;
static volatile LONG g_full_stop = 0;
static uint64_t g_full_start_ms = 0;
static HANDLE g_full_thread = NULL;
static char g_full_mp4_path[512] = "";
static char g_full_status[160] = "";
static char g_full_last[512] = "";
static SwVideoFrame g_full_pending = {0};
static bool g_full_has_pending = false;

static DWORD WINAPI hot_rec_proc(LPVOID lp) {
    (void)lp;
    CoInitializeEx(NULL, COINIT_MULTITHREADED);
    MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET);

    wchar_t wmp4[512], wwav[512];
    EnterCriticalSection(&g_rec_cs);
    sw_utf8_to_wide((const uint8_t *)g_hot_mp4_path, strlen(g_hot_mp4_path), wmp4, 512);
    sw_utf8_to_wide((const uint8_t *)g_hot_wav_path, strlen(g_hot_wav_path), wwav, 512);
    LeaveCriticalSection(&g_rec_cs);

    SwWavWriter wav;
    wav_open(&wav, wwav, 48000u);
    SwMp4Writer mp4 = {0};
    bool mp4_tried = false;
    SwVideoFrame f = {0};
    uint8_t *nv12_tmp = NULL;
    size_t nv12_cap = 0;
    float aud[2048 * 2];
    uint64_t t0 = sw_now_ms();

    sw_video_set_hot_rec_tap(true);
    sw_audio_set_hot_rec_tap(true);

    while (!InterlockedCompareExchange(&g_hot_stop, 0, 0)) {
        bool did_work = false;
        while (sw_video_pop_hot_frame(&f)) {
            did_work = true;
            uint32_t ew = f.width & ~1u, eh = f.height & ~1u;
            if (!mp4_tried && ew > 0 && eh > 0) {
                mp4_tried = true;
                mp4_open(&mp4, wmp4, ew, eh, 60u);
            }
            if (mp4.mf_ready) {
                size_t nv_sz = (size_t)ew * eh * 3u / 2u;
                int64_t ts = (int64_t)(sw_now_ms() - t0) * 10000LL;
                if (f.format == SW_FMT_NV12 && f.width == ew && f.height == eh) {
                    mp4_write_nv12(&mp4, f.data, nv_sz, ts);
                } else {
                    if (nv_sz > nv12_cap) {
                        uint8_t *p = (uint8_t *)realloc(nv12_tmp, nv_sz);
                        if (p) { nv12_tmp = p; nv12_cap = nv_sz; }
                    }
                    if (nv12_tmp) {
                        if (f.format == SW_FMT_BGRA) sw_bgra_to_nv12(f.data, nv12_tmp, f.width, f.height);
                        else sw_rgba_to_nv12(f.data, nv12_tmp, f.width, f.height);
                        mp4_write_nv12(&mp4, nv12_tmp, nv_sz, ts);
                    }
                }
            }
        }
        uint32_t arate = 48000u;
        size_t af = sw_audio_pop_hot_frames(aud, 2048, &arate);
        if (af > 0) {
            did_work = true;
            wav_push_stereo(&wav, aud, af);
            if (mp4.mf_ready) mp4_write_audio_f32(&mp4, aud, af);
        }
        if (!did_work) Sleep(4);
    }

    sw_video_set_hot_rec_tap(false);
    sw_audio_set_hot_rec_tap(false);
    wav_close(&wav);
    mp4_close(&mp4);
    free(nv12_tmp);
    free(f.data);
    MFShutdown();

    float dur = (float)(sw_now_ms() - t0) / 1000.0f;
    EnterCriticalSection(&g_rec_cs);
    strncpy_s(g_hot_done_mp4, sizeof(g_hot_done_mp4), g_hot_mp4_path, _TRUNCATE);
    strncpy_s(g_hot_done_wav, sizeof(g_hot_done_wav), g_hot_wav_path, _TRUNCATE);
    g_hot_done_dur = dur;
    g_hot_done_ready = true;
    LeaveCriticalSection(&g_rec_cs);
    InterlockedExchange(&g_hot_active, 0);
    return 0;
}

static DWORD WINAPI full_rec_proc(LPVOID lp) {
    (void)lp;
    CoInitializeEx(NULL, COINIT_MULTITHREADED);
    MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET);

    wchar_t wmp4[512];
    EnterCriticalSection(&g_rec_cs);
    sw_utf8_to_wide((const uint8_t *)g_full_mp4_path, strlen(g_full_mp4_path), wmp4, 512);
    strncpy_s(g_full_status, sizeof(g_full_status), "Recording (H.264/AAC)", _TRUNCATE);
    LeaveCriticalSection(&g_rec_cs);

    SwMp4Writer mp4 = {0};
    bool mp4_tried = false;
    SwVideoFrame f = {0};
    uint8_t *nv12_tmp = NULL;
    size_t nv12_cap = 0;
    float aud[2048 * 2];
    uint64_t t0 = sw_now_ms();
    uint64_t next_vid = t0;

    sw_audio_set_full_rec_tap(true);

    while (!InterlockedCompareExchange(&g_full_stop, 0, 0)) {
        uint64_t now = sw_now_ms();
        if (now >= next_vid) {
            bool got = false;
            EnterCriticalSection(&g_rec_cs);
            if (g_full_has_pending && g_full_pending.data && g_full_pending.size > 0) {
                if (g_full_pending.size > f.cap) {
                    uint8_t *p = (uint8_t *)realloc(f.data, g_full_pending.size);
                    if (p) { f.data = p; f.cap = g_full_pending.size; }
                }
                if (f.data) {
                    memcpy(f.data, g_full_pending.data, g_full_pending.size);
                    f.width = g_full_pending.width;
                    f.height = g_full_pending.height;
                    f.size = g_full_pending.size;
                    got = true;
                }
                g_full_has_pending = false;
            }
            LeaveCriticalSection(&g_rec_cs);
            if (got) {
                uint32_t ew = f.width & ~1u, eh = f.height & ~1u;
                if (!mp4_tried && ew > 0 && eh > 0) {
                    mp4_tried = true;
                    if (!mp4_open(&mp4, wmp4, ew, eh, 30u)) {
                        EnterCriticalSection(&g_rec_cs);
                        strncpy_s(g_full_status, sizeof(g_full_status), "MP4 encoder unavailable", _TRUNCATE);
                        LeaveCriticalSection(&g_rec_cs);
                    }
                }
                if (mp4.mf_ready) {
                    size_t nv_sz = (size_t)ew * eh * 3u / 2u;
                    if (nv_sz > nv12_cap) {
                        uint8_t *p = (uint8_t *)realloc(nv12_tmp, nv_sz);
                        if (p) { nv12_tmp = p; nv12_cap = nv_sz; }
                    }
                    if (nv12_tmp) {
                        sw_rgba_to_nv12(f.data, nv12_tmp, f.width, f.height);
                        mp4_write_nv12(&mp4, nv12_tmp, nv_sz, (int64_t)(now - t0) * 10000LL);
                    }
                }
            }
            next_vid = now + 33; // ~30 fps
        }

        uint32_t arate = 48000u;
        size_t af = sw_audio_pop_full_frames(aud, 2048, &arate);
        if (af > 0 && mp4.mf_ready) {
            mp4_write_audio_f32(&mp4, aud, af);
        }
        Sleep(5);
    }

    sw_audio_set_full_rec_tap(false);
    mp4_close(&mp4);
    free(nv12_tmp);
    free(f.data);
    MFShutdown();

    EnterCriticalSection(&g_rec_cs);
    strncpy_s(g_full_last, sizeof(g_full_last), g_full_mp4_path, _TRUNCATE);
    strncpy_s(g_full_status, sizeof(g_full_status), "Saved", _TRUNCATE);
    LeaveCriticalSection(&g_rec_cs);
    InterlockedExchange(&g_full_active, 0);
    return 0;
}

void sw_recorder_init(void) {
    if (InterlockedCompareExchange(&g_rec_inited, 1, 0) == 0) {
        InitializeCriticalSection(&g_rec_cs);
    }
}

uint32_t studio_win_hot_rec_start(const uint8_t *rec_dir, size_t len, uint8_t *out_path, size_t cap, size_t *out_path_len) {
    sw_recorder_init();
    if (out_path_len) *out_path_len = 0;
    if (InterlockedCompareExchange(&g_hot_active, 0, 0)) return 0u;

    wchar_t wdir[512] = L"recordings";
    if (rec_dir && len > 0) sw_utf8_to_wide(rec_dir, len, wdir, 512);
    sw_ensure_dir_wide(wdir);

    wchar_t ts[64];
    sw_format_timestamp(ts, 64);
    wchar_t wmp4[512], wwav[512];
    _snwprintf_s(wmp4, 512, _TRUNCATE, L"%s\\rec_%s.mp4", wdir, ts);
    _snwprintf_s(wwav, 512, _TRUNCATE, L"%s\\rec_%s.wav", wdir, ts);

    EnterCriticalSection(&g_rec_cs);
    size_t ml = sw_wide_to_utf8(wmp4, (uint8_t *)g_hot_mp4_path, sizeof(g_hot_mp4_path) - 1);
    g_hot_mp4_path[ml] = '\0';
    size_t wl = sw_wide_to_utf8(wwav, (uint8_t *)g_hot_wav_path, sizeof(g_hot_wav_path) - 1);
    g_hot_wav_path[wl] = '\0';
    g_hot_done_ready = false;
    g_hot_start_ms = sw_now_ms();
    LeaveCriticalSection(&g_rec_cs);

    InterlockedExchange(&g_hot_stop, 0);
    InterlockedExchange(&g_hot_active, 1);
    g_hot_thread = CreateThread(NULL, 0, hot_rec_proc, NULL, 0, NULL);
    if (!g_hot_thread) { InterlockedExchange(&g_hot_active, 0); return 0u; }

    size_t n = sw_copy_cstr(g_hot_mp4_path, out_path, cap);
    if (out_path_len) *out_path_len = n;
    return 1u;
}

void studio_win_hot_rec_stop(void) {
    sw_recorder_init();
    if (!InterlockedCompareExchange(&g_hot_active, 0, 0)) return;
    InterlockedExchange(&g_hot_stop, 1);
    if (g_hot_thread) {
        WaitForSingleObject(g_hot_thread, 5000);
        CloseHandle(g_hot_thread);
        g_hot_thread = NULL;
    }
}

uint32_t studio_win_hot_rec_active(float *out_elapsed) {
    sw_recorder_init();
    LONG a = InterlockedCompareExchange(&g_hot_active, 0, 0);
    if (out_elapsed) {
        *out_elapsed = a ? (float)(sw_now_ms() - g_hot_start_ms) / 1000.0f : 0.0f;
    }
    return (uint32_t)a;
}

uint32_t studio_win_hot_rec_poll_done(uint8_t *out_mp4, size_t mp4_cap, size_t *out_mp4_len, uint8_t *out_wav, size_t wav_cap, size_t *out_wav_len, float *out_duration) {
    sw_recorder_init();
    if (out_mp4_len) *out_mp4_len = 0;
    if (out_wav_len) *out_wav_len = 0;
    if (out_duration) *out_duration = 0.0f;
    uint32_t ready = 0;
    EnterCriticalSection(&g_rec_cs);
    if (g_hot_done_ready) {
        size_t ml = sw_copy_cstr(g_hot_done_mp4, out_mp4, mp4_cap);
        size_t wl = sw_copy_cstr(g_hot_done_wav, out_wav, wav_cap);
        if (out_mp4_len) *out_mp4_len = ml;
        if (out_wav_len) *out_wav_len = wl;
        if (out_duration) *out_duration = g_hot_done_dur;
        g_hot_done_ready = false;
        ready = 1u;
    }
    LeaveCriticalSection(&g_rec_cs);
    return ready;
}

uint32_t studio_win_full_rec_start(const uint8_t *rec_dir, size_t len, uint8_t *out_path, size_t cap, size_t *out_path_len) {
    sw_recorder_init();
    if (out_path_len) *out_path_len = 0;
    if (InterlockedCompareExchange(&g_full_active, 0, 0)) return 0u;

    wchar_t wdir[512] = L"recordings";
    if (rec_dir && len > 0) sw_utf8_to_wide(rec_dir, len, wdir, 512);
    sw_ensure_dir_wide(wdir);

    wchar_t ts[64];
    sw_format_timestamp(ts, 64);
    wchar_t wmp4[512];
    _snwprintf_s(wmp4, 512, _TRUNCATE, L"%s\\full_%s.mp4", wdir, ts);

    EnterCriticalSection(&g_rec_cs);
    size_t ml = sw_wide_to_utf8(wmp4, (uint8_t *)g_full_mp4_path, sizeof(g_full_mp4_path) - 1);
    g_full_mp4_path[ml] = '\0';
    g_full_start_ms = sw_now_ms();
    g_full_has_pending = false;
    LeaveCriticalSection(&g_rec_cs);

    InterlockedExchange(&g_full_stop, 0);
    InterlockedExchange(&g_full_active, 1);
    g_full_thread = CreateThread(NULL, 0, full_rec_proc, NULL, 0, NULL);
    if (!g_full_thread) { InterlockedExchange(&g_full_active, 0); return 0u; }

    size_t n = sw_copy_cstr(g_full_mp4_path, out_path, cap);
    if (out_path_len) *out_path_len = n;
    return 1u;
}

void studio_win_full_rec_stop(void) {
    sw_recorder_init();
    if (!InterlockedCompareExchange(&g_full_active, 0, 0)) return;
    InterlockedExchange(&g_full_stop, 1);
    if (g_full_thread) {
        WaitForSingleObject(g_full_thread, 5000);
        CloseHandle(g_full_thread);
        g_full_thread = NULL;
    }
}

uint32_t studio_win_full_rec_active(float *out_elapsed) {
    sw_recorder_init();
    LONG a = InterlockedCompareExchange(&g_full_active, 0, 0);
    if (out_elapsed) {
        *out_elapsed = a ? (float)(sw_now_ms() - g_full_start_ms) / 1000.0f : 0.0f;
    }
    return (uint32_t)a;
}

size_t studio_win_full_rec_status(uint8_t *out, size_t cap) {
    sw_recorder_init();
    char tmp[160];
    EnterCriticalSection(&g_rec_cs);
    strncpy_s(tmp, sizeof(tmp), g_full_status, _TRUNCATE);
    LeaveCriticalSection(&g_rec_cs);
    return sw_copy_cstr(tmp, out, cap);
}

size_t studio_win_full_rec_last_path(uint8_t *out, size_t cap) {
    sw_recorder_init();
    char tmp[512];
    EnterCriticalSection(&g_rec_cs);
    strncpy_s(tmp, sizeof(tmp), g_full_last, _TRUNCATE);
    LeaveCriticalSection(&g_rec_cs);
    return sw_copy_cstr(tmp, out, cap);
}

void studio_win_full_rec_push_rgba(const uint8_t *rgba, size_t len, uint32_t w, uint32_t h) {
    if (!InterlockedCompareExchange(&g_full_active, 0, 0)) return;
    if (!rgba || w == 0 || h == 0 || len < (size_t)w * h * 4u) return;
    EnterCriticalSection(&g_rec_cs);
    if (len > g_full_pending.cap) {
        uint8_t *p = (uint8_t *)realloc(g_full_pending.data, len);
        if (p) { g_full_pending.data = p; g_full_pending.cap = len; }
    }
    if (g_full_pending.data) {
        memcpy(g_full_pending.data, rgba, len);
        g_full_pending.width = w;
        g_full_pending.height = h;
        g_full_pending.size = len;
        g_full_has_pending = true;
    }
    LeaveCriticalSection(&g_rec_cs);
}

#endif // _WIN32
