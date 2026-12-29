use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tracing::{info, warn};

use crate::audio::{AudioEngine, RecordedAudioChunk, ResamplerState};
use crate::video::{PixelFormat, VideoCaptureHandle, VideoFrame};

const RECORDINGS_DIR: &str = "recordings";
const MP4_AUDIO_RATE: u32 = 48_000;
const WHISPER_WAV_RATE: u32 = 16_000;

#[derive(Debug, Clone)]
pub struct CompletedRecording {
    pub mp4_path: Option<PathBuf>,
    pub wav_path: PathBuf,
    pub duration_secs: f32,
    pub mp4_error: Option<String>,
}

/// Converts RGBA8 pixels to BT.709 limited-range NV12, rounding odd dimensions down to even.
pub fn rgba8_to_nv12(rgba: &[u8], width: u32, height: u32) -> (u32, u32, Vec<u8>) {
    let w = (width & !1) as usize;
    let h = (height & !1) as usize;
    let src_w = width as usize;
    if w == 0 || h == 0 || rgba.len() < src_w * (height as usize) * 4 {
        return (0, 0, Vec::new());
    }
    let y_len = w * h;
    let uv_len = y_len / 2;
    let mut out = vec![0u8; y_len + uv_len];

    for y in 0..h {
        let src_row = y * src_w * 4;
        let dst_row = y * w;
        for x in 0..w {
            let p = src_row + x * 4;
            let r = rgba[p] as f32;
            let g = rgba[p + 1] as f32;
            let b = rgba[p + 2] as f32;
            // BT.709 limited-range Y [16..235]
            let luma = (16.0 + 0.1826 * r + 0.6142 * g + 0.0620 * b).round();
            out[dst_row + x] = luma.clamp(16.0, 235.0) as u8;
        }
    }

    for y in (0..h).step_by(2) {
        let row0 = y * src_w * 4;
        let row1 = (y + 1) * src_w * 4;
        let uv_row = y_len + (y / 2) * w;
        for x in (0..w).step_by(2) {
            let p00 = row0 + x * 4;
            let p01 = row0 + (x + 1) * 4;
            let p10 = row1 + x * 4;
            let p11 = row1 + (x + 1) * 4;
            let r = (rgba[p00] as f32 + rgba[p01] as f32 + rgba[p10] as f32 + rgba[p11] as f32) * 0.25;
            let g = (rgba[p00 + 1] as f32 + rgba[p01 + 1] as f32 + rgba[p10 + 1] as f32 + rgba[p11 + 1] as f32) * 0.25;
            let b = (rgba[p00 + 2] as f32 + rgba[p01 + 2] as f32 + rgba[p10 + 2] as f32 + rgba[p11 + 2] as f32) * 0.25;
            // BT.709 limited-range Cb/Cr [16..240]
            let u = (128.0 - 0.1006 * r - 0.3386 * g + 0.4392 * b).round();
            let v = (128.0 + 0.4392 * r - 0.3989 * g - 0.0403 * b).round();
            out[uv_row + x] = u.clamp(16.0, 240.0) as u8;
            out[uv_row + x + 1] = v.clamp(16.0, 240.0) as u8;
        }
    }

    (w as u32, h as u32, out)
}

/// Ensures NV12 buffers have even dimensions with tight row packing.
#[allow(dead_code)]
fn ensure_even_nv12(data: &[u8], width: u32, height: u32) -> (u32, u32, Vec<u8>) {
    let even_w = width & !1;
    let even_h = height & !1;
    if even_w == width && even_h == height {
        let expected = (width as usize) * (height as usize) * 3 / 2;
        if data.len() >= expected {
            return (width, height, data[..expected].to_vec());
        }
    }
    let sw = width as usize;
    let sh = height as usize;
    let ew = even_w as usize;
    let eh = even_h as usize;
    let mut out = vec![0u8; ew * eh * 3 / 2];
    let src_uv_off = sw * sh;
    let dst_uv_off = ew * eh;
    if data.len() >= src_uv_off + (sw / 2) * (sh / 2) * 2 {
        for y in 0..eh {
            out[y * ew..y * ew + ew].copy_from_slice(&data[y * sw..y * sw + ew]);
        }
        for y in 0..(eh / 2) {
            out[dst_uv_off + y * ew..dst_uv_off + y * ew + ew]
                .copy_from_slice(&data[src_uv_off + y * sw..src_uv_off + y * sw + ew]);
        }
    }
    (even_w, even_h, out)
}

/// Writes 16 kHz mono 16-bit PCM WAV files suitable for whisper-server.exe.
pub struct WavWriter {
    writer: BufWriter<File>,
    resampler: Option<(u32, ResamplerState)>,
    sample_count: u64,
    pcm_buf: Vec<u8>,
}

impl WavWriter {
    pub fn create(path: &Path) -> std::io::Result<Self> {
        let file = File::create(path)?;
        let mut writer = BufWriter::with_capacity(64 * 1024, file);
        // Reserve 44-byte RIFF/WAVE header, patched on finalize().
        writer.write_all(&[0u8; 44])?;
        Ok(Self {
            writer,
            resampler: None,
            sample_count: 0,
            pcm_buf: Vec::with_capacity(8192),
        })
    }

    pub fn push_chunk(&mut self, chunk: &RecordedAudioChunk) -> std::io::Result<()> {
        let in_rate = chunk.sample_rate.max(1);
        let need_new = match self.resampler {
            Some((r, _)) => r != in_rate,
            None => true,
        };
        if need_new {
            self.resampler = Some((in_rate, ResamplerState::new(in_rate, WHISPER_WAV_RATE)));
        }
        let (_, ref mut resampler) = self.resampler.as_mut().unwrap();
        self.pcm_buf.clear();
        for pair in chunk.stereo_f32.chunks_exact(2) {
            let mono = (pair[0] + pair[1]) * 0.5;
            resampler.push_frame(mono, mono, |ol, _| {
                let s = (ol.clamp(-1.0, 1.0) * 32767.0).round() as i16;
                self.pcm_buf.extend_from_slice(&s.to_le_bytes());
                self.sample_count += 1;
            });
        }
        if !self.pcm_buf.is_empty() {
            self.writer.write_all(&self.pcm_buf)?;
        }
        Ok(())
    }

    pub fn sample_count(&self) -> u64 {
        self.sample_count
    }

    pub fn finalize(mut self) -> std::io::Result<()> {
        self.writer.flush()?;
        let data_bytes = (self.sample_count * 2).min(u32::MAX as u64 - 36) as u32;
        let riff_size = data_bytes.saturating_add(36);
        let mut header = [0u8; 44];
        header[0..4].copy_from_slice(b"RIFF");
        header[4..8].copy_from_slice(&riff_size.to_le_bytes());
        header[8..12].copy_from_slice(b"WAVE");
        header[12..16].copy_from_slice(b"fmt ");
        header[16..20].copy_from_slice(&16u32.to_le_bytes()); // PCM chunk size
        header[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM format
        header[22..24].copy_from_slice(&1u16.to_le_bytes()); // mono
        header[24..28].copy_from_slice(&WHISPER_WAV_RATE.to_le_bytes());
        header[28..32].copy_from_slice(&(WHISPER_WAV_RATE * 2).to_le_bytes()); // byte rate
        header[32..34].copy_from_slice(&2u16.to_le_bytes()); // block align
        header[34..36].copy_from_slice(&16u16.to_le_bytes()); // bits per sample
        header[36..40].copy_from_slice(b"data");
        header[40..44].copy_from_slice(&data_bytes.to_le_bytes());

        self.writer.seek(SeekFrom::Start(0))?;
        self.writer.write_all(&header)?;
        self.writer.flush()
    }
}

pub struct HotRecorder {
    recording: bool,
    started_at: Option<Instant>,
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    completed_rx: Option<mpsc::Receiver<CompletedRecording>>,
}

impl Default for HotRecorder {
    fn default() -> Self {
        Self::new()
    }
}

impl HotRecorder {
    pub fn new() -> Self {
        Self {
            recording: false,
            started_at: None,
            stop_flag: Arc::new(AtomicBool::new(false)),
            worker: None,
            completed_rx: None,
        }
    }

    pub fn is_recording(&self) -> bool {
        self.recording
    }

    pub fn elapsed_secs(&self) -> f32 {
        if self.recording {
            self.started_at
                .map(|t| t.elapsed().as_secs_f32())
                .unwrap_or(0.0)
        } else {
            0.0
        }
    }

    pub fn start(
        &mut self,
        video: &VideoCaptureHandle,
        audio: &AudioEngine,
    ) -> anyhow::Result<PathBuf> {
        if self.recording {
            return Err(anyhow::anyhow!("recording already active"));
        }
        // Reap any previous finished worker before starting a new one.
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        self.completed_rx = None;

        std::fs::create_dir_all(RECORDINGS_DIR)?;
        let stem = format_local_timestamp_stem();
        let mp4_path = PathBuf::from(RECORDINGS_DIR).join(format!("rec_{stem}.mp4"));
        let wav_path = PathBuf::from(RECORDINGS_DIR).join(format!("rec_{stem}.wav"));

        let (vid_tx, vid_rx) = mpsc::sync_channel::<VideoFrame>(8);
        let (aud_tx, aud_rx) = mpsc::sync_channel::<RecordedAudioChunk>(64);
        let (done_tx, done_rx) = mpsc::channel::<CompletedRecording>();

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_c = Arc::clone(&stop_flag);
        let started_at = Instant::now();
        let mp4_c = mp4_path.clone();
        let wav_c = wav_path.clone();

        let worker = std::thread::Builder::new()
            .name("hot-recorder".into())
            .spawn(move || {
                let completed = run_recorder_worker(mp4_c, wav_c, started_at, stop_c, vid_rx, aud_rx);
                let _ = done_tx.send(completed);
            })?;

        // Attach non-blocking sinks to raw System 1 capture streams only.
        video.set_recorder_sink(Some(vid_tx));
        audio.set_recorder_sink(Some(aud_tx));

        self.recording = true;
        self.started_at = Some(started_at);
        self.stop_flag = stop_flag;
        self.worker = Some(worker);
        self.completed_rx = Some(done_rx);

        info!("Hot recording started -> {}", mp4_path.display());
        Ok(mp4_path)
    }

    /// Detaches raw capture sinks immediately and signals the background writer to finalize.
    pub fn stop_async(&mut self, video: &VideoCaptureHandle, audio: &AudioEngine) {
        if !self.recording {
            return;
        }
        video.set_recorder_sink(None);
        audio.set_recorder_sink(None);
        self.stop_flag.store(true, Ordering::Release);
        self.recording = false;
        self.started_at = None;
        info!("Hot recording stopping (finalizing in background)");
    }

    pub fn try_take_completed(&mut self) -> Option<CompletedRecording> {
        let res = match self.completed_rx.as_ref() {
            Some(rx) => match rx.try_recv() {
                Ok(c) => Some(c),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.completed_rx = None;
                    None
                }
            },
            None => None,
        };
        if res.is_some() {
            self.completed_rx = None;
            if let Some(handle) = self.worker.take() {
                let _ = handle.join();
            }
        }
        res
    }
}

impl Drop for HotRecorder {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn format_local_timestamp_stem() -> String {
    #[cfg(windows)]
    unsafe {
        let st = windows::Win32::System::SystemInformation::GetLocalTime();
        format!(
            "{:04}{:02}{:02}_{:02}{:02}{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    }
    #[cfg(not(windows))]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!("{secs}")
    }
}

#[cfg(windows)]
struct MfMp4Writer {
    writer: windows::Win32::Media::MediaFoundation::IMFSinkWriter,
    video_stream: u32,
    audio_stream: u32,
    width: u32,
    height: u32,
    last_video_ts_100ns: i64,
    audio_resampler: Option<(u32, ResamplerState)>,
    total_audio_frames: u64,
}

#[cfg(windows)]
impl MfMp4Writer {
    fn create(path: &Path, width: u32, height: u32) -> anyhow::Result<Self> {
        use windows::core::PCWSTR;
        use windows::Win32::Media::MediaFoundation::{
            IMFByteStream, IMFAttributes, MFAudioFormat_AAC, MFAudioFormat_PCM,
            MFCreateAttributes, MFCreateMediaType, MFCreateSinkWriterFromURL, MFMediaType_Audio,
            MFMediaType_Video, MFVideoFormat_H264, MFVideoFormat_NV12,
            MFVideoInterlace_Progressive, MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
            MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS,
            MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE,
            MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO,
            MF_MT_SUBTYPE, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
        };

        let even_w = width & !1;
        let even_h = height & !1;
        if even_w < 16 || even_h < 16 {
            return Err(anyhow::anyhow!("invalid video dimensions: {width}x{height}"));
        }

        let wide: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        unsafe {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.ok_or_else(|| anyhow::anyhow!("MFCreateAttributes returned None"))?;
            let _ = attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);

            let writer = MFCreateSinkWriterFromURL(
                PCWSTR(wide.as_ptr()),
                Option::<&IMFByteStream>::None,
                &attrs,
            )?;

            // Video output: H.264 8 Mbps 60fps
            let v_out = MFCreateMediaType()?;
            v_out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            v_out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            v_out.SetUINT32(&MF_MT_AVG_BITRATE, 8_000_000)?;
            v_out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            v_out.SetUINT64(&MF_MT_FRAME_SIZE, ((even_w as u64) << 32) | (even_h as u64))?;
            v_out.SetUINT64(&MF_MT_FRAME_RATE, (60u64 << 32) | 1)?;
            v_out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
            let video_stream = writer.AddStream(&v_out)?;

            // Video input: NV12
            let v_in = MFCreateMediaType()?;
            v_in.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            v_in.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            v_in.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            v_in.SetUINT64(&MF_MT_FRAME_SIZE, ((even_w as u64) << 32) | (even_h as u64))?;
            v_in.SetUINT64(&MF_MT_FRAME_RATE, (60u64 << 32) | 1)?;
            v_in.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
            writer.SetInputMediaType(video_stream, &v_in, None)?;

            // Audio output: AAC 48kHz stereo 192kbps
            let a_out = MFCreateMediaType()?;
            a_out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            a_out.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
            a_out.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            a_out.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, MP4_AUDIO_RATE)?;
            a_out.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            a_out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24_000)?;
            let audio_stream = writer.AddStream(&a_out)?;

            // Audio input: PCM 48kHz stereo 16-bit
            let a_in = MFCreateMediaType()?;
            a_in.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            a_in.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            a_in.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            a_in.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, MP4_AUDIO_RATE)?;
            a_in.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            a_in.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            a_in.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MP4_AUDIO_RATE * 4)?;
            writer.SetInputMediaType(audio_stream, &a_in, None)?;

            writer.BeginWriting()?;

            Ok(Self {
                writer,
                video_stream,
                audio_stream,
                width: even_w,
                height: even_h,
                last_video_ts_100ns: -1,
                audio_resampler: None,
                total_audio_frames: 0,
            })
        }
    }

    fn write_video_nv12(&mut self, nv12: &[u8], ts_100ns: i64) -> anyhow::Result<()> {
        use windows::Win32::Media::MediaFoundation::{MFCreateMemoryBuffer, MFCreateSample};

        let expected = (self.width as usize) * (self.height as usize) * 3 / 2;
        if nv12.len() < expected {
            return Ok(());
        }
        let sample_ts = if self.last_video_ts_100ns >= 0 && ts_100ns <= self.last_video_ts_100ns {
            self.last_video_ts_100ns + 10_000 // +1ms min monotonic step
        } else {
            ts_100ns.max(0)
        };
        let duration = if self.last_video_ts_100ns >= 0 {
            (sample_ts - self.last_video_ts_100ns).clamp(10_000, 1_000_000)
        } else {
            166_667 // ~60fps initial frame duration
        };
        self.last_video_ts_100ns = sample_ts;

        unsafe {
            let buffer = MFCreateMemoryBuffer(expected as u32)?;
            let mut ptr: *mut u8 = std::ptr::null_mut();
            buffer.Lock(&mut ptr, None, None)?;
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(nv12.as_ptr(), ptr, expected);
            }
            let _ = buffer.Unlock();
            buffer.SetCurrentLength(expected as u32)?;

            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(sample_ts)?;
            sample.SetSampleDuration(duration)?;
            self.writer.WriteSample(self.video_stream, &sample)?;
        }
        Ok(())
    }

    fn write_audio_chunk(&mut self, chunk: &RecordedAudioChunk) -> anyhow::Result<()> {
        use windows::Win32::Media::MediaFoundation::{MFCreateMemoryBuffer, MFCreateSample};

        let in_rate = chunk.sample_rate.max(1);
        let need_new = match self.audio_resampler {
            Some((r, _)) => r != in_rate,
            None => true,
        };
        if need_new {
            self.audio_resampler = Some((in_rate, ResamplerState::new(in_rate, MP4_AUDIO_RATE)));
        }
        let (_, ref mut resampler) = self.audio_resampler.as_mut().unwrap();

        let mut pcm = Vec::with_capacity(chunk.stereo_f32.len() * 2 + 64);
        let mut frames_emitted: u64 = 0;
        for pair in chunk.stereo_f32.chunks_exact(2) {
            resampler.push_frame(pair[0], pair[1], |ol, or| {
                let l = (ol.clamp(-1.0, 1.0) * 32767.0).round() as i16;
                let r = (or.clamp(-1.0, 1.0) * 32767.0).round() as i16;
                pcm.extend_from_slice(&l.to_le_bytes());
                pcm.extend_from_slice(&r.to_le_bytes());
                frames_emitted += 1;
            });
        }
        if frames_emitted == 0 || pcm.is_empty() {
            return Ok(());
        }

        let ts_100ns = (self.total_audio_frames as i128 * 10_000_000 / MP4_AUDIO_RATE as i128) as i64;
        let dur_100ns = (frames_emitted as i128 * 10_000_000 / MP4_AUDIO_RATE as i128) as i64;
        self.total_audio_frames += frames_emitted;

        unsafe {
            let buffer = MFCreateMemoryBuffer(pcm.len() as u32)?;
            let mut ptr: *mut u8 = std::ptr::null_mut();
            buffer.Lock(&mut ptr, None, None)?;
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(pcm.as_ptr(), ptr, pcm.len());
            }
            let _ = buffer.Unlock();
            buffer.SetCurrentLength(pcm.len() as u32)?;

            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(ts_100ns)?;
            sample.SetSampleDuration(dur_100ns.max(1))?;
            self.writer.WriteSample(self.audio_stream, &sample)?;
        }
        Ok(())
    }

    fn finalize(self) -> anyhow::Result<()> {
        unsafe {
            self.writer.Finalize()?;
        }
        Ok(())
    }
}

fn run_recorder_worker(
    mp4_path: PathBuf,
    wav_path: PathBuf,
    started_at: Instant,
    stop_flag: Arc<AtomicBool>,
    vid_rx: mpsc::Receiver<VideoFrame>,
    aud_rx: mpsc::Receiver<RecordedAudioChunk>,
) -> CompletedRecording {
    #[cfg(windows)]
    struct MfGuard;
    #[cfg(windows)]
    impl MfGuard {
        fn init() -> Self {
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(
                    None,
                    windows::Win32::System::Com::COINIT_MULTITHREADED,
                );
                let _ = windows::Win32::Media::MediaFoundation::MFStartup(
                    windows::Win32::Media::MediaFoundation::MF_API_VERSION,
                    0,
                );
            }
            Self
        }
    }
    #[cfg(windows)]
    impl Drop for MfGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = windows::Win32::Media::MediaFoundation::MFShutdown();
                windows::Win32::System::Com::CoUninitialize();
            }
        }
    }
    #[cfg(windows)]
    let _mf_guard = MfGuard::init();

    let mut wav = match WavWriter::create(&wav_path) {
        Ok(w) => Some(w),
        Err(e) => {
            warn!("Failed to create WAV file {}: {e}", wav_path.display());
            None
        }
    };

    #[cfg(windows)]
    let mut mp4: Option<MfMp4Writer> = None;
    let mut mp4_error: Option<String> = None;
    let mut mp4_disabled = false;
    let mut pending_audio: Vec<RecordedAudioChunk> = Vec::new();
    let mut frames_written: u64 = 0;

    loop {
        let mut did_work = false;

        // Drain audio chunks (always write to WAV; buffer briefly until MP4 initializes)
        while let Ok(chunk) = aud_rx.try_recv() {
            did_work = true;
            if let Some(ref mut w) = wav {
                if let Err(e) = w.push_chunk(&chunk) {
                    warn!("WAV write error: {e}");
                }
            }
            #[cfg(windows)]
            {
                if let Some(ref mut m) = mp4 {
                    if let Err(e) = m.write_audio_chunk(&chunk) {
                        warn!("MP4 audio write error: {e:#}");
                        mp4_error = Some(format!("MP4 audio write failed: {e}"));
                        mp4 = None;
                        mp4_disabled = true;
                    }
                } else if !mp4_disabled && pending_audio.len() < 128 {
                    pending_audio.push(chunk);
                }
            }
            #[cfg(not(windows))]
            {
                let _ = &mut pending_audio;
                let _ = mp4_disabled;
            }
        }

        // Drain video frames
        while let Ok(frame) = vid_rx.try_recv() {
            did_work = true;
            #[cfg(windows)]
            {
                if !mp4_disabled {
                    let (w, h, nv12) = match frame.format {
                        PixelFormat::Nv12 => ensure_even_nv12(&frame.data, frame.width, frame.height),
                        PixelFormat::Rgba8 => rgba8_to_nv12(&frame.data, frame.width, frame.height),
                    };
                    if w >= 16 && h >= 16 && !nv12.is_empty() {
                        if mp4.is_none() {
                            match MfMp4Writer::create(&mp4_path, w, h) {
                                Ok(mut writer) => {
                                    for c in pending_audio.drain(..) {
                                        if let Err(e) = writer.write_audio_chunk(&c) {
                                            warn!("MP4 buffered audio write error: {e:#}");
                                        }
                                    }
                                    mp4 = Some(writer);
                                }
                                Err(e) => {
                                    let msg = format!("MP4 encoder unavailable (WAV only): {e}");
                                    warn!("{msg}");
                                    mp4_error = Some(msg);
                                    mp4_disabled = true;
                                    pending_audio.clear();
                                }
                            }
                        }
                        if let Some(ref mut writer) = mp4 {
                            let ts_100ns = (frame
                                .captured_at
                                .saturating_duration_since(started_at)
                                .as_nanos()
                                / 100) as i64;
                            if let Err(e) = writer.write_video_nv12(&nv12, ts_100ns) {
                                warn!("MP4 video write error: {e:#}");
                                mp4_error = Some(format!("MP4 video write failed: {e}"));
                                mp4 = None;
                                mp4_disabled = true;
                            } else {
                                frames_written += 1;
                            }
                        }
                    }
                }
            }
            #[cfg(not(windows))]
            {
                let _ = frame;
                frames_written += 1;
            }
        }

        if stop_flag.load(Ordering::Acquire) && !did_work {
            break;
        }
        if !did_work {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    let duration_secs = started_at.elapsed().as_secs_f32();
    if let Some(w) = wav {
        if let Err(e) = w.finalize() {
            warn!("WAV finalize error: {e}");
        }
    }

    #[cfg(windows)]
    let saved_mp4 = if let Some(writer) = mp4 {
        match writer.finalize() {
            Ok(()) if frames_written > 0 => Some(mp4_path),
            Ok(()) => {
                let _ = std::fs::remove_file(&mp4_path);
                mp4_error = Some("No video frames received during recording".into());
                None
            }
            Err(e) => {
                let msg = format!("MP4 finalize failed: {e}");
                warn!("{msg}");
                mp4_error = Some(msg);
                None
            }
        }
    } else {
        let _ = std::fs::remove_file(&mp4_path);
        if mp4_error.is_none() && frames_written == 0 {
            mp4_error = Some("No video frames received (WAV saved)".into());
        }
        None
    };

    #[cfg(not(windows))]
    let saved_mp4 = {
        let _ = mp4_path;
        let _ = frames_written;
        None
    };

    info!(
        "Hot recording finished ({duration_secs:.1}s): mp4={:?} wav={}",
        saved_mp4,
        wav_path.display()
    );

    CompletedRecording {
        mp4_path: saved_mp4,
        wav_path,
        duration_secs,
        mp4_error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba8_to_nv12_dimensions_and_bt709_sanity() {
        // 5x5 odd input should round down to 4x4 NV12 (size 4*4*3/2 = 24 bytes)
        let mut rgba = Vec::with_capacity(5 * 5 * 4);
        for _ in 0..25 {
            rgba.extend_from_slice(&[255, 255, 255, 255]); // white
        }
        let (w, h, nv12) = rgba8_to_nv12(&rgba, 5, 5);
        assert_eq!((w, h), (4, 4));
        assert_eq!(nv12.len(), 24);
        // White Y should be near 235 and chroma near neutral 128
        assert!(nv12[0] >= 233 && nv12[0] <= 235);
        assert!((nv12[16] as i32 - 128).abs() <= 2);
        assert!((nv12[17] as i32 - 128).abs() <= 2);

        // Black pixel check (Y == 16)
        let black = vec![0u8; 4 * 4 * 4];
        let (_, _, b_nv12) = rgba8_to_nv12(&black, 4, 4);
        assert_eq!(b_nv12[0], 16);
        assert_eq!(b_nv12[16], 128);
        assert_eq!(b_nv12[17], 128);
    }

    #[test]
    fn wav_writer_creates_valid_16k_mono_header() {
        let path = std::env::temp_dir().join(format!(
            "studio_rs_wav_test_{}.wav",
            std::process::id()
        ));
        let mut wav = WavWriter::create(&path).expect("create wav");
        // Push 4800 stereo frames at 48 kHz (= 0.1s -> ~1600 mono frames at 16 kHz)
        let stereo = vec![0.25f32; 4800 * 2];
        wav.push_chunk(&RecordedAudioChunk {
            sample_rate: 48_000,
            stereo_f32: stereo,
        })
        .expect("push chunk");
        let samples = wav.sample_count();
        wav.finalize().expect("finalize wav");

        let bytes = std::fs::read(&path).expect("read wav");
        let _ = std::fs::remove_file(&path);

        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(&bytes[12..16], b"fmt ");
        assert_eq!(u16::from_le_bytes([bytes[20], bytes[21]]), 1); // PCM
        assert_eq!(u16::from_le_bytes([bytes[22], bytes[23]]), 1); // mono
        assert_eq!(u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]), 16_000);
        assert_eq!(u16::from_le_bytes([bytes[34], bytes[35]]), 16); // 16-bit
        assert_eq!(&bytes[36..40], b"data");
        let data_bytes = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]);
        assert_eq!(data_bytes as u64, samples * 2);
        assert_eq!(bytes.len() as u64, 44 + samples * 2);
        assert!((samples as i64 - 1600).abs() <= 4, "got {samples} samples");
    }
}
