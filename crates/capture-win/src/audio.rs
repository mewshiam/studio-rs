use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Sample, SampleFormat, Stream, StreamConfig};
use protocol::AudioDeviceInfo;
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::HeapRb;
use tracing::{info, warn};

#[derive(Debug, Clone)]
pub struct RecordedAudioChunk {
    pub sample_rate: u32,
    pub stereo_f32: Vec<f32>,
}

type RecorderSink = (Arc<AtomicBool>, Arc<Mutex<Option<mpsc::SyncSender<RecordedAudioChunk>>>>);

pub fn enumerate_audio_inputs() -> Vec<AudioDeviceInfo> {
    let host = cpal::default_host();
    let default_name = host
        .default_input_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();
    host.input_devices()
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|d| {
            let name = d.name().ok()?;
            Some(AudioDeviceInfo {
                is_default: name == default_name,
                name,
            })
        })
        .collect()
}

pub fn enumerate_audio_outputs() -> Vec<AudioDeviceInfo> {
    let host = cpal::default_host();
    let default_name = host
        .default_output_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();
    host.output_devices()
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|d| {
            let name = d.name().ok()?;
            Some(AudioDeviceInfo {
                is_default: name == default_name,
                name,
            })
        })
        .collect()
}

pub fn find_preferred_input(inputs: &[AudioDeviceInfo]) -> Option<String> {
    if let Some(d) = inputs
        .iter()
        .find(|d| d.name.to_ascii_lowercase().contains("gamelink"))
    {
        return Some(d.name.clone());
    }
    inputs
        .iter()
        .find(|d| d.is_default)
        .or_else(|| inputs.first())
        .map(|d| d.name.clone())
}

#[derive(Debug, Clone)]
pub(crate) struct ResamplerState {
    ratio: f64,
    frac: f64,
    prev_l: f32,
    prev_r: f32,
    initialized: bool,
    passthrough: bool,
}

impl ResamplerState {
    pub(crate) fn new(in_rate: u32, out_rate: u32) -> Self {
        let in_r = in_rate.max(1);
        let out_r = out_rate.max(1);
        let passthrough = in_r == out_r;
        Self {
            ratio: in_r as f64 / out_r as f64,
            frac: 0.0,
            prev_l: 0.0,
            prev_r: 0.0,
            initialized: false,
            passthrough,
        }
    }

    pub(crate) fn push_frame(&mut self, l: f32, r: f32, mut emit: impl FnMut(f32, f32)) {
        if self.passthrough {
            emit(l, r);
            return;
        }
        if !self.initialized {
            self.prev_l = l;
            self.prev_r = r;
            self.frac = self.ratio;
            self.initialized = true;
            emit(l, r);
            return;
        }
        while self.frac < 1.0 {
            let t = self.frac as f32;
            let ol = self.prev_l + (l - self.prev_l) * t;
            let or = self.prev_r + (r - self.prev_r) * t;
            emit(ol, or);
            self.frac += self.ratio;
        }
        self.frac -= 1.0;
        self.prev_l = l;
        self.prev_r = r;
    }
}

#[inline]
pub(crate) fn soft_clip(x: f32) -> f32 {
    let ax = x.abs();
    if ax <= 0.9 {
        x
    } else {
        let sign = x.signum();
        let excess = (ax - 0.9) / 0.1;
        sign * (0.9 + 0.1 * excess.tanh())
    }
}

struct MixerState {
    out_rate: u32,
    main_gate_env: f32,
    tb_gate_env: f32,
    duck_env: f32,
}

impl MixerState {
    fn new(out_rate: u32) -> Self {
        Self {
            out_rate: out_rate.max(1),
            main_gate_env: 0.0,
            tb_gate_env: 0.0,
            duck_env: 1.0,
        }
    }
}

pub struct AudioEngine {
    main_stream: Option<Stream>,
    talkback_stream: Option<Stream>,
    output_stream: Option<Stream>,

    active_input: Option<String>,
    active_output: Option<String>,
    passthrough: bool,
    passthrough_atomic: Arc<AtomicBool>,
    gain_bits: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    peak_bits: Arc<AtomicU32>,

    talkback_input: Option<String>,
    talkback_has_input: Arc<AtomicBool>,
    talkback_enabled: Arc<AtomicBool>,
    talkback_push_to_talk: Arc<AtomicBool>,
    talkback_ptt_held: Arc<AtomicBool>,
    talkback_gain_bits: Arc<AtomicU32>,
    talkback_ducking_bits: Arc<AtomicU32>,
    talkback_peak_bits: Arc<AtomicU32>,

    recorder_active: Arc<AtomicBool>,
    recorder_tx: Arc<Mutex<Option<mpsc::SyncSender<RecordedAudioChunk>>>>,
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEngine {
    pub fn new() -> Self {
        Self {
            main_stream: None,
            talkback_stream: None,
            output_stream: None,
            active_input: None,
            active_output: None,
            passthrough: false,
            passthrough_atomic: Arc::new(AtomicBool::new(false)),
            gain_bits: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            muted: Arc::new(AtomicBool::new(false)),
            peak_bits: Arc::new(AtomicU32::new(0.0f32.to_bits())),
            talkback_input: None,
            talkback_has_input: Arc::new(AtomicBool::new(false)),
            talkback_enabled: Arc::new(AtomicBool::new(false)),
            talkback_push_to_talk: Arc::new(AtomicBool::new(false)),
            talkback_ptt_held: Arc::new(AtomicBool::new(false)),
            talkback_gain_bits: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            talkback_ducking_bits: Arc::new(AtomicU32::new(0.5f32.to_bits())),
            talkback_peak_bits: Arc::new(AtomicU32::new(0.0f32.to_bits())),
            recorder_active: Arc::new(AtomicBool::new(false)),
            recorder_tx: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_recorder_sink(&self, sink: Option<mpsc::SyncSender<RecordedAudioChunk>>) {
        let active = sink.is_some();
        *self.recorder_tx.lock().unwrap() = sink;
        self.recorder_active.store(active, Ordering::Release);
    }

    pub fn active_input(&self) -> Option<String> {
        self.active_input.clone()
    }

    pub fn active_output(&self) -> Option<String> {
        self.active_output.clone()
    }

    pub fn passthrough(&self) -> bool {
        self.passthrough
    }

    pub fn gain(&self) -> f32 {
        f32::from_bits(self.gain_bits.load(Ordering::Relaxed))
    }

    pub fn muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    pub fn peak_level(&self) -> f32 {
        f32::from_bits(self.peak_bits.load(Ordering::Relaxed))
    }

    pub fn talkback_input(&self) -> Option<String> {
        self.talkback_input.clone()
    }

    pub fn talkback_enabled(&self) -> bool {
        self.talkback_enabled.load(Ordering::Relaxed)
    }

    pub fn talkback_push_to_talk(&self) -> bool {
        self.talkback_push_to_talk.load(Ordering::Relaxed)
    }

    pub fn talkback_live(&self) -> bool {
        if !self.talkback_has_input.load(Ordering::Relaxed) {
            return false;
        }
        if self.talkback_push_to_talk.load(Ordering::Relaxed) {
            self.talkback_ptt_held.load(Ordering::Relaxed)
        } else {
            self.talkback_enabled.load(Ordering::Relaxed)
        }
    }

    pub fn talkback_gain(&self) -> f32 {
        f32::from_bits(self.talkback_gain_bits.load(Ordering::Relaxed))
    }

    pub fn talkback_ducking(&self) -> f32 {
        f32::from_bits(self.talkback_ducking_bits.load(Ordering::Relaxed))
    }

    pub fn talkback_peak_level(&self) -> f32 {
        f32::from_bits(self.talkback_peak_bits.load(Ordering::Relaxed))
    }

    pub fn configure(
        &mut self,
        input_name: Option<String>,
        output_name: Option<String>,
        passthrough: bool,
        gain: f32,
        muted: bool,
    ) {
        self.gain_bits
            .store(gain.clamp(0.0, 2.5).to_bits(), Ordering::Relaxed);
        self.muted.store(muted, Ordering::Relaxed);
        self.passthrough_atomic.store(passthrough, Ordering::Relaxed);

        let needs_rebuild = self.active_input != input_name
            || self.active_output != output_name
            || self.passthrough != passthrough;

        self.active_input = input_name;
        self.active_output = output_name;
        self.passthrough = passthrough;

        if needs_rebuild {
            self.rebuild_streams();
        }
    }

    pub fn configure_talkback(
        &mut self,
        input_name: Option<String>,
        enabled: bool,
        push_to_talk: bool,
        gain: f32,
        ducking: f32,
    ) {
        self.talkback_gain_bits
            .store(gain.clamp(0.0, 2.5).to_bits(), Ordering::Relaxed);
        self.talkback_ducking_bits
            .store(ducking.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        self.talkback_enabled.store(enabled, Ordering::Relaxed);

        let was_ptt = self.talkback_push_to_talk.swap(push_to_talk, Ordering::Relaxed);
        if (was_ptt && !push_to_talk) || input_name.is_none() {
            self.talkback_ptt_held.store(false, Ordering::Relaxed);
        }

        let needs_rebuild = self.talkback_input != input_name;
        self.talkback_input = input_name;

        if needs_rebuild {
            self.rebuild_streams();
        }
    }

    pub fn set_talkback_enabled(&self, enabled: bool) {
        self.talkback_enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn set_talkback_ptt(&self, held: bool) {
        self.talkback_ptt_held.store(held, Ordering::Relaxed);
    }

    fn rebuild_streams(&mut self) {
        self.main_stream = None;
        self.talkback_stream = None;
        self.output_stream = None;
        self.peak_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
        self.talkback_peak_bits
            .store(0.0f32.to_bits(), Ordering::Relaxed);
        self.talkback_has_input.store(false, Ordering::Relaxed);

        let host = cpal::default_host();
        let need_output =
            (self.passthrough && self.active_input.is_some()) || self.talkback_input.is_some();

        // Open output device metadata FIRST so both input streams resample cleanly to out_rate.
        let out_setup = if need_output {
            let out_device = if let Some(ref out_name) = self.active_output {
                host.output_devices().ok().and_then(|mut it| {
                    it.find(|d| d.name().ok().as_deref() == Some(out_name.as_str()))
                })
            } else {
                host.default_output_device()
            };
            match out_device {
                Some(dev) => match dev.default_output_config() {
                    Ok(cfg) => Some((dev, cfg)),
                    Err(e) => {
                        warn!("Audio output has no default config: {e}");
                        None
                    }
                },
                None => {
                    warn!("No audio output device available for mixer/talkback");
                    None
                }
            }
        } else {
            None
        };

        let out_rate = out_setup
            .as_ref()
            .map(|(_, cfg)| cfg.sample_rate().0)
            .unwrap_or(48_000);
        let output_active = out_setup.is_some();

        // Ring buffers hold ~60ms of interleaved stereo f32 at out_rate.
        let main_rb_cap = ((out_rate as usize) * 2 * 60 / 1000).max(2048);
        let tb_rb_cap = ((out_rate as usize) * 2 * 60 / 1000).max(2048);
        let (main_prod, main_cons) = HeapRb::<f32>::new(main_rb_cap).split();
        let (tb_prod, tb_cons) = HeapRb::<f32>::new(tb_rb_cap).split();
        let max_main_queued = ((out_rate as usize) * 2 * 35 / 1000).max(1024);
        let max_tb_queued = ((out_rate as usize) * 2 * 30 / 1000).max(1024);

        let err_fn = |err| warn!("audio stream error: {err}");

        // 1. Main capture card input stream (tapped raw for Hot Recording; never includes talkback)
        if let Some(ref in_name) = self.active_input {
            let target_rate = if output_active { out_rate } else { 0 };
            let enqueue = output_active && self.passthrough;
            let rec_sink = Some((
                Arc::clone(&self.recorder_active),
                Arc::clone(&self.recorder_tx),
            ));
            self.main_stream = open_input_stream(
                &host,
                in_name,
                target_rate,
                main_prod,
                Arc::clone(&self.gain_bits),
                Arc::clone(&self.peak_bits),
                enqueue,
                rec_sink,
                "main capture",
            );
        }

        // 2. Talkback mic input stream (always metered; always enqueues when output is active)
        if let Some(ref tb_name) = self.talkback_input {
            let target_rate = if output_active { out_rate } else { 0 };
            let stream = open_input_stream(
                &host,
                tb_name,
                target_rate,
                tb_prod,
                Arc::clone(&self.talkback_gain_bits),
                Arc::clone(&self.talkback_peak_bits),
                output_active,
                None,
                "talkback mic",
            );
            if stream.is_some() {
                self.talkback_has_input.store(true, Ordering::Relaxed);
                self.talkback_stream = stream;
            } else {
                self.talkback_ptt_held.store(false, Ordering::Relaxed);
            }
        }

        // 3. Single shared output stream mixing main capture + one-way operator talkback
        if let Some((out_device, out_supported)) = out_setup {
            let out_channels = out_supported.channels() as usize;
            let out_format = out_supported.sample_format();
            let out_cfg: StreamConfig = out_supported.into();

            let pass_flag = Arc::clone(&self.passthrough_atomic);
            let muted_flag = Arc::clone(&self.muted);
            let tb_has = Arc::clone(&self.talkback_has_input);
            let tb_en = Arc::clone(&self.talkback_enabled);
            let tb_ptt_mode = Arc::clone(&self.talkback_push_to_talk);
            let tb_ptt_held = Arc::clone(&self.talkback_ptt_held);
            let tb_duck = Arc::clone(&self.talkback_ducking_bits);

            let mut main_cons = main_cons;
            let mut tb_cons = tb_cons;
            let mut mixer = MixerState::new(out_rate);

            let out_stream = match out_format {
                SampleFormat::F32 => out_device.build_output_stream(
                    &out_cfg,
                    move |out: &mut [f32], _| {
                        let main_active = pass_flag.load(Ordering::Relaxed)
                            && !muted_flag.load(Ordering::Relaxed);
                        let tb_live = tb_has.load(Ordering::Relaxed)
                            && if tb_ptt_mode.load(Ordering::Relaxed) {
                                tb_ptt_held.load(Ordering::Relaxed)
                            } else {
                                tb_en.load(Ordering::Relaxed)
                            };
                        let ducking = f32::from_bits(tb_duck.load(Ordering::Relaxed));
                        pull_mixed(
                            out,
                            out_channels,
                            &mut main_cons,
                            &mut tb_cons,
                            max_main_queued,
                            max_tb_queued,
                            main_active,
                            tb_live,
                            ducking,
                            &mut mixer,
                            |v| v,
                        );
                    },
                    err_fn,
                    None,
                ),
                SampleFormat::I16 => out_device.build_output_stream(
                    &out_cfg,
                    move |out: &mut [i16], _| {
                        let main_active = pass_flag.load(Ordering::Relaxed)
                            && !muted_flag.load(Ordering::Relaxed);
                        let tb_live = tb_has.load(Ordering::Relaxed)
                            && if tb_ptt_mode.load(Ordering::Relaxed) {
                                tb_ptt_held.load(Ordering::Relaxed)
                            } else {
                                tb_en.load(Ordering::Relaxed)
                            };
                        let ducking = f32::from_bits(tb_duck.load(Ordering::Relaxed));
                        pull_mixed(
                            out,
                            out_channels,
                            &mut main_cons,
                            &mut tb_cons,
                            max_main_queued,
                            max_tb_queued,
                            main_active,
                            tb_live,
                            ducking,
                            &mut mixer,
                            |v| v.to_sample::<i16>(),
                        );
                    },
                    err_fn,
                    None,
                ),
                SampleFormat::U16 => out_device.build_output_stream(
                    &out_cfg,
                    move |out: &mut [u16], _| {
                        let main_active = pass_flag.load(Ordering::Relaxed)
                            && !muted_flag.load(Ordering::Relaxed);
                        let tb_live = tb_has.load(Ordering::Relaxed)
                            && if tb_ptt_mode.load(Ordering::Relaxed) {
                                tb_ptt_held.load(Ordering::Relaxed)
                            } else {
                                tb_en.load(Ordering::Relaxed)
                            };
                        let ducking = f32::from_bits(tb_duck.load(Ordering::Relaxed));
                        pull_mixed(
                            out,
                            out_channels,
                            &mut main_cons,
                            &mut tb_cons,
                            max_main_queued,
                            max_tb_queued,
                            main_active,
                            tb_live,
                            ducking,
                            &mut mixer,
                            |v| v.to_sample::<u16>(),
                        );
                    },
                    err_fn,
                    None,
                ),
                _ => {
                    warn!("Unsupported audio output format: {out_format:?}");
                    return;
                }
            };

            match out_stream {
                Ok(s) => {
                    if s.play().is_ok() {
                        info!(
                            "Audio mixer output active on '{}' ({}Hz, {}ch)",
                            out_device.name().unwrap_or_default(),
                            out_rate,
                            out_channels
                        );
                        self.output_stream = Some(s);
                    }
                }
                Err(e) => warn!("Failed to open audio output: {e}"),
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn open_input_stream<P>(
    host: &cpal::Host,
    in_name: &str,
    target_rate: u32,
    mut prod: P,
    gain_bits: Arc<AtomicU32>,
    peak_bits: Arc<AtomicU32>,
    enqueue: bool,
    recorder_sink: Option<RecorderSink>,
    role: &str,
) -> Option<Stream>
where
    P: Producer<Item = f32> + Send + 'static,
{
    let in_device = host
        .input_devices()
        .ok()
        .and_then(|mut it| it.find(|d| d.name().ok().as_deref() == Some(in_name)));
    let Some(in_device) = in_device else {
        warn!("Audio {role} device not found: {in_name}");
        return None;
    };

    let Ok(in_supported) = in_device.default_input_config() else {
        warn!("Audio {role} has no default config: {in_name}");
        return None;
    };
    let in_channels = in_supported.channels() as usize;
    let in_rate = in_supported.sample_rate().0;
    let in_format = in_supported.sample_format();
    let in_cfg: StreamConfig = in_supported.into();

    let out_rate = if target_rate > 0 { target_rate } else { in_rate };
    let mut resampler = ResamplerState::new(in_rate, out_rate);
    let err_fn = |err| warn!("audio stream error: {err}");

    let input_stream = match in_format {
        SampleFormat::F32 => in_device.build_input_stream(
            &in_cfg,
            move |data: &[f32], _| {
                push_interleaved(
                    data.iter().copied(),
                    in_channels,
                    in_rate,
                    &mut prod,
                    &mut resampler,
                    &gain_bits,
                    &peak_bits,
                    enqueue,
                    recorder_sink.as_ref(),
                );
            },
            err_fn,
            None,
        ),
        SampleFormat::I16 => in_device.build_input_stream(
            &in_cfg,
            move |data: &[i16], _| {
                push_interleaved(
                    data.iter().map(|s| s.to_sample::<f32>()),
                    in_channels,
                    in_rate,
                    &mut prod,
                    &mut resampler,
                    &gain_bits,
                    &peak_bits,
                    enqueue,
                    recorder_sink.as_ref(),
                );
            },
            err_fn,
            None,
        ),
        SampleFormat::U16 => in_device.build_input_stream(
            &in_cfg,
            move |data: &[u16], _| {
                push_interleaved(
                    data.iter().map(|s| s.to_sample::<f32>()),
                    in_channels,
                    in_rate,
                    &mut prod,
                    &mut resampler,
                    &gain_bits,
                    &peak_bits,
                    enqueue,
                    recorder_sink.as_ref(),
                );
            },
            err_fn,
            None,
        ),
        _ => {
            warn!("Unsupported audio {role} format: {in_format:?}");
            return None;
        }
    };

    match input_stream {
        Ok(s) => {
            if s.play().is_ok() {
                info!(
                    "Audio {role} started on '{in_name}' ({in_rate}Hz -> {out_rate}Hz, {in_channels}ch)"
                );
                Some(s)
            } else {
                warn!("Failed to start audio {role} stream '{in_name}'");
                None
            }
        }
        Err(e) => {
            warn!("Failed to open audio {role} '{in_name}': {e}");
            None
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn push_interleaved<I, P>(
    samples: I,
    in_channels: usize,
    in_rate: u32,
    prod: &mut P,
    resampler: &mut ResamplerState,
    gain_bits: &AtomicU32,
    peak_bits: &AtomicU32,
    enqueue: bool,
    recorder_sink: Option<&RecorderSink>,
) where
    I: Iterator<Item = f32>,
    P: Producer<Item = f32>,
{
    let gain = f32::from_bits(gain_bits.load(Ordering::Relaxed));
    let rec_gain = if gain > 0.01 { gain } else { 1.0 };
    let nch = in_channels.max(1);
    let record_now = recorder_sink.is_some_and(|(flag, _)| flag.load(Ordering::Relaxed));
    let mut rec_stereo = if record_now {
        Vec::with_capacity(512)
    } else {
        Vec::new()
    };

    let mut peak = 0.0f32;
    let mut ch = 0usize;
    let mut left = 0.0f32;
    let mut raw_left = 0.0f32;

    for raw in samples {
        let s = (raw * gain).clamp(-1.5, 1.5);
        let rs = (raw * rec_gain).clamp(-1.0, 1.0);
        let a = s.abs().min(1.0);
        if a > peak {
            peak = a;
        }
        if nch == 1 {
            if record_now {
                rec_stereo.push(rs);
                rec_stereo.push(rs);
            }
            if enqueue {
                resampler.push_frame(s, s, |ol, or| {
                    let _ = prod.try_push(ol);
                    let _ = prod.try_push(or);
                });
            }
        } else if ch == 0 {
            left = s;
            raw_left = rs;
        } else if ch == 1 {
            if record_now {
                rec_stereo.push(raw_left);
                rec_stereo.push(rs);
            }
            if enqueue {
                resampler.push_frame(left, s, |ol, or| {
                    let _ = prod.try_push(ol);
                    let _ = prod.try_push(or);
                });
            }
        }
        ch += 1;
        if ch >= nch {
            ch = 0;
        }
    }

    if record_now && !rec_stereo.is_empty() {
        if let Some((_, tx_mutex)) = recorder_sink {
            if let Ok(guard) = tx_mutex.try_lock() {
                if let Some(ref tx) = *guard {
                    let _ = tx.try_send(RecordedAudioChunk {
                        sample_rate: in_rate,
                        stereo_f32: rec_stereo,
                    });
                }
            }
        }
    }

    // Smooth decay peak meter
    let prev = f32::from_bits(peak_bits.load(Ordering::Relaxed));
    let smoothed = if peak > prev { peak } else { prev * 0.85 };
    peak_bits.store(smoothed.to_bits(), Ordering::Relaxed);
}

#[allow(clippy::too_many_arguments)]
fn pull_mixed<T, C1, C2, F>(
    out: &mut [T],
    out_channels: usize,
    main_cons: &mut C1,
    tb_cons: &mut C2,
    max_main_queued: usize,
    max_tb_queued: usize,
    main_active: bool,
    tb_live: bool,
    ducking: f32,
    mixer: &mut MixerState,
    convert: F,
) where
    C1: Consumer<Item = f32> + Observer,
    C2: Consumer<Item = f32> + Observer,
    F: Fn(f32) -> T,
{
    // Drop excess backlog to keep latency tightly bounded
    let main_queued = main_cons.occupied_len();
    if main_queued > max_main_queued {
        let drop_pairs = ((main_queued - max_main_queued) / 2) * 2;
        main_cons.skip(drop_pairs);
    }
    let tb_queued = tb_cons.occupied_len();
    if tb_queued > max_tb_queued {
        let drop_pairs = ((tb_queued - max_tb_queued) / 2) * 2;
        tb_cons.skip(drop_pairs);
    }

    let rate = mixer.out_rate as f32;
    let gate_step = 1.0 / (rate * 0.005).max(1.0); // ~5ms click-free ramp
    let duck_attack_step = 1.0 / (rate * 0.015).max(1.0); // ~15ms attack
    let duck_release_step = 1.0 / (rate * 0.150).max(1.0); // ~150ms release

    let main_target = if main_active { 1.0 } else { 0.0 };
    let tb_target = if tb_live { 1.0 } else { 0.0 };
    let duck_target = if tb_live {
        1.0 - ducking.clamp(0.0, 1.0)
    } else {
        1.0
    };

    let ch = out_channels.max(1);
    for frame in out.chunks_mut(ch) {
        // Always drain both ring buffers so stale audio never accumulates
        let ml = main_cons.try_pop().unwrap_or(0.0);
        let mr = main_cons.try_pop().unwrap_or(ml);
        let tl = tb_cons.try_pop().unwrap_or(0.0);
        let tr = tb_cons.try_pop().unwrap_or(tl);

        mixer.main_gate_env = ramp_toward(mixer.main_gate_env, main_target, gate_step, gate_step);
        mixer.tb_gate_env = ramp_toward(mixer.tb_gate_env, tb_target, gate_step, gate_step);
        mixer.duck_env = ramp_toward(
            mixer.duck_env,
            duck_target,
            duck_attack_step,
            duck_release_step,
        );

        let l = soft_clip(ml * mixer.main_gate_env * mixer.duck_env + tl * mixer.tb_gate_env);
        let r = soft_clip(mr * mixer.main_gate_env * mixer.duck_env + tr * mixer.tb_gate_env);

        if ch == 1 {
            frame[0] = convert((l + r) * 0.5);
        } else {
            frame[0] = convert(l);
            frame[1] = convert(r);
            for slot in frame.iter_mut().skip(2) {
                *slot = convert(0.0);
            }
        }
    }
}

#[inline]
fn ramp_toward(cur: f32, target: f32, down_step: f32, up_step: f32) -> f32 {
    if cur < target {
        (cur + up_step).min(target)
    } else if cur > target {
        (cur - down_step).max(target)
    } else {
        cur
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampler_same_rate_passthrough() {
        let mut r = ResamplerState::new(48_000, 48_000);
        let mut out = Vec::new();
        for i in 0..10 {
            let v = i as f32 * 0.1;
            r.push_frame(v, -v, |l, rr| out.push((l, rr)));
        }
        assert_eq!(out.len(), 10);
        assert!((out[5].0 - 0.5).abs() < 1e-6);
        assert!((out[5].1 + 0.5).abs() < 1e-6);
    }

    #[test]
    fn resampler_44100_to_48000_length_and_continuity() {
        let mut r = ResamplerState::new(44_100, 48_000);
        let mut out = Vec::new();
        for i in 0..4410 {
            let v = i as f32 / 4410.0;
            r.push_frame(v, v, |l, rr| out.push((l, rr)));
        }
        // Expect ~4800 output frames (+/- 2)
        assert!(
            (out.len() as i32 - 4800).abs() <= 2,
            "got {} frames",
            out.len()
        );
        // Monotonic linear ramp should stay monotonic
        for w in out.windows(2) {
            assert!(w[1].0 + 1e-6 >= w[0].0);
        }
    }

    #[test]
    fn resampler_48000_to_44100_length() {
        let mut r = ResamplerState::new(48_000, 44_100);
        let mut out = Vec::new();
        for i in 0..4800 {
            let v = (i as f32 * 0.01).sin();
            r.push_frame(v, v, |l, rr| out.push((l, rr)));
        }
        assert!(
            (out.len() as i32 - 4410).abs() <= 2,
            "got {} frames",
            out.len()
        );
    }

    #[test]
    fn soft_clip_linear_below_knee_and_bounded_above() {
        assert!((soft_clip(0.0) - 0.0).abs() < 1e-6);
        assert!((soft_clip(0.5) - 0.5).abs() < 1e-6);
        assert!((soft_clip(-0.9) + 0.9).abs() < 1e-6);
        let mid = soft_clip(0.95);
        assert!(mid > 0.9 && mid < 0.95, "expected smooth compression at 0.95, got {mid}");
        let pos = soft_clip(2.0);
        let neg = soft_clip(-2.0);
        assert!(pos > 0.9 && pos <= 1.0, "expected saturated pos in (0.9, 1.0], got {pos}");
        assert!(neg < -0.9 && neg >= -1.0, "expected saturated neg in [-1.0, -0.9), got {neg}");
    }

    #[test]
    fn pull_mixed_ducking_and_click_free_gate() {
        let out_rate = 1000u32; // small synthetic rate so 5ms = 5 samples, 15ms = 15 samples
        let (mut m_prod, mut m_cons) = HeapRb::<f32>::new(2048).split();
        let (mut t_prod, mut t_cons) = HeapRb::<f32>::new(2048).split();
        for _ in 0..200 {
            let _ = m_prod.try_push(0.6);
            let _ = m_prod.try_push(0.6);
            let _ = t_prod.try_push(0.4);
            let _ = t_prod.try_push(0.4);
        }

        let mut mixer = MixerState::new(out_rate);
        // 1. Main-only warms up gate
        let mut buf = vec![0.0f32; 40]; // 20 stereo frames
        pull_mixed(
            &mut buf,
            2,
            &mut m_cons,
            &mut t_cons,
            1000,
            1000,
            true,
            false,
            0.5,
            &mut mixer,
            |v| v,
        );
        // First frame ramps smoothly up from 0 (not full 0.6 jump!)
        assert!(buf[0] > 0.0 && buf[0] < 0.3);
        // By frame 19, main gate is fully 1.0, talkback is 0.0
        assert!((buf[38] - 0.6).abs() < 1e-4);

        // 2. Engage talkback with 50% ducking
        let mut buf2 = vec![0.0f32; 80]; // 40 stereo frames
        pull_mixed(
            &mut buf2,
            2,
            &mut m_cons,
            &mut t_cons,
            1000,
            1000,
            true,
            true,
            0.5,
            &mut mixer,
            |v| v,
        );
        // After attack completes (>15 frames), output = 0.6 * 0.5 + 0.4 * 1.0 = 0.7
        assert!(
            (buf2[78] - 0.7).abs() < 1e-3,
            "expected ~0.7 mixed+ducked, got {}",
            buf2[78]
        );
        // First frame should not jump straight to 0.7
        assert!(buf2[0] > 0.6 && buf2[0] < 0.7);
    }

    #[test]
    fn pull_mixed_talkback_only_when_main_off() {
        let out_rate = 1000u32;
        let (mut m_prod, mut m_cons) = HeapRb::<f32>::new(512).split();
        let (mut t_prod, mut t_cons) = HeapRb::<f32>::new(512).split();
        for _ in 0..40 {
            let _ = m_prod.try_push(0.8);
            let _ = m_prod.try_push(0.8);
            let _ = t_prod.try_push(0.5);
            let _ = t_prod.try_push(0.5);
        }
        let mut mixer = MixerState::new(out_rate);
        let mut buf = vec![0.0f32; 40];
        pull_mixed(
            &mut buf,
            2,
            &mut m_cons,
            &mut t_cons,
            500,
            500,
            false,
            true,
            0.5,
            &mut mixer,
            |v| v,
        );
        assert!((buf[38] - 0.5).abs() < 1e-4);
    }
}
