// Internal shared declarations for the Windows C23 implementation of studio_win.
#pragma once

#ifdef _WIN32

#include "studio_win_abi.h"

#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>

// ---- Common helpers (studio_win_common.c) ----
int sw_utf8_to_wide(const uint8_t *src, size_t len, wchar_t *dst, int dst_cap);
wchar_t *sw_utf8_to_wide_alloc(const uint8_t *src, size_t len);
size_t sw_wide_to_utf8(const wchar_t *src, uint8_t *dst, size_t dst_cap);
size_t sw_copy_cstr(const char *src, uint8_t *out, size_t cap);

// Simple dynamic string builder for JSON output.
typedef struct {
    char *buf;
    size_t len;
    size_t cap;
} SwStrBuf;

void sw_sb_init(SwStrBuf *sb, size_t initial_cap);
void sw_sb_free(SwStrBuf *sb);
void sw_sb_append_str(SwStrBuf *sb, const char *s);
void sw_sb_append_len(SwStrBuf *sb, const char *s, size_t n);
void sw_sb_append_json_str(SwStrBuf *sb, const char *s);
void sw_sb_append_fmt(SwStrBuf *sb, const char *fmt, ...);
size_t sw_sb_finish_copy(SwStrBuf *sb, uint8_t *out, size_t cap);

// Minimal JSON string field extractor (for flat config/overlay payloads from Blood).
bool sw_json_find_key(const char *json, size_t len, const char *key, const char **out_val, size_t *out_len);
bool sw_json_parse_string(const char *val, size_t max_len, char *out, size_t out_cap);
bool sw_json_parse_number(const char *val, size_t max_len, double *out_num);
bool sw_json_parse_bool(const char *val, size_t max_len, bool *out_bool);
bool sw_json_parse_color4(const char *val, size_t max_len, float out_rgba[4]);
uint64_t sw_now_ms(void);
void sw_ensure_dir_wide(const wchar_t *dir);

// ---- Shared Video Frame ----
typedef enum {
    SW_FMT_NV12 = 1,
    SW_FMT_RGBA = 2,
    SW_FMT_BGRA = 3,
} SwPixelFormat;

typedef struct {
    uint32_t width;
    uint32_t height;
    SwPixelFormat format;
    uint8_t *data;
    size_t size;
    size_t cap;
    uint64_t sequence;
    uint64_t timestamp_100ns;
} SwVideoFrame;

// Video subsystem (studio_win_video.c)
void sw_video_init(void);
bool sw_video_copy_latest(SwVideoFrame *dst, uint64_t *io_last_seq);
void sw_video_set_hot_rec_tap(bool active);
bool sw_video_pop_hot_frame(SwVideoFrame *dst); // returns true if new raw frame copied

// Audio subsystem (studio_win_audio.c)
void sw_audio_init(void);
void sw_audio_set_hot_rec_tap(bool active);
void sw_audio_set_full_rec_tap(bool active);
// Pops interleaved stereo float32 samples at 48000 Hz. Returns frame count (pairs).
size_t sw_audio_pop_hot_frames(float *dst_stereo, size_t max_frames, uint32_t *out_rate);
size_t sw_audio_pop_full_frames(float *dst_stereo, size_t max_frames, uint32_t *out_rate);

// Linear stereo resampler (implemented in studio_win_audio.c, reused by recorder).
typedef struct {
    double ratio;
    double frac;
    float prev_l;
    float prev_r;
    bool initialized;
    bool passthrough;
} SwResampler;

void sw_resampler_init(SwResampler *r, uint32_t in_rate, uint32_t out_rate);
float sw_soft_clip(float x);

// Recorder subsystem (studio_win_recorder.c)
void sw_recorder_init(void);

// Compositor subsystem (studio_win_projector.c)
void sw_comp_shutdown(void);

// Hotkey / cursor shield subsystem (studio_win_hooks.c)
void sw_hooks_init(void);

// Color helpers (NV12 <-> RGBA)
void sw_bgra_to_rgba(const uint8_t *src, uint8_t *dst, uint32_t w, uint32_t h);
void sw_nv12_to_rgba(const uint8_t *nv12, uint8_t *rgba, uint32_t w, uint32_t h);
void sw_rgba_to_nv12(const uint8_t *rgba, uint8_t *nv12, uint32_t w, uint32_t h);
void sw_bgra_to_nv12(const uint8_t *bgra, uint8_t *nv12, uint32_t w, uint32_t h);
void sw_rgba_downscale_bilinear(const uint8_t *src, uint32_t sw, uint32_t sh, uint8_t *dst, uint32_t dw, uint32_t dh);

// UTF-8 timestamp filename helper
void sw_format_timestamp(wchar_t *out, size_t cap);

#endif // _WIN32
