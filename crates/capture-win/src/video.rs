use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use protocol::{CaptureDeviceInfo, TEST_PATTERN_DEVICE_ID};
use tracing::{info, warn};

use windows::core::{Interface, GUID, PWSTR};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFActivate, IMFAttributes, IMFMediaSource, IMFMediaType, IMFSourceReader,
    MFCreateAttributes, MFCreateSourceReaderFromMediaSource, MFEnumDeviceSources, MFShutdown,
    MFStartup, MFVideoFormat_NV12, MFVideoFormat_RGB32, MF_API_VERSION,
    MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, MF_LOW_LATENCY, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_SUBTYPE, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_FLAG, MF_SOURCE_READERF_ERROR,
    MF_SOURCE_READERF_STREAMTICK,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Nv12,
    Rgba8,
}

impl PixelFormat {
    pub fn as_str(&self) -> &'static str {
        match self {
            PixelFormat::Nv12 => "NV12",
            PixelFormat::Rgba8 => "RGBA8",
        }
    }
}

#[derive(Debug, Clone)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub data: Vec<u8>,
    pub captured_at: Instant,
    pub sequence: u64,
}

#[derive(Debug, Clone, Default)]
pub struct CaptureTelemetry {
    pub fps: f32,
    pub width: u32,
    pub height: u32,
    pub pixel_format: String,
    pub signal_locked: bool,
}

struct ComGuard;
impl ComGuard {
    fn init() -> Self {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _ = MFStartup(MF_API_VERSION, 0);
        }
        Self
    }
}
impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

pub fn enumerate_video_devices() -> Vec<CaptureDeviceInfo> {
    let mut devices = Vec::new();
    let _com = ComGuard::init();

    unsafe {
        let mut attrs: Option<IMFAttributes> = None;
        if MFCreateAttributes(&mut attrs, 1).is_ok() {
            if let Some(attrs) = attrs {
                let _ = attrs.SetGUID(
                    &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
                    &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
                );
                let mut pp_devices: *mut Option<IMFActivate> = std::ptr::null_mut();
                let mut count: u32 = 0;
                if MFEnumDeviceSources(&attrs, &mut pp_devices, &mut count).is_ok()
                    && !pp_devices.is_null()
                {
                    let slice = std::slice::from_raw_parts(pp_devices, count as usize);
                    for item in slice {
                        if let Some(activate) = item {
                            let name = get_allocated_string(
                                activate,
                                &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
                            )
                            .unwrap_or_else(|| "Unknown Capture Device".to_string());
                            let id = get_allocated_string(
                                activate,
                                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
                            )
                            .unwrap_or_else(|| name.clone());
                            devices.push(CaptureDeviceInfo {
                                id,
                                name,
                                is_synthetic: false,
                            });
                        }
                    }
                    // Free each COM slot before freeing array
                    let mut_slice = std::slice::from_raw_parts_mut(pp_devices, count as usize);
                    for slot in mut_slice {
                        let _ = slot.take();
                    }
                    CoTaskMemFree(Some(pp_devices as *const std::ffi::c_void));
                }
            }
        }
    }

    devices.push(CaptureDeviceInfo {
        id: TEST_PATTERN_DEVICE_ID.to_string(),
        name: "Test Pattern (1080p60)".to_string(),
        is_synthetic: true,
    });
    devices
}

pub fn find_preferred_device(devices: &[CaptureDeviceInfo]) -> String {
    if let Some(d) = devices
        .iter()
        .find(|d| !d.is_synthetic && d.name.to_ascii_lowercase().contains("gamelink"))
    {
        return d.id.clone();
    }
    if let Some(d) = devices.iter().find(|d| !d.is_synthetic) {
        return d.id.clone();
    }
    TEST_PATTERN_DEVICE_ID.to_string()
}

unsafe fn get_allocated_string(activate: &IMFActivate, key: &GUID) -> Option<String> {
    let mut ptr: PWSTR = PWSTR::null();
    let mut len: u32 = 0;
    if activate.GetAllocatedString(key, &mut ptr, &mut len).is_ok() && !ptr.is_null() {
        let s = ptr.to_string().ok();
        CoTaskMemFree(Some(ptr.0 as *const std::ffi::c_void));
        s
    } else {
        None
    }
}

pub struct VideoCaptureHandle {
    latest: Arc<Mutex<Option<VideoFrame>>>,
    desired_device: Arc<Mutex<String>>,
    switch_flag: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    fps_bits: Arc<AtomicU32>,
    width: Arc<AtomicU32>,
    height: Arc<AtomicU32>,
    signal_locked: Arc<AtomicBool>,
    format_label: Arc<Mutex<String>>,
    recorder_active: Arc<AtomicBool>,
    recorder_tx: Arc<Mutex<Option<std::sync::mpsc::SyncSender<VideoFrame>>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl VideoCaptureHandle {
    pub fn start(initial_device_id: String) -> Self {
        let latest = Arc::new(Mutex::new(None));
        let desired_device = Arc::new(Mutex::new(initial_device_id));
        let switch_flag = Arc::new(AtomicBool::new(false));
        let running = Arc::new(AtomicBool::new(true));
        let fps_bits = Arc::new(AtomicU32::new(0.0f32.to_bits()));
        let width = Arc::new(AtomicU32::new(0));
        let height = Arc::new(AtomicU32::new(0));
        let signal_locked = Arc::new(AtomicBool::new(false));
        let format_label = Arc::new(Mutex::new("NONE".to_string()));
        let recorder_active = Arc::new(AtomicBool::new(false));
        let recorder_tx: Arc<Mutex<Option<std::sync::mpsc::SyncSender<VideoFrame>>>> =
            Arc::new(Mutex::new(None));

        let latest_c = Arc::clone(&latest);
        let desired_c = Arc::clone(&desired_device);
        let switch_c = Arc::clone(&switch_flag);
        let running_c = Arc::clone(&running);
        let fps_c = Arc::clone(&fps_bits);
        let w_c = Arc::clone(&width);
        let h_c = Arc::clone(&height);
        let lock_c = Arc::clone(&signal_locked);
        let fmt_c = Arc::clone(&format_label);
        let rec_active_c = Arc::clone(&recorder_active);
        let rec_tx_c = Arc::clone(&recorder_tx);

        let thread = std::thread::Builder::new()
            .name("capture-video".into())
            .spawn(move || {
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                }
                let _com = ComGuard::init();
                let mut seq: u64 = 0;

                while running_c.load(Ordering::Relaxed) {
                    switch_c.store(false, Ordering::Relaxed);
                    let dev_id = desired_c.lock().unwrap().clone();

                    if dev_id == TEST_PATTERN_DEVICE_ID {
                        run_test_pattern(
                            &latest_c,
                            &running_c,
                            &switch_c,
                            &fps_c,
                            &w_c,
                            &h_c,
                            &lock_c,
                            &fmt_c,
                            &rec_active_c,
                            &rec_tx_c,
                            &mut seq,
                        );
                    } else {
                        match run_mf_capture(
                            &dev_id,
                            &latest_c,
                            &running_c,
                            &switch_c,
                            &fps_c,
                            &w_c,
                            &h_c,
                            &lock_c,
                            &fmt_c,
                            &rec_active_c,
                            &rec_tx_c,
                            &mut seq,
                        ) {
                            Ok(()) => {}
                            Err(err) => {
                                warn!("Media Foundation capture error on '{dev_id}': {err:#}");
                                lock_c.store(false, Ordering::Relaxed);
                                fps_c.store(0.0f32.to_bits(), Ordering::Relaxed);
                                let sleep_until = Instant::now() + Duration::from_millis(500);
                                while running_c.load(Ordering::Relaxed)
                                    && !switch_c.load(Ordering::Relaxed)
                                    && Instant::now() < sleep_until
                                {
                                    std::thread::sleep(Duration::from_millis(50));
                                }
                            }
                        }
                    }
                }
            })
            .expect("spawn video capture thread");

        Self {
            latest,
            desired_device,
            switch_flag,
            running,
            fps_bits,
            width,
            height,
            signal_locked,
            format_label,
            recorder_active,
            recorder_tx,
            thread: Some(thread),
        }
    }

    pub fn set_recorder_sink(&self, sink: Option<std::sync::mpsc::SyncSender<VideoFrame>>) {
        let active = sink.is_some();
        *self.recorder_tx.lock().unwrap() = sink;
        self.recorder_active.store(active, Ordering::Release);
    }

    pub fn select_device(&self, device_id: String) {
        let mut g = self.desired_device.lock().unwrap();
        if *g != device_id {
            *g = device_id;
            self.switch_flag.store(true, Ordering::Relaxed);
        }
    }

    pub fn active_device(&self) -> String {
        self.desired_device.lock().unwrap().clone()
    }

    pub fn take_latest_frame(&self, last_seen_seq: u64) -> Option<VideoFrame> {
        let guard = self.latest.lock().ok()?;
        let frame = guard.as_ref()?;
        if frame.sequence > last_seen_seq {
            Some(frame.clone())
        } else {
            None
        }
    }

    pub fn snapshot_latest_frame(&self) -> Option<VideoFrame> {
        self.latest.lock().ok()?.as_ref().cloned()
    }

    pub fn telemetry(&self) -> CaptureTelemetry {
        CaptureTelemetry {
            fps: f32::from_bits(self.fps_bits.load(Ordering::Relaxed)),
            width: self.width.load(Ordering::Relaxed),
            height: self.height.load(Ordering::Relaxed),
            pixel_format: self.format_label.lock().unwrap().clone(),
            signal_locked: self.signal_locked.load(Ordering::Relaxed),
        }
    }
}

impl Drop for VideoCaptureHandle {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        self.switch_flag.store(true, Ordering::Relaxed);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_test_pattern(
    latest: &Arc<Mutex<Option<VideoFrame>>>,
    running: &Arc<AtomicBool>,
    switch_flag: &Arc<AtomicBool>,
    fps_bits: &Arc<AtomicU32>,
    w_out: &Arc<AtomicU32>,
    h_out: &Arc<AtomicU32>,
    signal_locked: &Arc<AtomicBool>,
    fmt_out: &Arc<Mutex<String>>,
    recorder_active: &Arc<AtomicBool>,
    recorder_tx: &Arc<Mutex<Option<std::sync::mpsc::SyncSender<VideoFrame>>>>,
    seq: &mut u64,
) {
    let width: u32 = 1920;
    let height: u32 = 1080;
    w_out.store(width, Ordering::Relaxed);
    h_out.store(height, Ordering::Relaxed);
    signal_locked.store(true, Ordering::Relaxed);
    *fmt_out.lock().unwrap() = "RGBA8 (Test)".to_string();

    // SMPTE-style color bars base buffer
    let bars: [[u8; 4]; 8] = [
        [204, 204, 204, 255],
        [204, 204, 0, 255],
        [0, 204, 204, 255],
        [0, 204, 0, 255],
        [204, 0, 204, 255],
        [204, 0, 0, 255],
        [0, 0, 204, 255],
        [24, 28, 36, 255],
    ];
    let mut base = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            let idx = ((y * width + x) * 4) as usize;
            let color = if y < height * 3 / 4 {
                bars[((x * 8) / width).min(7) as usize]
            } else if y < height * 5 / 6 {
                let stripe = ((x * 8) / width).min(7) as usize;
                let v = (stripe as u8) * 32;
                [v, v, v.saturating_add(10), 255]
            } else {
                [18, 22, 30, 255]
            };
            base[idx..idx + 4].copy_from_slice(&color);
        }
    }

    let frame_interval = Duration::from_nanos(16_666_667);
    let mut next_tick = Instant::now();
    let mut fps_timer = Instant::now();
    let mut fps_count: u32 = 0;
    let mut tick: u32 = 0;

    while running.load(Ordering::Relaxed) && !switch_flag.load(Ordering::Relaxed) {
        let mut buf = base.clone();

        // Moving white latency sweep bar
        let bar_x = ((tick * 12) % (width - 28)) as usize;
        for y in (height * 5 / 6 + 12)..(height - 12) {
            let row = (y * width * 4) as usize;
            for dx in 0..24usize {
                let p = row + (bar_x + dx) * 4;
                buf[p] = 255;
                buf[p + 1] = 255;
                buf[p + 2] = 255;
                buf[p + 3] = 255;
            }
        }

        // Subtle animated pulse indicator on top-right
        let pulse = ((tick / 15) % 2) == 0;
        let dot_color = if pulse {
            [40u8, 220, 120, 255]
        } else {
            [20u8, 90, 55, 255]
        };
        for y in 28..52 {
            let row = (y * width * 4) as usize;
            for x in (width - 52)..(width - 28) {
                let p = row + (x as usize) * 4;
                buf[p..p + 4].copy_from_slice(&dot_color);
            }
        }

        *seq += 1;
        tick = tick.wrapping_add(1);
        let frame = VideoFrame {
            width,
            height,
            format: PixelFormat::Rgba8,
            data: buf,
            captured_at: Instant::now(),
            sequence: *seq,
        };
        if recorder_active.load(Ordering::Relaxed) {
            if let Ok(guard) = recorder_tx.try_lock() {
                if let Some(ref tx) = *guard {
                    let _ = tx.try_send(frame.clone());
                }
            }
        }
        if let Ok(mut guard) = latest.lock() {
            *guard = Some(frame);
        }

        fps_count += 1;
        let elapsed = fps_timer.elapsed();
        if elapsed >= Duration::from_millis(500) {
            let fps = fps_count as f32 / elapsed.as_secs_f32();
            fps_bits.store(fps.to_bits(), Ordering::Relaxed);
            fps_count = 0;
            fps_timer = Instant::now();
        }

        next_tick += frame_interval;
        let now = Instant::now();
        if next_tick > now {
            std::thread::sleep(next_tick - now);
        } else {
            next_tick = now;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_mf_capture(
    device_id: &str,
    latest: &Arc<Mutex<Option<VideoFrame>>>,
    running: &Arc<AtomicBool>,
    switch_flag: &Arc<AtomicBool>,
    fps_bits: &Arc<AtomicU32>,
    w_out: &Arc<AtomicU32>,
    h_out: &Arc<AtomicU32>,
    signal_locked: &Arc<AtomicBool>,
    fmt_out: &Arc<Mutex<String>>,
    recorder_active: &Arc<AtomicBool>,
    recorder_tx: &Arc<Mutex<Option<std::sync::mpsc::SyncSender<VideoFrame>>>>,
    seq: &mut u64,
) -> anyhow::Result<()> {
    unsafe {
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.ok_or_else(|| anyhow::anyhow!("MFCreateAttributes returned None"))?;
        attrs.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )?;

        let mut pp_devices: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count: u32 = 0;
        MFEnumDeviceSources(&attrs, &mut pp_devices, &mut count)?;
        if pp_devices.is_null() || count == 0 {
            return Err(anyhow::anyhow!("no video capture devices found"));
        }

        let mut chosen: Option<IMFActivate> = None;
        let slice = std::slice::from_raw_parts(pp_devices, count as usize);
        for item in slice {
            if let Some(act) = item {
                let id = get_allocated_string(
                    act,
                    &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
                )
                .unwrap_or_default();
                let name =
                    get_allocated_string(act, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME).unwrap_or_default();
                if id == device_id || name == device_id {
                    chosen = Some(act.clone());
                    break;
                }
            }
        }
        let mut_slice = std::slice::from_raw_parts_mut(pp_devices, count as usize);
        for slot in mut_slice {
            let _ = slot.take();
        }
        CoTaskMemFree(Some(pp_devices as *const std::ffi::c_void));

        let activate =
            chosen.ok_or_else(|| anyhow::anyhow!("capture device not connected: {device_id}"))?;
        let media_source: IMFMediaSource = activate.ActivateObject()?;

        let mut reader_attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut reader_attrs, 2)?;
        let reader_attrs =
            reader_attrs.ok_or_else(|| anyhow::anyhow!("reader attributes None"))?;
        let _ = reader_attrs.SetUINT32(&MF_LOW_LATENCY, 1);
        let _ = reader_attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);

        let reader: IMFSourceReader =
            MFCreateSourceReaderFromMediaSource(&media_source, &reader_attrs)?;

        let (width, height, format) = configure_best_media_type(&reader)?;
        info!("Capture started: {}x{} {}", width, height, format.as_str());

        w_out.store(width, Ordering::Relaxed);
        h_out.store(height, Ordering::Relaxed);
        *fmt_out.lock().unwrap() = format.as_str().to_string();
        signal_locked.store(false, Ordering::Relaxed);

        let mut fps_timer = Instant::now();
        let mut fps_count: u32 = 0;

        while running.load(Ordering::Relaxed) && !switch_flag.load(Ordering::Relaxed) {
            let mut stream_idx: u32 = 0;
            let mut flags: u32 = 0;
            let mut timestamp: i64 = 0;
            let mut sample = None;

            let hr = reader.ReadSample(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                0,
                Some(&mut stream_idx),
                Some(&mut flags),
                Some(&mut timestamp),
                Some(&mut sample),
            );
            if hr.is_err() {
                let _ = media_source.Shutdown();
                return Err(anyhow::anyhow!("ReadSample failed: {:?}", hr));
            }

            if (flags & (MF_SOURCE_READERF_ERROR.0 as u32)) != 0 {
                let _ = media_source.Shutdown();
                return Err(anyhow::anyhow!("source reader reported stream error"));
            }
            if (flags & (MF_SOURCE_READERF_STREAMTICK.0 as u32)) != 0 {
                continue;
            }

            let Some(sample) = sample else {
                continue;
            };
            let Ok(buffer) = sample.ConvertToContiguousBuffer() else {
                continue;
            };

            let maybe_data = match format {
                PixelFormat::Nv12 => copy_nv12_buffer(&buffer, width, height),
                PixelFormat::Rgba8 => copy_rgb32_to_rgba8(&buffer, width, height),
            };
            let Some(data) = maybe_data else {
                continue;
            };

            *seq += 1;
            signal_locked.store(true, Ordering::Relaxed);
            let frame = VideoFrame {
                width,
                height,
                format,
                data,
                captured_at: Instant::now(),
                sequence: *seq,
            };
            if recorder_active.load(Ordering::Relaxed) {
                if let Ok(guard) = recorder_tx.try_lock() {
                    if let Some(ref tx) = *guard {
                        let _ = tx.try_send(frame.clone());
                    }
                }
            }
            if let Ok(mut guard) = latest.lock() {
                *guard = Some(frame);
            }

            fps_count += 1;
            let elapsed = fps_timer.elapsed();
            if elapsed >= Duration::from_millis(500) {
                let fps = fps_count as f32 / elapsed.as_secs_f32();
                fps_bits.store(fps.to_bits(), Ordering::Relaxed);
                fps_count = 0;
                fps_timer = Instant::now();
            }
        }

        let _ = media_source.Shutdown();
        let _ = MF_SOURCE_READER_FLAG(0);
    }
    Ok(())
}

unsafe fn configure_best_media_type(
    reader: &IMFSourceReader,
) -> anyhow::Result<(u32, u32, PixelFormat)> {
    // Score native media types: prefer NV12, <= 1920x1080, highest fps, highest resolution.
    let mut best_idx: Option<u32> = None;
    let mut best_score: i64 = -1;
    let mut best_is_nv12 = false;

    for idx in 0..256u32 {
        let Ok(mt) = reader.GetNativeMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, idx)
        else {
            break;
        };
        let subtype = mt.GetGUID(&MF_MT_SUBTYPE).unwrap_or_default();
        let packed_size = mt.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
        let w = (packed_size >> 32) as u32;
        let h = (packed_size & 0xFFFF_FFFF) as u32;
        let packed_fps = mt.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0);
        let num = (packed_fps >> 32) as f64;
        let den = (packed_fps & 0xFFFF_FFFF) as f64;
        let fps = if den > 0.0 { num / den } else { 0.0 };

        if w == 0 || h == 0 || w > 1920 || h > 1080 {
            continue;
        }
        let is_nv12 = subtype == MFVideoFormat_NV12;
        let mut score = (fps.round() as i64) * 1000 + (w as i64 * h as i64) / 10000;
        if is_nv12 {
            score += 100_000;
        }
        if score > best_score {
            best_score = score;
            best_idx = Some(idx);
            best_is_nv12 = is_nv12;
        }
    }

    if let Some(idx) = best_idx {
        if let Ok(mt) = reader.GetNativeMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, idx)
        {
            let _ = reader.SetCurrentMediaType(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                None,
                &mt,
            );
            if !best_is_nv12 {
                // Request NV12 output conversion from MF video processor
                if let Ok(out_mt) = clone_type_with_subtype(&mt, &MFVideoFormat_NV12) {
                    let _ = reader.SetCurrentMediaType(
                        MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                        None,
                        &out_mt,
                    );
                }
            }
        }
    }

    let current = reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)?;
    let mut subtype = current.GetGUID(&MF_MT_SUBTYPE).unwrap_or_default();

    let format = if subtype == MFVideoFormat_NV12 {
        PixelFormat::Nv12
    } else {
        // Try setting NV12 explicitly first
        if let Ok(nv12_mt) = clone_type_with_subtype(&current, &MFVideoFormat_NV12) {
            if reader
                .SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &nv12_mt)
                .is_ok()
            {
                subtype = MFVideoFormat_NV12;
            }
        }
        if subtype == MFVideoFormat_NV12 {
            PixelFormat::Nv12
        } else {
            // Fallback to RGB32
            let rgb_mt = clone_type_with_subtype(&current, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                None,
                &rgb_mt,
            )?;
            PixelFormat::Rgba8
        }
    };

    let final_mt = reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)?;
    let packed_size = final_mt.GetUINT64(&MF_MT_FRAME_SIZE)?;
    let width = (packed_size >> 32) as u32;
    let height = (packed_size & 0xFFFF_FFFF) as u32;
    Ok((width, height, format))
}

unsafe fn clone_type_with_subtype(
    src: &IMFMediaType,
    subtype: &GUID,
) -> anyhow::Result<IMFMediaType> {
    let mt = windows::Win32::Media::MediaFoundation::MFCreateMediaType()?;
    mt.SetGUID(&MF_MT_SUBTYPE, subtype)?;
    if let Ok(major) = src.GetGUID(&windows::Win32::Media::MediaFoundation::MF_MT_MAJOR_TYPE) {
        let _ = mt.SetGUID(
            &windows::Win32::Media::MediaFoundation::MF_MT_MAJOR_TYPE,
            &major,
        );
    }
    if let Ok(size) = src.GetUINT64(&MF_MT_FRAME_SIZE) {
        let _ = mt.SetUINT64(&MF_MT_FRAME_SIZE, size);
    }
    if let Ok(fps) = src.GetUINT64(&MF_MT_FRAME_RATE) {
        let _ = mt.SetUINT64(&MF_MT_FRAME_RATE, fps);
    }
    Ok(mt)
}

unsafe fn copy_nv12_buffer(
    buffer: &windows::Win32::Media::MediaFoundation::IMFMediaBuffer,
    width: u32,
    height: u32,
) -> Option<Vec<u8>> {
    let expected = (width as usize) * (height as usize) * 3 / 2;
    let mut out = vec![0u8; expected];

    if let Ok(buf2d) = buffer.cast::<IMF2DBuffer>() {
        if buf2d.ContiguousCopyTo(&mut out).is_ok() {
            return Some(out);
        }
    }

    let mut ptr: *mut u8 = std::ptr::null_mut();
    let mut cur_len: u32 = 0;
    if buffer.Lock(&mut ptr, None, Some(&mut cur_len)).is_ok() && !ptr.is_null() {
        let copy_len = expected.min(cur_len as usize);
        std::ptr::copy_nonoverlapping(ptr, out.as_mut_ptr(), copy_len);
        let _ = buffer.Unlock();
        return Some(out);
    }
    None
}

unsafe fn copy_rgb32_to_rgba8(
    buffer: &windows::Win32::Media::MediaFoundation::IMFMediaBuffer,
    width: u32,
    height: u32,
) -> Option<Vec<u8>> {
    let w = width as usize;
    let h = height as usize;
    let mut out = vec![0u8; w * h * 4];

    if let Ok(buf2d) = buffer.cast::<IMF2DBuffer>() {
        let mut scan0: *mut u8 = std::ptr::null_mut();
        let mut pitch: i32 = 0;
        if buf2d.Lock2D(&mut scan0, &mut pitch).is_ok() && !scan0.is_null() {
            for y in 0..h {
                let row_ptr = scan0.offset((y as isize) * (pitch as isize));
                let row_slice = std::slice::from_raw_parts(row_ptr, w * 4);
                let dst = &mut out[y * w * 4..(y + 1) * w * 4];
                for x in 0..w {
                    let s = x * 4;
                    dst[s] = row_slice[s + 2]; // R
                    dst[s + 1] = row_slice[s + 1]; // G
                    dst[s + 2] = row_slice[s]; // B
                    dst[s + 3] = 255; // A
                }
            }
            let _ = buf2d.Unlock2D();
            return Some(out);
        }
    }

    let mut ptr: *mut u8 = std::ptr::null_mut();
    let mut cur_len: u32 = 0;
    if buffer.Lock(&mut ptr, None, Some(&mut cur_len)).is_ok() && !ptr.is_null() {
        let avail = (cur_len as usize).min(w * h * 4);
        let src = std::slice::from_raw_parts(ptr, avail);
        let pixels = avail / 4;
        for i in 0..pixels {
            let s = i * 4;
            out[s] = src[s + 2];
            out[s + 1] = src[s + 1];
            out[s + 2] = src[s];
            out[s + 3] = 255;
        }
        let _ = buffer.Unlock();
        return Some(out);
    }
    None
}
