// Single C23 ABI SSOT for studio_win FFI (shared by Windows Win32/COM impl and Linux/macOS stub).
// Every Blood [u8] / mut [u8] maps to (const uint8_t *ptr, size_t len) / (uint8_t *ptr, size_t len).
#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// ---- Common / OS / Clipboard / WinHTTP / Process ----
uint32_t studio_win_init(void);
void studio_win_set_keep_awake(uint32_t enable);
size_t studio_win_local_ips_json(uint8_t *out, size_t cap);
void studio_win_open_folder(const uint8_t *path, size_t len);
uint32_t studio_win_relaunch_self(void);
size_t studio_win_exe_dir(uint8_t *out, size_t cap);
uint32_t studio_win_replace_exe_and_readme(const uint8_t *staging_dir, size_t len);
size_t studio_win_pick_folder(const uint8_t *title, size_t title_len, uint8_t *out, size_t cap);
size_t studio_win_pick_file(const uint8_t *title, size_t title_len, const uint8_t *ext_filter, size_t filter_len, uint8_t *out, size_t cap);

size_t studio_win_clipboard_get_text(uint8_t *out, size_t cap);
uint32_t studio_win_clipboard_set_text(const uint8_t *text, size_t len);
uint32_t studio_win_clipboard_set_rgba(const uint8_t *rgba, size_t len, uint32_t w, uint32_t h);
size_t studio_win_clipboard_get_rgba(uint8_t *out, size_t cap, uint32_t *out_w, uint32_t *out_h);

// Proxy-aware WinHTTP HTTPS GET (uses system proxy / VPN automatically). Returns bytes written, 0 on error.
size_t studio_win_http_get(const uint8_t *url, size_t url_len, uint8_t *out, size_t cap, uint32_t *out_status);
// Streaming proxy-aware download to file path. Returns 1 on success, 0 on failure.
uint32_t studio_win_http_download_file(const uint8_t *url, size_t url_len, const uint8_t *dest, size_t dest_len, uint64_t expected_bytes);
float studio_win_download_progress(void);
// Localhost NO_PROXY HTTP POST (for whisper-server.exe on 127.0.0.1).
size_t studio_win_http_post_local(uint16_t port, const uint8_t *path, size_t path_len, const uint8_t *ctype, size_t ctype_len, const uint8_t *body, size_t body_len, uint8_t *out, size_t cap, uint32_t *out_status);

// Hidden process launch (CREATE_NO_WINDOW) for whisper-server.exe.
uint64_t studio_win_spawn_hidden(const uint8_t *cmdline, size_t len, const uint8_t *workdir, size_t workdir_len);
uint32_t studio_win_process_alive(uint64_t proc_handle);
void studio_win_kill_process(uint64_t proc_handle);

// ---- Video Capture (Media Foundation + 1080p60 Test Pattern) ----
size_t studio_win_video_list_json(uint8_t *out, size_t cap);
uint32_t studio_win_video_select(const uint8_t *device_id, size_t len);
size_t studio_win_video_active_id(uint8_t *out, size_t cap);
void studio_win_video_telemetry(float *out_fps, uint32_t *out_w, uint32_t *out_h, uint32_t *out_locked);
size_t studio_win_video_pixel_format(uint8_t *out, size_t cap);
// Copies latest raw frame (pre-overlay, pre-zoom) as tightly packed RGBA8 into out.
size_t studio_win_video_snapshot_rgba(uint8_t *out, size_t cap, uint32_t *out_w, uint32_t *out_h);

// ---- Audio Engine (WASAPI Dual Output + One-Way Talkback + Record Input) ----
size_t studio_win_audio_inputs_json(uint8_t *out, size_t cap);
size_t studio_win_audio_outputs_json(uint8_t *out, size_t cap);
void studio_win_audio_configure(
    const uint8_t *input, size_t input_len,
    const uint8_t *user1_out, size_t user1_out_len,
    uint32_t passthrough, float gain, uint32_t muted,
    const uint8_t *mon_out, size_t mon_out_len,
    uint32_t mon_enabled, float mon_gain, uint32_t mon_muted
);
void studio_win_talkback_configure(
    const uint8_t *input, size_t input_len,
    const uint8_t *output, size_t output_len,
    uint32_t enabled, uint32_t ptt_mode, float gain, float ducking
);
void studio_win_talkback_set_ptt(uint32_t held);
void studio_win_record_audio_input(const uint8_t *input, size_t input_len);
void studio_win_audio_peaks(float *out_main_peak, float *out_tb_peak, uint32_t *out_tb_live);

// ---- Dual Recorders (Hot Raw + Full Composited Background) ----
uint32_t studio_win_hot_rec_start(const uint8_t *rec_dir, size_t len, uint8_t *out_path, size_t cap, size_t *out_path_len);
void studio_win_hot_rec_stop(void);
uint32_t studio_win_hot_rec_active(float *out_elapsed);
// Returns 1 if a completed hot recording is ready (fills mp4_path, wav_path, duration).
uint32_t studio_win_hot_rec_poll_done(uint8_t *out_mp4, size_t mp4_cap, size_t *out_mp4_len, uint8_t *out_wav, size_t wav_cap, size_t *out_wav_len, float *out_duration);

uint32_t studio_win_full_rec_start(const uint8_t *rec_dir, size_t len, uint8_t *out_path, size_t cap, size_t *out_path_len);
void studio_win_full_rec_stop(void);
uint32_t studio_win_full_rec_active(float *out_elapsed);
size_t studio_win_full_rec_status(uint8_t *out, size_t cap);
size_t studio_win_full_rec_last_path(uint8_t *out, size_t cap);
void studio_win_full_rec_push_rgba(const uint8_t *rgba, size_t len, uint32_t w, uint32_t h);

// ---- GPU Compositor (D3D11 + DirectWrite RTL) & Display 2 Clean Projector ----
size_t studio_win_monitors_json(uint8_t *out, size_t cap);
uint32_t studio_win_comp_init(void);
void studio_win_comp_set_overlays_json(const uint8_t *json, size_t len);
void studio_win_comp_upload_overlay_rgba(const uint8_t *id_hex, size_t id_len, const uint8_t *rgba, size_t len, uint32_t w, uint32_t h);
void studio_win_comp_remove_overlay(const uint8_t *id_hex, size_t id_len);
void studio_win_comp_set_projector(uint32_t enabled, uint32_t monitor_index, uint32_t topmost, uint32_t hide_cursor);
// Renders one frame: writes Display 1 sRGB RGBA (zoomed) into mon_out; presents Display 2 unzoomed.
uint32_t studio_win_comp_render(
    uint32_t clean_feed_bypass,
    float zoom, float pan_x, float pan_y,
    uint32_t mon_w, uint32_t mon_h,
    uint8_t *mon_out, size_t mon_cap
);
// Copies latest unzoomed composited frame (for LAN preview / Full Recorder).
size_t studio_win_comp_readback_unzoomed(uint8_t *out, size_t cap, uint32_t max_w, uint32_t max_h, uint32_t *out_w, uint32_t *out_h);

// ---- Global Hotkeys & Display 2 Cursor Shield ----
void studio_win_hotkeys_update(
    uint32_t cf_vk, uint32_t cf_mods,
    uint32_t tb_vk, uint32_t tb_mods, uint32_t tb_ptt,
    uint32_t hr_vk, uint32_t hr_mods,
    uint32_t paused
);
// Returns event code: 0=none, 1=clean_feed, 2=talkback_toggle, 3=tb_ptt_down, 4=tb_ptt_up, 5=hot_record.
uint32_t studio_win_hotkeys_poll(void);
void studio_win_hotkeys_status(uint32_t *out_cf_ok, uint32_t *out_tb_ok, uint32_t *out_hr_ok);
void studio_win_cursor_shield_update(
    uint32_t enabled,
    int32_t ex_l, int32_t ex_t, int32_t ex_r, int32_t ex_b,
    uint32_t has_excluded,
    const int32_t *allowed_rects, size_t allowed_count
);

// ---- Window Capture (PrintWindow) ----
size_t studio_win_wincap_list_json(uint8_t *out, size_t cap);
size_t studio_win_wincap_capture_rgba(int64_t hwnd, uint32_t max_w, uint32_t max_h, uint8_t *out, size_t cap, uint32_t *out_w, uint32_t *out_h);

#ifdef __cplusplus
}
#endif
