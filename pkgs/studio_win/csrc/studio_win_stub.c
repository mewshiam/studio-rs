// Cross-platform Linux/macOS stub for studio_win FFI so `blood check`, `blood test`,
// and `blood build` work natively on non-Windows hosts with an animated test pattern.
#include "studio_win_abi.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static uint32_t g_frame_counter = 0u;
static uint32_t g_hot_rec = 0u;
static uint32_t g_full_rec = 0u;
static float g_dl_progress = 0.0f;
static uint32_t g_tb_live = 0u;
static uint32_t g_tb_ptt = 0u;
static char g_active_dev[128] = "__test_pattern__";
static char g_clip_text[4096] = "";
static char g_full_status[128] = "";
static char g_full_last[256] = "";

static size_t copy_str(const char *src, uint8_t *out, size_t cap) {
    if (!src || !out || cap == 0) return 0;
    size_t n = strlen(src);
    if (n > cap) n = cap;
    memcpy(out, src, n);
    return n;
}

static void fill_test_pattern_rgba(uint8_t *out, uint32_t w, uint32_t h, uint32_t tick) {
    static const uint8_t bars[8][3] = {
        {235, 235, 235}, {235, 235, 16},  {16, 235, 235}, {16, 235, 16},
        {235, 16, 235},  {235, 16, 16},   {16, 16, 235},  {20, 20, 24},
    };
    uint32_t shift = (tick * 4u) % (w > 0 ? w : 1u);
    for (uint32_t y = 0; y < h; y++) {
        uint8_t *row = out + (size_t)y * w * 4u;
        for (uint32_t x = 0; x < w; x++) {
            uint32_t idx = ((x * 8u) / (w > 0 ? w : 1u)) & 7u;
            uint8_t r = bars[idx][0], g = bars[idx][1], b = bars[idx][2];
            if (y > (h * 7u) / 8u) {
                uint32_t bx = (x + shift) % (w > 0 ? w : 1u);
                uint8_t v = (uint8_t)((bx * 255u) / (w > 0 ? w : 1u));
                r = v; g = v; b = v;
            }
            row[x * 4u + 0u] = r;
            row[x * 4u + 1u] = g;
            row[x * 4u + 2u] = b;
            row[x * 4u + 3u] = 255u;
        }
    }
}

uint32_t studio_win_init(void) { return 1u; }
void studio_win_set_keep_awake(uint32_t enable) { (void)enable; }

size_t studio_win_local_ips_json(uint8_t *out, size_t cap) {
    return copy_str("[\"127.0.0.1\"]", out, cap);
}

void studio_win_open_folder(const uint8_t *path, size_t len) { (void)path; (void)len; }
uint32_t studio_win_relaunch_self(void) { return 0u; }

size_t studio_win_exe_dir(uint8_t *out, size_t cap) {
    return copy_str(".", out, cap);
}

uint32_t studio_win_replace_exe_and_readme(const uint8_t *staging_dir, size_t len) {
    (void)staging_dir; (void)len;
    return 0u;
}

size_t studio_win_pick_folder(const uint8_t *title, size_t title_len, uint8_t *out, size_t cap) {
    (void)title; (void)title_len; (void)out; (void)cap;
    return 0u;
}

size_t studio_win_pick_file(const uint8_t *title, size_t title_len, const uint8_t *ext_filter, size_t filter_len, uint8_t *out, size_t cap) {
    (void)title; (void)title_len; (void)ext_filter; (void)filter_len; (void)out; (void)cap;
    return 0u;
}

size_t studio_win_clipboard_get_text(uint8_t *out, size_t cap) {
    return copy_str(g_clip_text, out, cap);
}

uint32_t studio_win_clipboard_set_text(const uint8_t *text, size_t len) {
    size_t n = len < sizeof(g_clip_text) - 1 ? len : sizeof(g_clip_text) - 1;
    if (text && n > 0) memcpy(g_clip_text, text, n);
    g_clip_text[n] = '\0';
    return 1u;
}

uint32_t studio_win_clipboard_set_rgba(const uint8_t *rgba, size_t len, uint32_t w, uint32_t h) {
    (void)rgba; (void)len; (void)w; (void)h;
    return 1u;
}

size_t studio_win_clipboard_get_rgba(uint8_t *out, size_t cap, uint32_t *out_w, uint32_t *out_h) {
    (void)out; (void)cap;
    if (out_w) *out_w = 0u;
    if (out_h) *out_h = 0u;
    return 0u;
}

size_t studio_win_http_get(const uint8_t *url, size_t url_len, uint8_t *out, size_t cap, uint32_t *out_status) {
    (void)url; (void)url_len; (void)out; (void)cap;
    if (out_status) *out_status = 0u;
    return 0u;
}

uint32_t studio_win_http_download_file(const uint8_t *url, size_t url_len, const uint8_t *dest, size_t dest_len, uint64_t expected_bytes) {
    (void)url; (void)url_len; (void)dest; (void)dest_len; (void)expected_bytes;
    g_dl_progress = 0.0f;
    return 0u;
}

float studio_win_download_progress(void) { return g_dl_progress; }

size_t studio_win_http_post_local(uint16_t port, const uint8_t *path, size_t path_len, const uint8_t *ctype, size_t ctype_len, const uint8_t *body, size_t body_len, uint8_t *out, size_t cap, uint32_t *out_status) {
    (void)port; (void)path; (void)path_len; (void)ctype; (void)ctype_len; (void)body; (void)body_len; (void)out; (void)cap;
    if (out_status) *out_status = 0u;
    return 0u;
}

uint64_t studio_win_spawn_hidden(const uint8_t *cmdline, size_t len, const uint8_t *workdir, size_t workdir_len) {
    (void)cmdline; (void)len; (void)workdir; (void)workdir_len;
    return 0u;
}

uint32_t studio_win_process_alive(uint64_t proc_handle) { (void)proc_handle; return 0u; }
void studio_win_kill_process(uint64_t proc_handle) { (void)proc_handle; }

size_t studio_win_video_list_json(uint8_t *out, size_t cap) {
    return copy_str("[{\"id\":\"__test_pattern__\",\"name\":\"Test Pattern (1080p60)\",\"is_synthetic\":true}]", out, cap);
}

uint32_t studio_win_video_select(const uint8_t *device_id, size_t len) {
    size_t n = len < sizeof(g_active_dev) - 1 ? len : sizeof(g_active_dev) - 1;
    if (device_id && n > 0) memcpy(g_active_dev, device_id, n);
    g_active_dev[n] = '\0';
    return 1u;
}

size_t studio_win_video_active_id(uint8_t *out, size_t cap) {
    return copy_str(g_active_dev, out, cap);
}

void studio_win_video_telemetry(float *out_fps, uint32_t *out_w, uint32_t *out_h, uint32_t *out_locked) {
    if (out_fps) *out_fps = 60.0f;
    if (out_w) *out_w = 1280u;
    if (out_h) *out_h = 720u;
    if (out_locked) *out_locked = 1u;
}

size_t studio_win_video_pixel_format(uint8_t *out, size_t cap) {
    return copy_str("NV12", out, cap);
}

size_t studio_win_video_snapshot_rgba(uint8_t *out, size_t cap, uint32_t *out_w, uint32_t *out_h) {
    uint32_t w = 320u, h = 180u;
    size_t need = (size_t)w * h * 4u;
    if (out_w) *out_w = w;
    if (out_h) *out_h = h;
    if (!out || cap < need) return 0u;
    fill_test_pattern_rgba(out, w, h, g_frame_counter++);
    return need;
}

size_t studio_win_audio_inputs_json(uint8_t *out, size_t cap) {
    return copy_str("[{\"name\":\"Virtual Capture Audio\",\"is_default\":true}]", out, cap);
}

size_t studio_win_audio_outputs_json(uint8_t *out, size_t cap) {
    return copy_str("[{\"name\":\"Default Output\",\"is_default\":true}]", out, cap);
}

void studio_win_audio_configure(
    const uint8_t *input, size_t input_len,
    const uint8_t *user1_out, size_t user1_out_len,
    uint32_t passthrough, float gain, uint32_t muted,
    const uint8_t *mon_out, size_t mon_out_len,
    uint32_t mon_enabled, float mon_gain, uint32_t mon_muted
) {
    (void)input; (void)input_len; (void)user1_out; (void)user1_out_len;
    (void)passthrough; (void)gain; (void)muted;
    (void)mon_out; (void)mon_out_len; (void)mon_enabled; (void)mon_gain; (void)mon_muted;
}

void studio_win_talkback_configure(
    const uint8_t *input, size_t input_len,
    const uint8_t *output, size_t output_len,
    uint32_t enabled, uint32_t ptt_mode, float gain, float ducking
) {
    (void)input; (void)input_len; (void)output; (void)output_len;
    (void)ptt_mode; (void)gain; (void)ducking;
    g_tb_live = enabled;
}

void studio_win_talkback_set_ptt(uint32_t held) { g_tb_ptt = held; }
void studio_win_record_audio_input(const uint8_t *input, size_t input_len) { (void)input; (void)input_len; }

void studio_win_audio_peaks(float *out_main_peak, float *out_tb_peak, uint32_t *out_tb_live) {
    if (out_main_peak) *out_main_peak = 0.0f;
    if (out_tb_peak) *out_tb_peak = 0.0f;
    if (out_tb_live) *out_tb_live = (g_tb_live || g_tb_ptt) ? 1u : 0u;
}

uint32_t studio_win_hot_rec_start(const uint8_t *rec_dir, size_t len, uint8_t *out_path, size_t cap, size_t *out_path_len) {
    (void)rec_dir; (void)len;
    g_hot_rec = 1u;
    size_t n = copy_str("recordings/rec_stub.mp4", out_path, cap);
    if (out_path_len) *out_path_len = n;
    return 1u;
}

void studio_win_hot_rec_stop(void) { g_hot_rec = 0u; }
uint32_t studio_win_hot_rec_active(float *out_elapsed) { if (out_elapsed) *out_elapsed = 0.0f; return g_hot_rec; }

uint32_t studio_win_hot_rec_poll_done(uint8_t *out_mp4, size_t mp4_cap, size_t *out_mp4_len, uint8_t *out_wav, size_t wav_cap, size_t *out_wav_len, float *out_duration) {
    (void)out_mp4; (void)mp4_cap; (void)out_wav; (void)wav_cap;
    if (out_mp4_len) *out_mp4_len = 0u;
    if (out_wav_len) *out_wav_len = 0u;
    if (out_duration) *out_duration = 0.0f;
    return 0u;
}

uint32_t studio_win_full_rec_start(const uint8_t *rec_dir, size_t len, uint8_t *out_path, size_t cap, size_t *out_path_len) {
    (void)rec_dir; (void)len;
    g_full_rec = 1u;
    strncpy(g_full_status, "Recording (stub)", sizeof(g_full_status) - 1);
    strncpy(g_full_last, "recordings/full_stub.mp4", sizeof(g_full_last) - 1);
    size_t n = copy_str(g_full_last, out_path, cap);
    if (out_path_len) *out_path_len = n;
    return 1u;
}

void studio_win_full_rec_stop(void) { g_full_rec = 0u; strncpy(g_full_status, "Stopped", sizeof(g_full_status) - 1); }
uint32_t studio_win_full_rec_active(float *out_elapsed) { if (out_elapsed) *out_elapsed = 0.0f; return g_full_rec; }
size_t studio_win_full_rec_status(uint8_t *out, size_t cap) { return copy_str(g_full_status, out, cap); }
size_t studio_win_full_rec_last_path(uint8_t *out, size_t cap) { return copy_str(g_full_last, out, cap); }
void studio_win_full_rec_push_rgba(const uint8_t *rgba, size_t len, uint32_t w, uint32_t h) { (void)rgba; (void)len; (void)w; (void)h; }

size_t studio_win_monitors_json(uint8_t *out, size_t cap) {
    return copy_str("[{\"index\":0,\"name\":\"Primary\",\"x\":0,\"y\":0,\"width\":1920,\"height\":1080,\"is_primary\":true}]", out, cap);
}

uint32_t studio_win_comp_init(void) { return 1u; }
void studio_win_comp_set_overlays_json(const uint8_t *json, size_t len) { (void)json; (void)len; }
void studio_win_comp_upload_overlay_rgba(const uint8_t *id_hex, size_t id_len, const uint8_t *rgba, size_t len, uint32_t w, uint32_t h) { (void)id_hex; (void)id_len; (void)rgba; (void)len; (void)w; (void)h; }
void studio_win_comp_remove_overlay(const uint8_t *id_hex, size_t id_len) { (void)id_hex; (void)id_len; }
void studio_win_comp_set_projector(uint32_t enabled, uint32_t monitor_index, uint32_t topmost, uint32_t hide_cursor) { (void)enabled; (void)monitor_index; (void)topmost; (void)hide_cursor; }

uint32_t studio_win_comp_render(uint32_t clean_feed_bypass, float zoom, float pan_x, float pan_y, uint32_t mon_w, uint32_t mon_h, uint8_t *mon_out, size_t mon_cap) {
    (void)clean_feed_bypass; (void)zoom; (void)pan_x; (void)pan_y;
    size_t need = (size_t)mon_w * mon_h * 4u;
    if (!mon_out || mon_cap < need) return 0u;
    fill_test_pattern_rgba(mon_out, mon_w, mon_h, g_frame_counter++);
    return 1u;
}

size_t studio_win_comp_readback_unzoomed(uint8_t *out, size_t cap, uint32_t max_w, uint32_t max_h, uint32_t *out_w, uint32_t *out_h) {
    uint32_t w = max_w > 0 && max_w < 320u ? max_w : 320u;
    uint32_t h = max_h > 0 && max_h < 180u ? max_h : 180u;
    size_t need = (size_t)w * h * 4u;
    if (out_w) *out_w = w;
    if (out_h) *out_h = h;
    if (!out || cap < need) return 0u;
    fill_test_pattern_rgba(out, w, h, g_frame_counter);
    return need;
}

void studio_win_hotkeys_update(uint32_t cf_vk, uint32_t cf_mods, uint32_t tb_vk, uint32_t tb_mods, uint32_t tb_ptt, uint32_t hr_vk, uint32_t hr_mods, uint32_t paused) {
    (void)cf_vk; (void)cf_mods; (void)tb_vk; (void)tb_mods; (void)tb_ptt; (void)hr_vk; (void)hr_mods; (void)paused;
}
uint32_t studio_win_hotkeys_poll(void) { return 0u; }
void studio_win_hotkeys_status(uint32_t *out_cf_ok, uint32_t *out_tb_ok, uint32_t *out_hr_ok) {
    if (out_cf_ok) *out_cf_ok = 1u;
    if (out_tb_ok) *out_tb_ok = 1u;
    if (out_hr_ok) *out_hr_ok = 1u;
}
void studio_win_cursor_shield_update(uint32_t enabled, int32_t ex_l, int32_t ex_t, int32_t ex_r, int32_t ex_b, uint32_t has_excluded, const int32_t *allowed_rects, size_t allowed_count) {
    (void)enabled; (void)ex_l; (void)ex_t; (void)ex_r; (void)ex_b; (void)has_excluded; (void)allowed_rects; (void)allowed_count;
}

size_t studio_win_wincap_list_json(uint8_t *out, size_t cap) {
    return copy_str("[]", out, cap);
}
size_t studio_win_wincap_capture_rgba(int64_t hwnd, uint32_t max_w, uint32_t max_h, uint8_t *out, size_t cap, uint32_t *out_w, uint32_t *out_h) {
    (void)hwnd; (void)max_w; (void)max_h; (void)out; (void)cap;
    if (out_w) *out_w = 0u;
    if (out_h) *out_h = 0u;
    return 0u;
}
