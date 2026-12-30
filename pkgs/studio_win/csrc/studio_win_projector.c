// Windows C23 D3D11 compositor with BT.709 limited-range NV12 HLSL shader (255/224 chroma),
// 4-tap RGSS downscaling, pure-C GDI/Uniscribe Persian RTL text rasterizer, Display 2 clean
// borderless projector (never zoomed, WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, cursor hide),
// Display 1 sRGB RGBA export (zoomed/panned), and unzoomed readback for LAN preview / FullRecorder.
#ifdef _WIN32

#include "studio_win_internal.h"

#include <d3d11.h>
#include <dxgi.h>
#include <d3dcompiler.h>

typedef struct {
    int index;
    int x, y, w, h;
    bool is_primary;
    char name[128];
} SwMonitor;

typedef struct {
    SwMonitor list[16];
    int count;
} SwMonitorList;

static BOOL CALLBACK enum_mon_cb(HMONITOR hmon, HDC hdc, LPRECT lprc, LPARAM lp) {
    (void)hdc; (void)lprc;
    SwMonitorList *ml = (SwMonitorList *)(uintptr_t)lp;
    if (ml->count >= 16) return FALSE;
    MONITORINFOEXW mi = {0};
    mi.cbSize = sizeof(mi);
    if (!GetMonitorInfoW(hmon, (MONITORINFO *)&mi)) return TRUE;
    SwMonitor *m = &ml->list[ml->count];
    m->index = ml->count;
    m->x = mi.rcMonitor.left;
    m->y = mi.rcMonitor.top;
    m->w = mi.rcMonitor.right - mi.rcMonitor.left;
    m->h = mi.rcMonitor.bottom - mi.rcMonitor.top;
    m->is_primary = (mi.dwFlags & MONITORINFOF_PRIMARY) != 0;
    size_t n = sw_wide_to_utf8(mi.szDevice, (uint8_t *)m->name, sizeof(m->name) - 1);
    m->name[n] = '\0';
    ml->count++;
    return TRUE;
}

static void get_monitors(SwMonitorList *ml) {
    memset(ml, 0, sizeof(*ml));
    EnumDisplayMonitors(NULL, NULL, enum_mon_cb, (LPARAM)(uintptr_t)ml);
}

size_t studio_win_monitors_json(uint8_t *out, size_t cap) {
    SwMonitorList ml;
    get_monitors(&ml);
    SwStrBuf sb;
    sw_sb_init(&sb, 512);
    sw_sb_append_str(&sb, "[");
    for (int i = 0; i < ml.count; i++) {
        SwMonitor *m = &ml.list[i];
        if (i > 0) sw_sb_append_str(&sb, ",");
        sw_sb_append_fmt(&sb, "{\"index\":%d,\"name\":", m->index);
        sw_sb_append_json_str(&sb, m->name);
        sw_sb_append_fmt(&sb, ",\"x\":%d,\"y\":%d,\"width\":%d,\"height\":%d,\"is_primary\":%s}",
                         m->x, m->y, m->w, m->h, m->is_primary ? "true" : "false");
    }
    sw_sb_append_str(&sb, "]");
    return sw_sb_finish_copy(&sb, out, cap);
}

// ---- Overlay entries ----
#define MAX_OVERLAYS 64

typedef struct {
    char id[64];
    char kind[24]; // "text", "rect", "image", "window"
    bool visible;
    int32_t z_index;
    float x, y, w, h, opacity;
    float color[4];
    float bg_color[4];
    float font_size;
    bool shadow;
    char text[1024];
    // GPU texture cache
    uint8_t *cpu_rgba;
    uint32_t tex_w, tex_h;
    bool tex_dirty;
    bool is_external_rgba;
    ID3D11Texture2D *tex;
    ID3D11ShaderResourceView *srv;
} SwOverlay;

typedef struct {
    float rect[4];    // x, y, w, h in [0..1]
    float uv_crop[4]; // u0, v0, u1, v1
    float opacity;
    float supersample;
    float _pad[2];
} QuadCB;

static const char *HLSL_NV12 =
    "cbuffer QuadCB : register(b0) {\n"
    "  float4 rect;\n"
    "  float4 uv_crop;\n"
    "  float opacity;\n"
    "  float supersample;\n"
    "  float2 _pad;\n"
    "};\n"
    "SamplerState s_lin : register(s0);\n"
    "Texture2D t_y : register(t0);\n"
    "Texture2D t_uv : register(t1);\n"
    "struct VsOut { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };\n"
    "VsOut vs_main(uint idx : SV_VertexID) {\n"
    "  float2 c[6] = { float2(0,0), float2(1,0), float2(0,1), float2(0,1), float2(1,0), float2(1,1) };\n"
    "  float2 sc = rect.xy + c[idx] * rect.zw;\n"
    "  VsOut o;\n"
    "  o.pos = float4(sc.x * 2.0 - 1.0, 1.0 - sc.y * 2.0, 0.0, 1.0);\n"
    "  o.uv = lerp(uv_crop.xy, uv_crop.zw, c[idx]);\n"
    "  return o;\n"
    "}\n"
    "float3 sample_nv12(float2 uv) {\n"
    "  float yr = t_y.SampleLevel(s_lin, uv, 0.0).r;\n"
    "  float2 uvr = t_uv.SampleLevel(s_lin, uv, 0.0).rg;\n"
    "  float y = max(0.0, (yr - 16.0/255.0) * (255.0/219.0));\n"
    "  float u = (uvr.r - 128.0/255.0) * (255.0/224.0);\n"
    "  float v = (uvr.g - 128.0/255.0) * (255.0/224.0);\n"
    "  return saturate(float3(y + 1.5748*v, y - 0.1873*u - 0.4681*v, y + 1.8556*u));\n"
    "}\n"
    "float4 ps_main(VsOut i) : SV_Target {\n"
    "  float3 rgb;\n"
    "  if (supersample > 0.5) {\n"
    "    float2 dx = ddx(i.uv), dy = ddy(i.uv);\n"
    "    rgb = (sample_nv12(i.uv + 0.125*dx + 0.375*dy) +\n"
    "           sample_nv12(i.uv - 0.125*dx - 0.375*dy) +\n"
    "           sample_nv12(i.uv + 0.375*dx - 0.125*dy) +\n"
    "           sample_nv12(i.uv - 0.375*dx + 0.125*dy)) * 0.25;\n"
    "  } else { rgb = sample_nv12(i.uv); }\n"
    "  return float4(rgb, opacity);\n"
    "}\n";

static const char *HLSL_RGBA =
    "cbuffer QuadCB : register(b0) {\n"
    "  float4 rect;\n"
    "  float4 uv_crop;\n"
    "  float opacity;\n"
    "  float supersample;\n"
    "  float2 _pad;\n"
    "};\n"
    "SamplerState s_lin : register(s0);\n"
    "Texture2D t_rgba : register(t0);\n"
    "struct VsOut { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };\n"
    "VsOut vs_main(uint idx : SV_VertexID) {\n"
    "  float2 c[6] = { float2(0,0), float2(1,0), float2(0,1), float2(0,1), float2(1,0), float2(1,1) };\n"
    "  float2 sc = rect.xy + c[idx] * rect.zw;\n"
    "  VsOut o;\n"
    "  o.pos = float4(sc.x * 2.0 - 1.0, 1.0 - sc.y * 2.0, 0.0, 1.0);\n"
    "  o.uv = lerp(uv_crop.xy, uv_crop.zw, c[idx]);\n"
    "  return o;\n"
    "}\n"
    "float4 ps_main(VsOut i) : SV_Target {\n"
    "  float4 col;\n"
    "  if (supersample > 0.5) {\n"
    "    float2 dx = ddx(i.uv), dy = ddy(i.uv);\n"
    "    col = (t_rgba.SampleLevel(s_lin, i.uv + 0.125*dx + 0.375*dy, 0.0) +\n"
    "           t_rgba.SampleLevel(s_lin, i.uv - 0.125*dx - 0.375*dy, 0.0) +\n"
    "           t_rgba.SampleLevel(s_lin, i.uv + 0.375*dx - 0.125*dy, 0.0) +\n"
    "           t_rgba.SampleLevel(s_lin, i.uv - 0.375*dx + 0.125*dy, 0.0)) * 0.25;\n"
    "  } else { col = t_rgba.SampleLevel(s_lin, i.uv, 0.0); }\n"
    "  return float4(col.rgb, col.a * opacity);\n"
    "}\n";

static CRITICAL_SECTION g_comp_cs;
static volatile LONG g_comp_inited = 0;

static ID3D11Device *g_dev = NULL;
static ID3D11DeviceContext *g_ctx = NULL;
static ID3D11VertexShader *g_vs_nv12 = NULL, *g_vs_rgba = NULL;
static ID3D11PixelShader *g_ps_nv12 = NULL, *g_ps_rgba = NULL;
static ID3D11Buffer *g_cb = NULL;
static ID3D11SamplerState *g_sampler = NULL;
static ID3D11BlendState *g_blend = NULL;

// Video textures
static ID3D11Texture2D *g_vid_y = NULL, *g_vid_uv = NULL, *g_vid_rgba = NULL;
static ID3D11ShaderResourceView *g_vid_y_srv = NULL, *g_vid_uv_srv = NULL, *g_vid_rgba_srv = NULL;
static uint32_t g_vid_tw = 0, g_vid_th = 0;
static SwPixelFormat g_vid_tfmt = SW_FMT_NV12;
static SwVideoFrame g_cur_frame = {0};
static uint64_t g_last_vid_seq = 0;

// Offscreen render targets (Display 1 zoomed & unzoomed composited)
static ID3D11Texture2D *g_mon_rt = NULL, *g_mon_stage = NULL;
static ID3D11RenderTargetView *g_mon_rtv = NULL;
static uint32_t g_mon_tw = 0, g_mon_th = 0;

static ID3D11Texture2D *g_unz_rt = NULL, *g_unz_stage = NULL;
static ID3D11RenderTargetView *g_unz_rtv = NULL;
static uint32_t g_unz_tw = 0, g_unz_th = 0;
static uint8_t *g_unz_cpu = NULL;
static uint32_t g_unz_cw = 0, g_unz_ch = 0;

// Display 2 borderless projector window
static HWND g_proj_hwnd = NULL;
static IDXGISwapChain *g_proj_sc = NULL;
static ID3D11RenderTargetView *g_proj_rtv = NULL;
static uint32_t g_proj_en = 0, g_proj_mon_idx = 1, g_proj_top = 1, g_proj_hide_cur = 1;
static uint32_t g_proj_w = 0, g_proj_h = 0;
static bool g_proj_class_reg = false;

static SwOverlay g_overlays[MAX_OVERLAYS] = {{0}};
static int g_overlay_count = 0;

static bool contains_rtl(const char *s) {
    for (const unsigned char *p = (const unsigned char *)s; *p; p++) {
        if (*p == 0xD8 || *p == 0xD9 || *p == 0xDA || *p == 0xDB) return true;
    }
    return false;
}

static void rasterize_text_overlay(SwOverlay *ov) {
    uint32_t pw = (uint32_t)lroundf(ov->w * 1280.0f);
    uint32_t ph = (uint32_t)lroundf(ov->h * 720.0f);
    if (pw < 16) pw = 16; if (pw > 1920) pw = 1920;
    if (ph < 16) ph = 16; if (ph > 1080) ph = 1080;

    size_t sz = (size_t)pw * ph * 4u;
    uint8_t *rgba = (uint8_t *)calloc(1, sz);
    if (!rgba) return;

    // Background fill
    uint8_t br = (uint8_t)(fminf(1.0f, fmaxf(0.0f, ov->bg_color[0])) * 255.0f);
    uint8_t bg = (uint8_t)(fminf(1.0f, fmaxf(0.0f, ov->bg_color[1])) * 255.0f);
    uint8_t bb = (uint8_t)(fminf(1.0f, fmaxf(0.0f, ov->bg_color[2])) * 255.0f);
    uint8_t ba = (uint8_t)(fminf(1.0f, fmaxf(0.0f, ov->bg_color[3])) * 255.0f);
    for (size_t i = 0; i < (size_t)pw * ph; i++) {
        rgba[i * 4 + 0] = br; rgba[i * 4 + 1] = bg; rgba[i * 4 + 2] = bb; rgba[i * 4 + 3] = ba;
    }

    if (ov->text[0]) {
        HDC hdc = CreateCompatibleDC(NULL);
        BITMAPINFO bmi = {0};
        bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
        bmi.bmiHeader.biWidth = (LONG)pw;
        bmi.bmiHeader.biHeight = -(LONG)ph;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        void *bits = NULL;
        HBITMAP bmp = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &bits, NULL, 0);
        if (bmp && bits) {
            memset(bits, 0, sz);
            HGDIOBJ old_b = SelectObject(hdc, bmp);
            int fpx = (int)lroundf(ov->font_size > 8.0f ? ov->font_size : 28.0f);
            HFONT font = CreateFontW(-fpx, 0, 0, 0, FW_SEMIBOLD, FALSE, FALSE, FALSE,
                                     DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
                                     ANTIALIASED_QUALITY, DEFAULT_PITCH | FF_SWISS, L"Segoe UI");
            HGDIOBJ old_f = SelectObject(hdc, font);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, RGB(255, 255, 255));
            wchar_t *wt = sw_utf8_to_wide_alloc((const uint8_t *)ov->text, strlen(ov->text));
            if (wt) {
                RECT rc = {8, 6, (LONG)pw - 8, (LONG)ph - 6};
                UINT flags = DT_WORDBREAK | DT_VCENTER | (contains_rtl(ov->text) ? (DT_RTLREADING | DT_RIGHT) : DT_LEFT);
                DrawTextW(hdc, wt, -1, &rc, flags);
                free(wt);
            }
            SelectObject(hdc, old_f);
            DeleteObject(font);
            SelectObject(hdc, old_b);

            const uint8_t *mask = (const uint8_t *)bits;
            uint8_t fr = (uint8_t)(fminf(1.0f, fmaxf(0.0f, ov->color[0])) * 255.0f);
            uint8_t fg = (uint8_t)(fminf(1.0f, fmaxf(0.0f, ov->color[1])) * 255.0f);
            uint8_t fb = (uint8_t)(fminf(1.0f, fmaxf(0.0f, ov->color[2])) * 255.0f);
            uint8_t fa = (uint8_t)(fminf(1.0f, fmaxf(0.0f, ov->color[3])) * 255.0f);
            for (size_t i = 0; i < (size_t)pw * ph; i++) {
                float a = ((float)mask[i * 4 + 1] / 255.0f) * ((float)fa / 255.0f);
                if (a > 0.01f) {
                    float da = (float)rgba[i * 4 + 3] / 255.0f;
                    float oa = a + da * (1.0f - a);
                    if (oa > 0.001f) {
                        rgba[i * 4 + 0] = (uint8_t)((fr * a + rgba[i * 4 + 0] * da * (1.0f - a)) / oa);
                        rgba[i * 4 + 1] = (uint8_t)((fg * a + rgba[i * 4 + 1] * da * (1.0f - a)) / oa);
                        rgba[i * 4 + 2] = (uint8_t)((fb * a + rgba[i * 4 + 2] * da * (1.0f - a)) / oa);
                        rgba[i * 4 + 3] = (uint8_t)(oa * 255.0f);
                    }
                }
            }
            DeleteObject(bmp);
        }
        DeleteDC(hdc);
    }
    free(ov->cpu_rgba);
    ov->cpu_rgba = rgba;
    ov->tex_w = pw;
    ov->tex_h = ph;
    ov->tex_dirty = true;
}

static void rasterize_rect_overlay(SwOverlay *ov) {
    uint8_t *rgba = (uint8_t *)malloc(16);
    if (!rgba) return;
    uint8_t r = (uint8_t)(fminf(1.0f, fmaxf(0.0f, ov->color[0])) * 255.0f);
    uint8_t g = (uint8_t)(fminf(1.0f, fmaxf(0.0f, ov->color[1])) * 255.0f);
    uint8_t b = (uint8_t)(fminf(1.0f, fmaxf(0.0f, ov->color[2])) * 255.0f);
    uint8_t a = (uint8_t)(fminf(1.0f, fmaxf(0.0f, ov->color[3])) * 255.0f);
    for (int i = 0; i < 4; i++) { rgba[i*4]=r; rgba[i*4+1]=g; rgba[i*4+2]=b; rgba[i*4+3]=a; }
    free(ov->cpu_rgba);
    ov->cpu_rgba = rgba;
    ov->tex_w = 2; ov->tex_h = 2; ov->tex_dirty = true;
}

static LRESULT CALLBACK proj_wnd_proc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
    if (msg == WM_SETCURSOR && g_proj_hide_cur) {
        SetCursor(NULL);
        return TRUE;
    }
    if (msg == WM_CLOSE) {
        ShowWindow(hwnd, SW_HIDE);
        return 0;
    }
    return DefWindowProcW(hwnd, msg, wp, lp);
}

static void release_proj_window(void) {
    if (g_proj_rtv) { ID3D11RenderTargetView_Release(g_proj_rtv); g_proj_rtv = NULL; }
    if (g_proj_sc) { IDXGISwapChain_Release(g_proj_sc); g_proj_sc = NULL; }
    if (g_proj_hwnd) { DestroyWindow(g_proj_hwnd); g_proj_hwnd = NULL; }
    g_proj_w = 0; g_proj_h = 0;
}

static void ensure_proj_window(void) {
    if (!g_proj_en || !g_dev) {
        if (g_proj_hwnd) ShowWindow(g_proj_hwnd, SW_HIDE);
        return;
    }
    SwMonitorList ml;
    get_monitors(&ml);
    if (ml.count == 0) return;
    int idx = (int)g_proj_mon_idx;
    if (idx < 0 || idx >= ml.count) idx = ml.count > 1 ? 1 : 0;
    SwMonitor *m = &ml.list[idx];

    if (!g_proj_class_reg) {
        WNDCLASSEXW wc = {0};
        wc.cbSize = sizeof(wc);
        wc.lpfnWndProc = proj_wnd_proc;
        wc.hInstance = GetModuleHandleW(NULL);
        wc.lpszClassName = L"StudioRsBloodProjector";
        RegisterClassExW(&wc);
        g_proj_class_reg = true;
    }
    if (!g_proj_hwnd) {
        g_proj_hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            L"StudioRsBloodProjector", L"Studio Clean Projector",
            WS_POPUP, m->x, m->y, m->w, m->h,
            NULL, NULL, GetModuleHandleW(NULL), NULL
        );
    }
    if (!g_proj_hwnd) return;
    SetWindowPos(g_proj_hwnd, g_proj_top ? HWND_TOPMOST : HWND_NOTOPMOST, m->x, m->y, m->w, m->h, SWP_NOACTIVATE | SWP_SHOWWINDOW);

    if (!g_proj_sc || g_proj_w != (uint32_t)m->w || g_proj_h != (uint32_t)m->h) {
        if (g_proj_rtv) { ID3D11RenderTargetView_Release(g_proj_rtv); g_proj_rtv = NULL; }
        if (g_proj_sc) { IDXGISwapChain_Release(g_proj_sc); g_proj_sc = NULL; }
        IDXGIDevice *dxgi_dev = NULL;
        IDXGIAdapter *adapter = NULL;
        IDXGIFactory *factory = NULL;
        if (SUCCEEDED(ID3D11Device_QueryInterface(g_dev, &IID_IDXGIDevice, (void **)&dxgi_dev)) && dxgi_dev) {
            if (SUCCEEDED(IDXGIDevice_GetAdapter(dxgi_dev, &adapter)) && adapter) {
                if (SUCCEEDED(IDXGIAdapter_GetParent(adapter, &IID_IDXGIFactory, (void **)&factory)) && factory) {
                    DXGI_SWAP_CHAIN_DESC sd = {0};
                    sd.BufferCount = 2;
                    sd.BufferDesc.Width = (UINT)m->w;
                    sd.BufferDesc.Height = (UINT)m->h;
                    sd.BufferDesc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
                    sd.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
                    sd.OutputWindow = g_proj_hwnd;
                    sd.SampleDesc.Count = 1;
                    sd.Windowed = TRUE;
                    sd.SwapEffect = DXGI_SWAP_EFFECT_DISCARD;
                    IDXGIFactory_CreateSwapChain(factory, (IUnknown *)g_dev, &sd, &g_proj_sc);
                    IDXGIFactory_Release(factory);
                }
                IDXGIAdapter_Release(adapter);
            }
            IDXGIDevice_Release(dxgi_dev);
        }
        if (g_proj_sc) {
            ID3D11Texture2D *bb = NULL;
            if (SUCCEEDED(IDXGISwapChain_GetBuffer(g_proj_sc, 0, &IID_ID3D11Texture2D, (void **)&bb)) && bb) {
                ID3D11Device_CreateRenderTargetView(g_dev, (ID3D11Resource *)bb, NULL, &g_proj_rtv);
                ID3D11Texture2D_Release(bb);
            }
            g_proj_w = (uint32_t)m->w;
            g_proj_h = (uint32_t)m->h;
        }
    }
}

static bool ensure_rt(uint32_t w, uint32_t h, ID3D11Texture2D **rt, ID3D11RenderTargetView **rtv, ID3D11Texture2D **stage, uint32_t *cur_w, uint32_t *cur_h) {
    if (*rt && *cur_w == w && *cur_h == h) return true;
    if (*rtv) { ID3D11RenderTargetView_Release(*rtv); *rtv = NULL; }
    if (*rt) { ID3D11Texture2D_Release(*rt); *rt = NULL; }
    if (*stage) { ID3D11Texture2D_Release(*stage); *stage = NULL; }
    D3D11_TEXTURE2D_DESC td = {0};
    td.Width = w; td.Height = h; td.MipLevels = 1; td.ArraySize = 1;
    td.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    td.SampleDesc.Count = 1;
    td.Usage = D3D11_USAGE_DEFAULT;
    td.BindFlags = D3D11_BIND_RENDER_TARGET;
    if (FAILED(ID3D11Device_CreateTexture2D(g_dev, &td, NULL, rt))) return false;
    if (FAILED(ID3D11Device_CreateRenderTargetView(g_dev, (ID3D11Resource *)*rt, NULL, rtv))) return false;
    td.Usage = D3D11_USAGE_STAGING;
    td.BindFlags = 0;
    td.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    if (FAILED(ID3D11Device_CreateTexture2D(g_dev, &td, NULL, stage))) return false;
    *cur_w = w; *cur_h = h;
    return true;
}

static void upload_video_textures(void) {
    if (!g_cur_frame.data || g_cur_frame.width == 0 || g_cur_frame.height == 0) return;
    uint32_t w = g_cur_frame.width, h = g_cur_frame.height;
    if (g_vid_tw != w || g_vid_th != h || g_vid_tfmt != g_cur_frame.format) {
        if (g_vid_y_srv) { ID3D11ShaderResourceView_Release(g_vid_y_srv); g_vid_y_srv = NULL; }
        if (g_vid_uv_srv) { ID3D11ShaderResourceView_Release(g_vid_uv_srv); g_vid_uv_srv = NULL; }
        if (g_vid_rgba_srv) { ID3D11ShaderResourceView_Release(g_vid_rgba_srv); g_vid_rgba_srv = NULL; }
        if (g_vid_y) { ID3D11Texture2D_Release(g_vid_y); g_vid_y = NULL; }
        if (g_vid_uv) { ID3D11Texture2D_Release(g_vid_uv); g_vid_uv = NULL; }
        if (g_vid_rgba) { ID3D11Texture2D_Release(g_vid_rgba); g_vid_rgba = NULL; }

        if (g_cur_frame.format == SW_FMT_NV12) {
            D3D11_TEXTURE2D_DESC td = {0};
            td.Width = w; td.Height = h; td.MipLevels = 1; td.ArraySize = 1;
            td.Format = DXGI_FORMAT_R8_UNORM; td.SampleDesc.Count = 1;
            td.Usage = D3D11_USAGE_DEFAULT; td.BindFlags = D3D11_BIND_SHADER_RESOURCE;
            ID3D11Device_CreateTexture2D(g_dev, &td, NULL, &g_vid_y);
            if (g_vid_y) ID3D11Device_CreateShaderResourceView(g_dev, (ID3D11Resource *)g_vid_y, NULL, &g_vid_y_srv);
            td.Width = w / 2; td.Height = h / 2; td.Format = DXGI_FORMAT_R8G8_UNORM;
            ID3D11Device_CreateTexture2D(g_dev, &td, NULL, &g_vid_uv);
            if (g_vid_uv) ID3D11Device_CreateShaderResourceView(g_dev, (ID3D11Resource *)g_vid_uv, NULL, &g_vid_uv_srv);
        } else {
            D3D11_TEXTURE2D_DESC td = {0};
            td.Width = w; td.Height = h; td.MipLevels = 1; td.ArraySize = 1;
            td.Format = g_cur_frame.format == SW_FMT_BGRA ? DXGI_FORMAT_B8G8R8A8_UNORM : DXGI_FORMAT_R8G8B8A8_UNORM;
            td.SampleDesc.Count = 1;
            td.Usage = D3D11_USAGE_DEFAULT; td.BindFlags = D3D11_BIND_SHADER_RESOURCE;
            ID3D11Device_CreateTexture2D(g_dev, &td, NULL, &g_vid_rgba);
            if (g_vid_rgba) ID3D11Device_CreateShaderResourceView(g_dev, (ID3D11Resource *)g_vid_rgba, NULL, &g_vid_rgba_srv);
        }
        g_vid_tw = w; g_vid_th = h; g_vid_tfmt = g_cur_frame.format;
    }
    if (g_cur_frame.format == SW_FMT_NV12 && g_vid_y && g_vid_uv) {
        ID3D11DeviceContext_UpdateSubresource(g_ctx, (ID3D11Resource *)g_vid_y, 0, NULL, g_cur_frame.data, w, 0);
        ID3D11DeviceContext_UpdateSubresource(g_ctx, (ID3D11Resource *)g_vid_uv, 0, NULL, g_cur_frame.data + (size_t)w * h, w, 0);
    } else if (g_vid_rgba) {
        ID3D11DeviceContext_UpdateSubresource(g_ctx, (ID3D11Resource *)g_vid_rgba, 0, NULL, g_cur_frame.data, w * 4u, 0);
    }
}

static void draw_quad_cb(const QuadCB *cb) {
    ID3D11DeviceContext_UpdateSubresource(g_ctx, (ID3D11Resource *)g_cb, 0, NULL, cb, 0, 0);
    ID3D11DeviceContext_Draw(g_ctx, 6, 0);
}

static void render_scene_to_rtv(ID3D11RenderTargetView *rtv, uint32_t rt_w, uint32_t rt_h, bool draw_overlays, float zoom, float pan_x, float pan_y) {
    const float bg[4] = {0.06f, 0.06f, 0.08f, 1.0f};
    ID3D11DeviceContext_OMSetRenderTargets(g_ctx, 1, &rtv, NULL);
    ID3D11DeviceContext_ClearRenderTargetView(g_ctx, rtv, bg);
    D3D11_VIEWPORT vp = {0.0f, 0.0f, (float)rt_w, (float)rt_h, 0.0f, 1.0f};
    ID3D11DeviceContext_RSSetViewports(g_ctx, 1, &vp);
    ID3D11DeviceContext_IASetPrimitiveTopology(g_ctx, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    ID3D11DeviceContext_VSSetConstantBuffers(g_ctx, 0, 1, &g_cb);
    ID3D11DeviceContext_PSSetConstantBuffers(g_ctx, 0, 1, &g_cb);
    ID3D11DeviceContext_PSSetSamplers(g_ctx, 0, 1, &g_sampler);
    float bf[4] = {0};
    ID3D11DeviceContext_OMSetBlendState(g_ctx, g_blend, bf, 0xFFFFFFFFu);

    float z = zoom < 1.0f ? 1.0f : (zoom > 5.0f ? 5.0f : zoom);
    float half_w = 0.5f / z;
    float cx = pan_x < half_w ? half_w : (pan_x > 1.0f - half_w ? 1.0f - half_w : pan_x);
    float cy = pan_y < half_w ? half_w : (pan_y > 1.0f - half_w ? 1.0f - half_w : pan_y);
    float u0 = cx - half_w, v0 = cy - half_w, u1 = cx + half_w, v1 = cy + half_w;
    bool downscale = (g_vid_tw > rt_w || g_vid_th > rt_h) && z <= 1.01f;

    // 1. Video base quad
    if (g_vid_tfmt == SW_FMT_NV12 && g_vid_y_srv && g_vid_uv_srv) {
        ID3D11ShaderResourceView *srvs[2] = {g_vid_y_srv, g_vid_uv_srv};
        ID3D11DeviceContext_VSSetShader(g_ctx, g_vs_nv12, NULL, 0);
        ID3D11DeviceContext_PSSetShader(g_ctx, g_ps_nv12, NULL, 0);
        ID3D11DeviceContext_PSSetShaderResources(g_ctx, 0, 2, srvs);
        QuadCB cb = {{0.0f, 0.0f, 1.0f, 1.0f}, {u0, v0, u1, v1}, 1.0f, downscale ? 1.0f : 0.0f, {0, 0}};
        draw_quad_cb(&cb);
    } else if (g_vid_rgba_srv) {
        ID3D11DeviceContext_VSSetShader(g_ctx, g_vs_rgba, NULL, 0);
        ID3D11DeviceContext_PSSetShader(g_ctx, g_ps_rgba, NULL, 0);
        ID3D11DeviceContext_PSSetShaderResources(g_ctx, 0, 1, &g_vid_rgba_srv);
        QuadCB cb = {{0.0f, 0.0f, 1.0f, 1.0f}, {u0, v0, u1, v1}, 1.0f, downscale ? 1.0f : 0.0f, {0, 0}};
        draw_quad_cb(&cb);
    }

    // 2. Overlays (mapped through zoom/pan viewport)
    if (draw_overlays) {
        ID3D11DeviceContext_VSSetShader(g_ctx, g_vs_rgba, NULL, 0);
        ID3D11DeviceContext_PSSetShader(g_ctx, g_ps_rgba, NULL, 0);
        for (int i = 0; i < g_overlay_count; i++) {
            SwOverlay *ov = &g_overlays[i];
            if (!ov->visible) continue;
            if (ov->tex_dirty && ov->cpu_rgba && ov->tex_w > 0 && ov->tex_h > 0) {
                if (ov->srv) { ID3D11ShaderResourceView_Release(ov->srv); ov->srv = NULL; }
                if (ov->tex) { ID3D11Texture2D_Release(ov->tex); ov->tex = NULL; }
                D3D11_TEXTURE2D_DESC td = {0};
                td.Width = ov->tex_w; td.Height = ov->tex_h; td.MipLevels = 1; td.ArraySize = 1;
                td.Format = DXGI_FORMAT_R8G8B8A8_UNORM; td.SampleDesc.Count = 1;
                td.Usage = D3D11_USAGE_DEFAULT; td.BindFlags = D3D11_BIND_SHADER_RESOURCE;
                D3D11_SUBRESOURCE_DATA init = {ov->cpu_rgba, ov->tex_w * 4u, 0};
                if (SUCCEEDED(ID3D11Device_CreateTexture2D(g_dev, &td, &init, &ov->tex)) && ov->tex) {
                    ID3D11Device_CreateShaderResourceView(g_dev, (ID3D11Resource *)ov->tex, NULL, &ov->srv);
                }
                ov->tex_dirty = false;
            }
            if (!ov->srv) continue;
            float rx = (ov->x - u0) * z;
            float ry = (ov->y - v0) * z;
            float rw = ov->w * z;
            float rh = ov->h * z;
            ID3D11DeviceContext_PSSetShaderResources(g_ctx, 0, 1, &ov->srv);
            QuadCB cb = {{rx, ry, rw, rh}, {0.0f, 0.0f, 1.0f, 1.0f}, ov->opacity, 0.0f, {0, 0}};
            draw_quad_cb(&cb);
        }
    }
    ID3D11ShaderResourceView *nulls[2] = {NULL, NULL};
    ID3D11DeviceContext_PSSetShaderResources(g_ctx, 0, 2, nulls);
}

uint32_t studio_win_comp_init(void) {
    if (InterlockedCompareExchange(&g_comp_inited, 1, 0) == 0) {
        InitializeCriticalSection(&g_comp_cs);
    }
    EnterCriticalSection(&g_comp_cs);
    if (g_dev) { LeaveCriticalSection(&g_comp_cs); return 1u; }

    D3D_FEATURE_LEVEL fl;
    HRESULT hr = D3D11CreateDevice(NULL, D3D_DRIVER_TYPE_HARDWARE, NULL, 0, NULL, 0, D3D11_SDK_VERSION, &g_dev, &fl, &g_ctx);
    if (FAILED(hr)) {
        hr = D3D11CreateDevice(NULL, D3D_DRIVER_TYPE_WARP, NULL, 0, NULL, 0, D3D11_SDK_VERSION, &g_dev, &fl, &g_ctx);
    }
    if (FAILED(hr) || !g_dev) { LeaveCriticalSection(&g_comp_cs); return 0u; }

    ID3DBlob *vsb = NULL, *psb = NULL, *err = NULL;
    if (SUCCEEDED(D3DCompile(HLSL_NV12, strlen(HLSL_NV12), "nv12", NULL, NULL, "vs_main", "vs_4_0", 0, 0, &vsb, &err))) {
        ID3D11Device_CreateVertexShader(g_dev, ID3D10Blob_GetBufferPointer(vsb), ID3D10Blob_GetBufferSize(vsb), NULL, &g_vs_nv12);
        ID3D10Blob_Release(vsb);
    }
    if (err) { ID3D10Blob_Release(err); err = NULL; }
    if (SUCCEEDED(D3DCompile(HLSL_NV12, strlen(HLSL_NV12), "nv12", NULL, NULL, "ps_main", "ps_4_0", 0, 0, &psb, &err))) {
        ID3D11Device_CreatePixelShader(g_dev, ID3D10Blob_GetBufferPointer(psb), ID3D10Blob_GetBufferSize(psb), NULL, &g_ps_nv12);
        ID3D10Blob_Release(psb);
    }
    if (err) { ID3D10Blob_Release(err); err = NULL; }
    if (SUCCEEDED(D3DCompile(HLSL_RGBA, strlen(HLSL_RGBA), "rgba", NULL, NULL, "vs_main", "vs_4_0", 0, 0, &vsb, &err))) {
        ID3D11Device_CreateVertexShader(g_dev, ID3D10Blob_GetBufferPointer(vsb), ID3D10Blob_GetBufferSize(vsb), NULL, &g_vs_rgba);
        ID3D10Blob_Release(vsb);
    }
    if (err) { ID3D10Blob_Release(err); err = NULL; }
    if (SUCCEEDED(D3DCompile(HLSL_RGBA, strlen(HLSL_RGBA), "rgba", NULL, NULL, "ps_main", "ps_4_0", 0, 0, &psb, &err))) {
        ID3D11Device_CreatePixelShader(g_dev, ID3D10Blob_GetBufferPointer(psb), ID3D10Blob_GetBufferSize(psb), NULL, &g_ps_rgba);
        ID3D10Blob_Release(psb);
    }
    if (err) { ID3D10Blob_Release(err); err = NULL; }

    D3D11_BUFFER_DESC cbd = {0};
    cbd.ByteWidth = sizeof(QuadCB);
    cbd.Usage = D3D11_USAGE_DEFAULT;
    cbd.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    ID3D11Device_CreateBuffer(g_dev, &cbd, NULL, &g_cb);

    D3D11_SAMPLER_DESC sd = {0};
    sd.Filter = D3D11_FILTER_MIN_MAG_MIP_LINEAR;
    sd.AddressU = sd.AddressV = sd.AddressW = D3D11_TEXTURE_ADDRESS_CLAMP;
    ID3D11Device_CreateSamplerState(g_dev, &sd, &g_sampler);

    D3D11_BLEND_DESC bd = {0};
    bd.RenderTarget[0].BlendEnable = TRUE;
    bd.RenderTarget[0].SrcBlend = D3D11_BLEND_SRC_ALPHA;
    bd.RenderTarget[0].DestBlend = D3D11_BLEND_INV_SRC_ALPHA;
    bd.RenderTarget[0].BlendOp = D3D11_BLEND_OP_ADD;
    bd.RenderTarget[0].SrcBlendAlpha = D3D11_BLEND_ONE;
    bd.RenderTarget[0].DestBlendAlpha = D3D11_BLEND_INV_SRC_ALPHA;
    bd.RenderTarget[0].BlendOpAlpha = D3D11_BLEND_OP_ADD;
    bd.RenderTarget[0].RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL;
    ID3D11Device_CreateBlendState(g_dev, &bd, &g_blend);

    LeaveCriticalSection(&g_comp_cs);
    return 1u;
}

static int find_overlay(const char *id) {
    for (int i = 0; i < g_overlay_count; i++) {
        if (strcmp(g_overlays[i].id, id) == 0) return i;
    }
    return -1;
}

void studio_win_comp_set_overlays_json(const uint8_t *json, size_t len) {
    studio_win_comp_init();
    if (!json || len == 0) return;
    EnterCriticalSection(&g_comp_cs);
    // Expects JSON array of flat overlay objects: [{id,kind,visible,z_index,x,y,w,h,opacity,color,bg_color,font_size,shadow,text},...]
    const char *p = (const char *)json;
    const char *end = p + len;
    while (p < end && *p != '[') p++;
    if (p < end) p++;

    // Mark all currently unseen so we keep external RGBA textures for surviving IDs.
    bool seen[MAX_OVERLAYS] = {0};
    while (p < end) {
        while (p < end && *p != '{' && *p != ']') p++;
        if (p >= end || *p == ']') break;
        const char *obj = p;
        int depth = 0;
        while (p < end) {
            if (*p == '"') {
                p++;
                while (p < end) {
                    if (*p == '\\' && p + 1 < end) { p += 2; continue; }
                    if (*p == '"') { p++; break; }
                    p++;
                }
                continue;
            }
            if (*p == '{') depth++;
            else if (*p == '}') { depth--; if (depth == 0) { p++; break; } }
            p++;
        }
        size_t olen = (size_t)(p - obj);
        const char *vs = NULL; size_t vl = 0;
        char id[64] = {0};
        if (!sw_json_find_key(obj, olen, "id", &vs, &vl) || !sw_json_parse_string(vs, vl, id, sizeof(id))) continue;

        int idx = find_overlay(id);
        if (idx < 0 && g_overlay_count < MAX_OVERLAYS) {
            idx = g_overlay_count++;
            memset(&g_overlays[idx], 0, sizeof(SwOverlay));
            strncpy_s(g_overlays[idx].id, sizeof(g_overlays[idx].id), id, _TRUNCATE);
            g_overlays[idx].opacity = 1.0f;
            g_overlays[idx].color[0] = g_overlays[idx].color[1] = g_overlays[idx].color[2] = g_overlays[idx].color[3] = 1.0f;
        }
        if (idx < 0) continue;
        seen[idx] = true;
        SwOverlay *ov = &g_overlays[idx];
        char prev_text[1024]; strncpy_s(prev_text, sizeof(prev_text), ov->text, _TRUNCATE);
        float prev_w = ov->w, prev_h = ov->h;
        double num = 0; bool bval = false;
        if (sw_json_find_key(obj, olen, "kind", &vs, &vl)) sw_json_parse_string(vs, vl, ov->kind, sizeof(ov->kind));
        if (sw_json_find_key(obj, olen, "visible", &vs, &vl) && sw_json_parse_bool(vs, vl, &bval)) ov->visible = bval;
        if (sw_json_find_key(obj, olen, "z_index", &vs, &vl) && sw_json_parse_number(vs, vl, &num)) ov->z_index = (int32_t)num;
        if (sw_json_find_key(obj, olen, "x", &vs, &vl) && sw_json_parse_number(vs, vl, &num)) ov->x = (float)num;
        if (sw_json_find_key(obj, olen, "y", &vs, &vl) && sw_json_parse_number(vs, vl, &num)) ov->y = (float)num;
        if (sw_json_find_key(obj, olen, "w", &vs, &vl) && sw_json_parse_number(vs, vl, &num)) ov->w = (float)num;
        if (sw_json_find_key(obj, olen, "h", &vs, &vl) && sw_json_parse_number(vs, vl, &num)) ov->h = (float)num;
        if (sw_json_find_key(obj, olen, "opacity", &vs, &vl) && sw_json_parse_number(vs, vl, &num)) ov->opacity = (float)num;
        if (sw_json_find_key(obj, olen, "font_size", &vs, &vl) && sw_json_parse_number(vs, vl, &num)) ov->font_size = (float)num;
        if (sw_json_find_key(obj, olen, "shadow", &vs, &vl) && sw_json_parse_bool(vs, vl, &bval)) ov->shadow = bval;
        if (sw_json_find_key(obj, olen, "color", &vs, &vl)) sw_json_parse_color4(vs, vl, ov->color);
        if (sw_json_find_key(obj, olen, "bg_color", &vs, &vl)) sw_json_parse_color4(vs, vl, ov->bg_color);
        if (sw_json_find_key(obj, olen, "text", &vs, &vl)) sw_json_parse_string(vs, vl, ov->text, sizeof(ov->text));

        if (!ov->is_external_rgba) {
            if (strcmp(ov->kind, "text") == 0) {
                if (!ov->cpu_rgba || strcmp(prev_text, ov->text) != 0 || fabsf(prev_w - ov->w) > 0.005f || fabsf(prev_h - ov->h) > 0.005f) {
                    rasterize_text_overlay(ov);
                }
            } else if (strcmp(ov->kind, "rect") == 0) {
                rasterize_rect_overlay(ov);
            }
        }
    }
    // Remove unseen overlays
    int widx = 0;
    for (int i = 0; i < g_overlay_count; i++) {
        if (!seen[i]) {
            if (g_overlays[i].srv) ID3D11ShaderResourceView_Release(g_overlays[i].srv);
            if (g_overlays[i].tex) ID3D11Texture2D_Release(g_overlays[i].tex);
            free(g_overlays[i].cpu_rgba);
        } else {
            if (widx != i) g_overlays[widx] = g_overlays[i];
            widx++;
        }
    }
    g_overlay_count = widx;
    // Insertion-sort ascending by z_index for deterministic painter's order.
    for (int i = 1; i < g_overlay_count; i++) {
        SwOverlay tmp = g_overlays[i];
        int j = i - 1;
        while (j >= 0 && g_overlays[j].z_index > tmp.z_index) {
            g_overlays[j + 1] = g_overlays[j];
            j--;
        }
        g_overlays[j + 1] = tmp;
    }
    LeaveCriticalSection(&g_comp_cs);
}

void studio_win_comp_upload_overlay_rgba(const uint8_t *id_hex, size_t id_len, const uint8_t *rgba, size_t len, uint32_t w, uint32_t h) {
    studio_win_comp_init();
    if (!id_hex || id_len == 0 || !rgba || w == 0 || h == 0 || len < (size_t)w * h * 4u) return;
    char id[64] = {0};
    size_t n = id_len < 63 ? id_len : 63;
    memcpy(id, id_hex, n);
    EnterCriticalSection(&g_comp_cs);
    int idx = find_overlay(id);
    if (idx < 0 && g_overlay_count < MAX_OVERLAYS) {
        idx = g_overlay_count++;
        memset(&g_overlays[idx], 0, sizeof(SwOverlay));
        strncpy_s(g_overlays[idx].id, sizeof(g_overlays[idx].id), id, _TRUNCATE);
        g_overlays[idx].opacity = 1.0f;
        g_overlays[idx].visible = true;
    }
    if (idx >= 0) {
        SwOverlay *ov = &g_overlays[idx];
        size_t sz = (size_t)w * h * 4u;
        uint8_t *copy = (uint8_t *)malloc(sz);
        if (copy) {
            memcpy(copy, rgba, sz);
            free(ov->cpu_rgba);
            ov->cpu_rgba = copy;
            ov->tex_w = w; ov->tex_h = h;
            ov->is_external_rgba = true;
            ov->tex_dirty = true;
        }
    }
    LeaveCriticalSection(&g_comp_cs);
}

void studio_win_comp_remove_overlay(const uint8_t *id_hex, size_t id_len) {
    studio_win_comp_init();
    char id[64] = {0};
    size_t n = id_len < 63 ? id_len : 63;
    if (id_hex && n > 0) memcpy(id, id_hex, n);
    EnterCriticalSection(&g_comp_cs);
    int idx = find_overlay(id);
    if (idx >= 0) {
        if (g_overlays[idx].srv) ID3D11ShaderResourceView_Release(g_overlays[idx].srv);
        if (g_overlays[idx].tex) ID3D11Texture2D_Release(g_overlays[idx].tex);
        free(g_overlays[idx].cpu_rgba);
        for (int j = idx + 1; j < g_overlay_count; j++) g_overlays[j - 1] = g_overlays[j];
        g_overlay_count--;
    }
    LeaveCriticalSection(&g_comp_cs);
}

void studio_win_comp_set_projector(uint32_t enabled, uint32_t monitor_index, uint32_t topmost, uint32_t hide_cursor) {
    studio_win_comp_init();
    EnterCriticalSection(&g_comp_cs);
    g_proj_en = enabled;
    g_proj_mon_idx = monitor_index;
    g_proj_top = topmost;
    g_proj_hide_cur = hide_cursor;
    ensure_proj_window();
    LeaveCriticalSection(&g_comp_cs);
}

uint32_t studio_win_comp_render(uint32_t clean_feed_bypass, float zoom, float pan_x, float pan_y, uint32_t mon_w, uint32_t mon_h, uint8_t *mon_out, size_t mon_cap) {
    studio_win_comp_init();
    EnterCriticalSection(&g_comp_cs);
    if (!g_dev) { LeaveCriticalSection(&g_comp_cs); return 0u; }

    if (sw_video_copy_latest(&g_cur_frame, &g_last_vid_seq)) {
        upload_video_textures();
    }

    // 1. Display 1 sRGB RGBA (zoomed/panned) export for Blood UI ExternalSlot 0
    uint32_t ok = 0u;
    if (mon_w > 0 && mon_h > 0 && mon_out && mon_cap >= (size_t)mon_w * mon_h * 4u) {
        if (ensure_rt(mon_w, mon_h, &g_mon_rt, &g_mon_rtv, &g_mon_stage, &g_mon_tw, &g_mon_th)) {
            render_scene_to_rtv(g_mon_rtv, mon_w, mon_h, !clean_feed_bypass, zoom, pan_x, pan_y);
            ID3D11DeviceContext_CopyResource(g_ctx, (ID3D11Resource *)g_mon_stage, (ID3D11Resource *)g_mon_rt);
            D3D11_MAPPED_SUBRESOURCE ms;
            if (SUCCEEDED(ID3D11DeviceContext_Map(g_ctx, (ID3D11Resource *)g_mon_stage, 0, D3D11_MAP_READ, 0, &ms))) {
                for (uint32_t y = 0; y < mon_h; y++) {
                    memcpy(mon_out + (size_t)y * mon_w * 4u, (const uint8_t *)ms.pData + (size_t)y * ms.RowPitch, (size_t)mon_w * 4u);
                }
                ID3D11DeviceContext_Unmap(g_ctx, (ID3D11Resource *)g_mon_stage, 0);
                ok = 1u;
            }
        }
    }

    // 2. Unzoomed composited target for LAN preview & FullRecorder (720p max readback)
    uint32_t uw = 1280u, uh = 720u;
    if (ensure_rt(uw, uh, &g_unz_rt, &g_unz_rtv, &g_unz_stage, &g_unz_tw, &g_unz_th)) {
        render_scene_to_rtv(g_unz_rtv, uw, uh, !clean_feed_bypass, 1.0f, 0.5f, 0.5f);
        ID3D11DeviceContext_CopyResource(g_ctx, (ID3D11Resource *)g_unz_stage, (ID3D11Resource *)g_unz_rt);
        D3D11_MAPPED_SUBRESOURCE ms;
        if (SUCCEEDED(ID3D11DeviceContext_Map(g_ctx, (ID3D11Resource *)g_unz_stage, 0, D3D11_MAP_READ, 0, &ms))) {
            size_t need = (size_t)uw * uh * 4u;
            if (!g_unz_cpu || g_unz_cw != uw || g_unz_ch != uh) {
                uint8_t *p = (uint8_t *)realloc(g_unz_cpu, need);
                if (p) { g_unz_cpu = p; g_unz_cw = uw; g_unz_ch = uh; }
            }
            if (g_unz_cpu) {
                for (uint32_t y = 0; y < uh; y++) {
                    memcpy(g_unz_cpu + (size_t)y * uw * 4u, (const uint8_t *)ms.pData + (size_t)y * ms.RowPitch, (size_t)uw * 4u);
                }
            }
            ID3D11DeviceContext_Unmap(g_ctx, (ID3D11Resource *)g_unz_stage, 0);
        }
    }

    // 3. Display 2 clean projector (NEVER zoomed!)
    ensure_proj_window();
    if (g_proj_en && g_proj_sc && g_proj_rtv && g_proj_w > 0 && g_proj_h > 0) {
        render_scene_to_rtv(g_proj_rtv, g_proj_w, g_proj_h, !clean_feed_bypass, 1.0f, 0.5f, 0.5f);
        IDXGISwapChain_Present(g_proj_sc, 0, 0);
    }

    LeaveCriticalSection(&g_comp_cs);
    return ok;
}

size_t studio_win_comp_readback_unzoomed(uint8_t *out, size_t cap, uint32_t max_w, uint32_t max_h, uint32_t *out_w, uint32_t *out_h) {
    if (out_w) *out_w = 0;
    if (out_h) *out_h = 0;
    if (!out || cap == 0) return 0;
    studio_win_comp_init();
    size_t ret = 0;
    EnterCriticalSection(&g_comp_cs);
    if (g_unz_cpu && g_unz_cw > 0 && g_unz_ch > 0) {
        uint32_t dw = g_unz_cw, dh = g_unz_ch;
        if (max_w > 0 && max_h > 0 && (dw > max_w || dh > max_h)) {
            double sx = (double)max_w / (double)dw;
            double sy = (double)max_h / (double)dh;
            double s = sx < sy ? sx : sy;
            dw = (uint32_t)((double)dw * s);
            dh = (uint32_t)((double)dh * s);
            if (dw < 1) dw = 1;
            if (dh < 1) dh = 1;
        }
        size_t need = (size_t)dw * dh * 4u;
        if (cap >= need) {
            sw_rgba_downscale_bilinear(g_unz_cpu, g_unz_cw, g_unz_ch, out, dw, dh);
            if (out_w) *out_w = dw;
            if (out_h) *out_h = dh;
            ret = need;
        }
    }
    LeaveCriticalSection(&g_comp_cs);
    return ret;
}

void sw_comp_shutdown(void) {
    if (!InterlockedCompareExchange(&g_comp_inited, 0, 0)) return;
    EnterCriticalSection(&g_comp_cs);
    release_proj_window();
    LeaveCriticalSection(&g_comp_cs);
}

#endif // _WIN32
