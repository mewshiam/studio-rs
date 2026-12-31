use protocol::WindowInfo;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, IsIconic,
    IsWindow, IsWindowVisible, GWL_EXSTYLE, WS_EX_TOOLWINDOW,
};

struct DcGuard {
    hwnd: HWND,
    hdc: HDC,
    is_memory: bool,
}

impl Drop for DcGuard {
    fn drop(&mut self) {
        if !self.hdc.0.is_null() {
            unsafe {
                if self.is_memory {
                    let _ = DeleteDC(self.hdc);
                } else {
                    let _ = ReleaseDC(self.hwnd, self.hdc);
                }
            }
        }
    }
}

struct BitmapGuard(HBITMAP);
impl Drop for BitmapGuard {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0 .0));
            }
        }
    }
}

pub fn enumerate_windows() -> Vec<WindowInfo> {
    let mut windows: Vec<WindowInfo> = Vec::new();
    let ptr = &mut windows as *mut Vec<WindowInfo> as isize;
    unsafe {
        let _ = EnumWindows(Some(enum_windows_proc), LPARAM(ptr));
    }
    windows.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
    windows
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
        return BOOL(1);
    }
    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
        return BOOL(1);
    }
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return BOOL(1);
    }
    let mut rect = RECT::default();
    if GetWindowRect(hwnd, &mut rect).is_err() {
        return BOOL(1);
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width < 64 || height < 64 {
        return BOOL(1);
    }

    let mut buf = vec![0u16; (len + 1) as usize];
    let copied = GetWindowTextW(hwnd, &mut buf);
    if copied <= 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&buf[..copied as usize]);
    if title.trim().is_empty()
        || title == "Program Manager"
        || title == "Windows Input Experience"
    {
        return BOOL(1);
    }

    let list = &mut *(lparam.0 as *mut Vec<WindowInfo>);
    list.push(WindowInfo {
        hwnd: hwnd.0 as isize,
        title,
        width: width as u32,
        height: height as u32,
    });
    BOOL(1)
}

/// Captures a window's contents (including hardware-accelerated DirectComposition/browser surfaces)
/// using `PrintWindow` with `PW_RENDERFULLCONTENT` (0x2). Returns tightly packed RGBA8 pixels.
pub fn capture_window_rgba(hwnd_raw: isize) -> Option<(u32, u32, Vec<u8>)> {
    let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect).ok()?;
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        if width <= 0 || height <= 0 || width > 7680 || height > 4320 {
            return None;
        }

        let screen_dc = GetDC(hwnd);
        if screen_dc.0.is_null() {
            return None;
        }
        let _screen_guard = DcGuard {
            hwnd,
            hdc: screen_dc,
            is_memory: false,
        };

        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.0.is_null() {
            return None;
        }
        let _mem_guard = DcGuard {
            hwnd: HWND::default(),
            hdc: mem_dc,
            is_memory: true,
        };

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // negative => top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let bitmap = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if bitmap.0.is_null() || bits.is_null() {
            return None;
        }
        let _bmp_guard = BitmapGuard(bitmap);

        let old = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
        // PW_RENDERFULLCONTENT = 0x00000002
        let ok = PrintWindow(hwnd, mem_dc, PRINT_WINDOW_FLAGS(2)).as_bool();
        SelectObject(mem_dc, old);

        if !ok {
            return None;
        }

        let pixel_count = (width as usize) * (height as usize);
        let src = std::slice::from_raw_parts(bits as *const u8, pixel_count * 4);
        let mut rgba = vec![0u8; pixel_count * 4];
        for i in 0..pixel_count {
            let s = i * 4;
            rgba[s] = src[s + 2]; // R
            rgba[s + 1] = src[s + 1]; // G
            rgba[s + 2] = src[s]; // B
            rgba[s + 3] = 255; // A
        }
        Some((width as u32, height as u32, rgba))
    }
}

/// Fast bilinear/nearest downscale for streaming captured windows over LAN.
pub fn downscale_rgba(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    max_w: u32,
    max_h: u32,
) -> (u32, u32, Vec<u8>) {
    if src_w <= max_w && src_h <= max_h {
        return (src_w, src_h, src.to_vec());
    }
    let scale = (max_w as f32 / src_w as f32).min(max_h as f32 / src_h as f32);
    let dst_w = ((src_w as f32 * scale).round() as u32).max(2);
    let dst_h = ((src_h as f32 * scale).round() as u32).max(2);
    let mut dst = vec![0u8; (dst_w * dst_h * 4) as usize];

    for y in 0..dst_h {
        let sy = ((y as u64 * src_h as u64) / dst_h as u64) as u32;
        for x in 0..dst_w {
            let sx = ((x as u64 * src_w as u64) / dst_w as u64) as u32;
            let si = ((sy * src_w + sx) * 4) as usize;
            let di = ((y * dst_w + x) * 4) as usize;
            dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
    (dst_w, dst_h, dst)
}
