use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Sample, SampleFormat, Stream, StreamConfig};
use protocol::AudioDeviceInfo;
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::HeapRb;
use tracing::{info, warn};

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

pub struct AudioEngine {
    input_stream: Option<Stream>,
    output_stream: Option<Stream>,
    active_input: Option<String>,
    active_output: Option<String>,
    passthrough: bool,
    gain_bits: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    peak_bits: Arc<AtomicU32>,
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEngine {
    pub fn new() -> Self {
        Self {
            input_stream: None,
            output_stream: None,
            active_input: None,
            active_output: None,
            passthrough: false,
            gain_bits: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            muted: Arc::new(AtomicBool::new(false)),
            peak_bits: Arc::new(AtomicU32::new(0.0f32.to_bits())),
        }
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

        let needs_rebuild = self.active_input != input_name
            || self.active_output != output_name
            || self.passthrough != passthrough;

        if !needs_rebuild {
            return;
        }

        self.input_stream = None;
        self.output_stream = None;
        self.active_input = input_name.clone();
        self.active_output = output_name.clone();
        self.passthrough = passthrough;
        self.peak_bits.store(0.0f32.to_bits(), Ordering::Relaxed);

        let host = cpal::default_host();
        let Some(in_name) = input_name else {
            return;
        };

        let in_device = host
            .input_devices()
            .ok()
            .and_then(|mut it| it.find(|d| d.name().ok().as_deref() == Some(in_name.as_str())));
        let Some(in_device) = in_device else {
            warn!("Audio input device not found: {in_name}");
            return;
        };

        let Ok(in_supported) = in_device.default_input_config() else {
            warn!("Audio input has no default config: {in_name}");
            return;
        };
        let in_channels = in_supported.channels() as usize;
        let in_rate = in_supported.sample_rate().0;
        let in_format = in_supported.sample_format();
        let in_cfg: StreamConfig = in_supported.into();

        // Ring buffer holds ~60ms of interleaved f32 stereo samples; consumer trims drift > 35ms.
        let rb_capacity = ((in_rate as usize) * 2 * 60 / 1000).max(2048);
        let rb = HeapRb::<f32>::new(rb_capacity);
        let (mut prod, mut cons) = rb.split();
        let max_queued = ((in_rate as usize) * 2 * 35 / 1000).max(1024);

        let gain_in = Arc::clone(&self.gain_bits);
        let muted_in = Arc::clone(&self.muted);
        let peak_in = Arc::clone(&self.peak_bits);

        let err_fn = |err| warn!("audio stream error: {err}");

        let input_stream = match in_format {
            SampleFormat::F32 => in_device.build_input_stream(
                &in_cfg,
                move |data: &[f32], _| {
                    push_interleaved(
                        data.iter().copied(),
                        in_channels,
                        &mut prod,
                        &gain_in,
                        &muted_in,
                        &peak_in,
                        passthrough,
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
                        &mut prod,
                        &gain_in,
                        &muted_in,
                        &peak_in,
                        passthrough,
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
                        &mut prod,
                        &gain_in,
                        &muted_in,
                        &peak_in,
                        passthrough,
                    );
                },
                err_fn,
                None,
            ),
            _ => {
                warn!("Unsupported audio input format: {in_format:?}");
                return;
            }
        };

        match input_stream {
            Ok(s) => {
                if s.play().is_ok() {
                    info!("Audio capture started on '{in_name}' ({in_rate}Hz, {in_channels}ch)");
                    self.input_stream = Some(s);
                }
            }
            Err(e) => {
                warn!("Failed to open audio input '{in_name}': {e}");
                return;
            }
        }

        if !passthrough {
            return;
        }

        let out_device = if let Some(ref out_name) = output_name {
            host.output_devices().ok().and_then(|mut it| {
                it.find(|d| d.name().ok().as_deref() == Some(out_name.as_str()))
            })
        } else {
            host.default_output_device()
        };
        let Some(out_device) = out_device else {
            warn!("No audio output device available for passthrough");
            return;
        };

        let Ok(out_supported) = out_device.default_output_config() else {
            warn!("Audio output has no default config");
            return;
        };
        let out_channels = out_supported.channels() as usize;
        let out_format = out_supported.sample_format();
        let out_cfg: StreamConfig = out_supported.into();

        let out_stream = match out_format {
            SampleFormat::F32 => out_device.build_output_stream(
                &out_cfg,
                move |out: &mut [f32], _| {
                    pull_interleaved(out, out_channels, &mut cons, max_queued, |v| v);
                },
                err_fn,
                None,
            ),
            SampleFormat::I16 => out_device.build_output_stream(
                &out_cfg,
                move |out: &mut [i16], _| {
                    pull_interleaved(out, out_channels, &mut cons, max_queued, |v| {
                        v.to_sample::<i16>()
                    });
                },
                err_fn,
                None,
            ),
            SampleFormat::U16 => out_device.build_output_stream(
                &out_cfg,
                move |out: &mut [u16], _| {
                    pull_interleaved(out, out_channels, &mut cons, max_queued, |v| {
                        v.to_sample::<u16>()
                    });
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
                        "Audio passthrough active to '{}'",
                        out_device.name().unwrap_or_default()
                    );
                    self.output_stream = Some(s);
                }
            }
            Err(e) => warn!("Failed to open audio output: {e}"),
        }
    }
}

fn push_interleaved<I, P>(
    samples: I,
    in_channels: usize,
    prod: &mut P,
    gain_bits: &AtomicU32,
    muted: &AtomicBool,
    peak_bits: &AtomicU32,
    enqueue: bool,
) where
    I: Iterator<Item = f32>,
    P: Producer<Item = f32>,
{
    let gain = if muted.load(Ordering::Relaxed) {
        0.0
    } else {
        f32::from_bits(gain_bits.load(Ordering::Relaxed))
    };

    let mut peak = 0.0f32;
    let mut ch = 0usize;
    let mut left = 0.0f32;

    for raw in samples {
        let s = (raw * gain).clamp(-1.0, 1.0);
        let a = s.abs();
        if a > peak {
            peak = a;
        }
        if enqueue {
            if in_channels == 1 {
                let _ = prod.try_push(s);
                let _ = prod.try_push(s);
            } else if ch == 0 {
                left = s;
            } else if ch == 1 {
                let _ = prod.try_push(left);
                let _ = prod.try_push(s);
            }
        }
        ch += 1;
        if ch >= in_channels.max(1) {
            ch = 0;
        }
    }

    // Smooth decay peak meter
    let prev = f32::from_bits(peak_bits.load(Ordering::Relaxed));
    let smoothed = if peak > prev { peak } else { prev * 0.85 };
    peak_bits.store(smoothed.to_bits(), Ordering::Relaxed);
}

fn pull_interleaved<T, C, F>(
    out: &mut [T],
    out_channels: usize,
    cons: &mut C,
    max_queued: usize,
    convert: F,
) where
    C: Consumer<Item = f32> + Observer,
    F: Fn(f32) -> T,
{
    // Drop excess backlog to keep latency tightly bounded
    let queued = cons.occupied_len();
    if queued > max_queued {
        let drop_pairs = ((queued - max_queued) / 2) * 2;
        cons.skip(drop_pairs);
    }

    let ch = out_channels.max(1);
    for frame in out.chunks_mut(ch) {
        let l = cons.try_pop().unwrap_or(0.0);
        let r = cons.try_pop().unwrap_or(l);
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
