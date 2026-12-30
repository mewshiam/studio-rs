use std::fs::File;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use protocol::{HotRecordState, TranscriptEntry, WhisperModelInfo};
use serde::Deserialize;
use tracing::{info, warn};
use uuid::Uuid;

use crate::recorder::CompletedRecording;

pub const DEFAULT_WHISPER_MODEL_ID: &str = "large-v3-turbo-q5_0";
const WHISPER_DIR: &str = "whisper";
const MAX_RECENT_TRANSCRIPTS: usize = 10;

const MIRROR_BASE: &str = "https://github.com/mewshiam/studio-rs/releases/download/whisper-models";
const HF_BASE: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";
const CUDA_MIRROR_URL: &str =
    "https://github.com/mewshiam/studio-rs/releases/download/whisper-models/whisper-runtime-cuda12-x64.zip";
const CUDA_FALLBACK_URL: &str =
    "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-win-cuda-12.4.0-x64.zip";
const CPU_MIRROR_URL: &str =
    "https://github.com/mewshiam/studio-rs/releases/download/whisper-models/whisper-runtime-cpu-x64.zip";
const CPU_FALLBACK_URL: &str =
    "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip";

#[derive(Debug, Clone, Copy)]
pub struct ModelSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub filename: &'static str,
    pub size_mb: u32,
}

pub const MODEL_CATALOG: &[ModelSpec] = &[
    ModelSpec {
        id: "large-v3-turbo-q5_0",
        label: "Large v3 Turbo Q5_0 (Fast)",
        filename: "ggml-large-v3-turbo-q5_0.bin",
        size_mb: 547,
    },
    ModelSpec {
        id: "large-v3-q5_0",
        label: "Large v3 Q5_0 (Best Persian)",
        filename: "ggml-large-v3-q5_0.bin",
        size_mb: 1031,
    },
    ModelSpec {
        id: "large-v3-turbo",
        label: "Large v3 Turbo F16",
        filename: "ggml-large-v3-turbo.bin",
        size_mb: 1549,
    },
    ModelSpec {
        id: "medium-q5_0",
        label: "Medium Q5_0 (Balanced)",
        filename: "ggml-medium-q5_0.bin",
        size_mb: 514,
    },
    ModelSpec {
        id: "small-q5_1",
        label: "Small Q5_1 (Fast CPU)",
        filename: "ggml-small-q5_1.bin",
        size_mb: 181,
    },
];

pub fn find_model_spec(id: &str) -> Option<&'static ModelSpec> {
    MODEL_CATALOG.iter().find(|m| m.id == id)
}

#[derive(Debug, Deserialize)]
struct InferenceResp {
    #[serde(default)]
    text: String,
}

pub fn parse_whisper_json_text(body: &str) -> anyhow::Result<String> {
    let parsed: InferenceResp = serde_json::from_str(body)
        .map_err(|e| anyhow::anyhow!("Invalid whisper JSON response: {e}"))?;
    Ok(parsed.text.trim().to_string())
}

pub fn build_multipart_wav_request(
    wav_bytes: &[u8],
    filename: &str,
    language: &str,
    boundary: &str,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(wav_bytes.len() + 512);
    let push_field = |buf: &mut Vec<u8>, name: &str, value: &str| {
        buf.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        buf.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
        );
        buf.extend_from_slice(value.as_bytes());
        buf.extend_from_slice(b"\r\n");
    };

    push_field(&mut body, "language", language);
    push_field(&mut body, "response_format", "json");
    push_field(&mut body, "temperature", "0.0");

    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(wav_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

#[derive(Debug, Clone)]
pub struct WhisperConfig {
    pub model_id: String,
    pub custom_model_path: Option<String>,
    pub language: String,
    pub use_cuda: bool,
    pub auto_transcribe: bool,
    pub whisper_dir: String,
}

impl Default for WhisperConfig {
    fn default() -> Self {
        Self {
            model_id: DEFAULT_WHISPER_MODEL_ID.to_string(),
            custom_model_path: None,
            language: "fa".to_string(),
            use_cuda: true,
            auto_transcribe: true,
            whisper_dir: WHISPER_DIR.to_string(),
        }
    }
}

struct SharedWhisperState {
    config: WhisperConfig,
    transcribing: bool,
    whisper_status: String,
    active_backend: String,
    downloading: bool,
    download_label: String,
    download_progress: f32,
    latest_transcript: Option<TranscriptEntry>,
    recent_transcripts: Vec<TranscriptEntry>,
}

enum WorkerCmd {
    Transcribe(CompletedRecording),
    Shutdown,
}

enum DownloadCmd {
    Model(String),
    Runtime { cuda: bool },
    Shutdown,
}

struct ServerProcess {
    child: Child,
    port: u16,
    model_path: PathBuf,
    language: String,
    cuda_mode: bool,
    backend_label: String,
}

impl ServerProcess {
    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        self.kill();
    }
}

pub struct WhisperManager {
    state: Arc<Mutex<SharedWhisperState>>,
    worker_tx: mpsc::Sender<WorkerCmd>,
    worker_thread: Option<JoinHandle<()>>,
    dl_tx: mpsc::Sender<DownloadCmd>,
    dl_thread: Option<JoinHandle<()>>,
}

impl WhisperManager {
    pub fn new(initial: WhisperConfig) -> Self {
        let mut cfg = initial;
        if cfg.model_id.is_empty() {
            cfg.model_id = DEFAULT_WHISPER_MODEL_ID.to_string();
        }
        if cfg.language.is_empty() {
            cfg.language = "fa".to_string();
        }
        if cfg.whisper_dir.trim().is_empty() {
            cfg.whisper_dir = WHISPER_DIR.to_string();
        }
        let status = compute_idle_status(&cfg);
        let state = Arc::new(Mutex::new(SharedWhisperState {
            config: cfg,
            transcribing: false,
            whisper_status: status,
            active_backend: "Idle".to_string(),
            downloading: false,
            download_label: String::new(),
            download_progress: 0.0,
            latest_transcript: None,
            recent_transcripts: Vec::new(),
        }));

        let (worker_tx, worker_rx) = mpsc::channel();
        let state_w = Arc::clone(&state);
        let worker_thread = std::thread::Builder::new()
            .name("whisper-worker".into())
            .spawn(move || run_whisper_worker(state_w, worker_rx))
            .expect("spawn whisper-worker");

        let (dl_tx, dl_rx) = mpsc::channel();
        let state_d = Arc::clone(&state);
        let dl_thread = std::thread::Builder::new()
            .name("whisper-download".into())
            .spawn(move || run_download_worker(state_d, dl_rx))
            .expect("spawn whisper-download");

        Self {
            state,
            worker_tx,
            worker_thread: Some(worker_thread),
            dl_tx,
            dl_thread: Some(dl_thread),
        }
    }

    pub fn configure(&self, cfg: WhisperConfig) {
        let mut g = self.state.lock().unwrap();
        g.config = cfg;
        if g.config.model_id.is_empty() {
            g.config.model_id = DEFAULT_WHISPER_MODEL_ID.to_string();
        }
        if g.config.language.is_empty() {
            g.config.language = "fa".to_string();
        }
        if g.config.whisper_dir.trim().is_empty() {
            g.config.whisper_dir = WHISPER_DIR.to_string();
        }
        if !g.transcribing && !g.downloading {
            g.whisper_status = compute_idle_status(&g.config);
        }
    }

    pub fn config(&self) -> WhisperConfig {
        self.state.lock().unwrap().config.clone()
    }

    pub fn download_model(&self, model_id: String) {
        let _ = self.dl_tx.send(DownloadCmd::Model(model_id));
    }

    pub fn download_runtime(&self, cuda: bool) {
        let _ = self.dl_tx.send(DownloadCmd::Runtime { cuda });
    }

    pub fn enqueue_transcription(&self, rec: CompletedRecording) {
        let _ = self.worker_tx.send(WorkerCmd::Transcribe(rec));
    }

    pub fn clear_history(&self) {
        let mut g = self.state.lock().unwrap();
        g.latest_transcript = None;
        g.recent_transcripts.clear();
    }

    pub fn snapshot(&self, recording: bool, recording_elapsed_secs: f32) -> HotRecordState {
        let g = self.state.lock().unwrap();
        let base = g.config.whisper_dir.as_str();
        let models = MODEL_CATALOG
            .iter()
            .map(|m| WhisperModelInfo {
                id: m.id.to_string(),
                label: m.label.to_string(),
                filename: m.filename.to_string(),
                size_mb: m.size_mb,
                installed: model_file_path(base, m.filename).is_file(),
            })
            .collect();

        HotRecordState {
            recording,
            recording_elapsed_secs,
            transcribing: g.transcribing,
            whisper_status: g.whisper_status.clone(),
            active_backend: g.active_backend.clone(),
            cuda_runtime_installed: cuda_server_exe(base).is_file(),
            cpu_runtime_installed: cpu_server_exe(base).is_file(),
            downloading: g.downloading,
            download_label: g.download_label.clone(),
            download_progress: g.download_progress,
            selected_model_id: g.config.model_id.clone(),
            custom_model_path: g.config.custom_model_path.clone(),
            whisper_language: g.config.language.clone(),
            whisper_use_cuda: g.config.use_cuda,
            auto_transcribe: g.config.auto_transcribe,
            models,
            latest_transcript: g.latest_transcript.clone(),
            recent_transcripts: g.recent_transcripts.clone(),
            full_recording: false,
            full_recording_elapsed_secs: 0.0,
            auto_full_record: false,
            full_recording_status: String::new(),
            full_recording_last_path: None,
        }
    }
}

impl Drop for WhisperManager {
    fn drop(&mut self) {
        let _ = self.dl_tx.send(DownloadCmd::Shutdown);
        let _ = self.worker_tx.send(WorkerCmd::Shutdown);
        if let Some(h) = self.worker_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.dl_thread.take() {
            let _ = h.join();
        }
    }
}

fn whisper_base_dir(base: &str) -> PathBuf {
    let trimmed = base.trim();
    if trimmed.is_empty() {
        PathBuf::from(WHISPER_DIR)
    } else {
        PathBuf::from(trimmed)
    }
}

fn models_dir(base: &str) -> PathBuf {
    whisper_base_dir(base).join("models")
}

fn cuda_dir(base: &str) -> PathBuf {
    whisper_base_dir(base).join("cuda")
}

fn cpu_dir(base: &str) -> PathBuf {
    whisper_base_dir(base).join("cpu")
}

fn model_file_path(base: &str, filename: &str) -> PathBuf {
    models_dir(base).join(filename)
}

fn cuda_server_exe(base: &str) -> PathBuf {
    cuda_dir(base).join("whisper-server.exe")
}

fn cpu_server_exe(base: &str) -> PathBuf {
    cpu_dir(base).join("whisper-server.exe")
}

fn resolve_model_path(cfg: &WhisperConfig) -> Option<PathBuf> {
    if let Some(ref custom) = cfg.custom_model_path {
        let p = PathBuf::from(custom);
        if p.is_file() {
            return Some(p);
        }
    }
    let spec = find_model_spec(&cfg.model_id).or_else(|| find_model_spec(DEFAULT_WHISPER_MODEL_ID))?;
    let p = model_file_path(&cfg.whisper_dir, spec.filename);
    if p.is_file() {
        Some(p)
    } else {
        None
    }
}

fn compute_idle_status(cfg: &WhisperConfig) -> String {
    let has_rt = cuda_server_exe(&cfg.whisper_dir).is_file()
        || cpu_server_exe(&cfg.whisper_dir).is_file();
    let has_model = resolve_model_path(cfg).is_some();
    match (has_rt, has_model) {
        (false, false) => "Download runtime & model".to_string(),
        (false, true) => "Download CUDA or CPU runtime".to_string(),
        (true, false) => "Download selected model".to_string(),
        (true, true) => "Ready".to_string(),
    }
}

fn build_external_agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let cfg = ureq::config::Config::builder()
        .tls_config(tls)
        .max_redirects(10)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .build();
    ureq::Agent::new_with_config(cfg)
}

fn build_local_agent() -> ureq::Agent {
    let cfg = ureq::config::Config::builder()
        .proxy(None)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_recv_response(Some(Duration::from_secs(300)))
        .timeout_per_read(Some(Duration::from_secs(300)))
        .build();
    ureq::Agent::new_with_config(cfg)
}

fn run_download_worker(state: Arc<Mutex<SharedWhisperState>>, rx: mpsc::Receiver<DownloadCmd>) {
    let agent = build_external_agent();
    while let Ok(cmd) = rx.recv() {
        match cmd {
            DownloadCmd::Shutdown => break,
            DownloadCmd::Model(model_id) => {
                let Some(spec) = find_model_spec(&model_id) else {
                    continue;
                };
                let base = state.lock().unwrap().config.whisper_dir.clone();
                if let Err(e) = std::fs::create_dir_all(models_dir(&base)) {
                    set_download_error(&state, format!("Create dir failed: {e}"));
                    continue;
                }
                let dest = model_file_path(&base, spec.filename);
                let mirror = format!("{MIRROR_BASE}/{}", spec.filename);
                let fallback = format!("{HF_BASE}/{}", spec.filename);
                let label = format!("Downloading {}", spec.label);
                set_download_started(&state, &label);
                let est_bytes = (spec.size_mb as u64) * 1024 * 1024;
                match download_with_fallback(&agent, &[&mirror, &fallback], &dest, est_bytes, &state) {
                    Ok(()) => {
                        info!("Whisper model downloaded: {}", dest.display());
                        let mut g = state.lock().unwrap();
                        g.downloading = false;
                        g.download_progress = 1.0;
                        g.download_label.clear();
                        g.whisper_status = format!("Installed {}", spec.label);
                    }
                    Err(e) => {
                        warn!("Whisper model download failed: {e:#}");
                        set_download_error(&state, format!("Model download failed: {e}"));
                    }
                }
            }
            DownloadCmd::Runtime { cuda } => {
                let base = state.lock().unwrap().config.whisper_dir.clone();
                let target_dir = if cuda { cuda_dir(&base) } else { cpu_dir(&base) };
                let zip_path = whisper_base_dir(&base).join(if cuda {
                    "runtime-cuda.zip"
                } else {
                    "runtime-cpu.zip"
                });
                let urls: [&str; 2] = if cuda {
                    [CUDA_MIRROR_URL, CUDA_FALLBACK_URL]
                } else {
                    [CPU_MIRROR_URL, CPU_FALLBACK_URL]
                };
                let est_bytes: u64 = if cuda { 700 * 1024 * 1024 } else { 6 * 1024 * 1024 };
                let label = if cuda {
                    "Downloading CUDA runtime"
                } else {
                    "Downloading CPU runtime"
                };
                if let Err(e) = std::fs::create_dir_all(&target_dir) {
                    set_download_error(&state, format!("Create dir failed: {e}"));
                    continue;
                }
                set_download_started(&state, label);
                match download_with_fallback(&agent, &urls, &zip_path, est_bytes, &state) {
                    Ok(()) => {
                        {
                            let mut g = state.lock().unwrap();
                            g.download_label = format!("Extracting {}...", if cuda { "CUDA" } else { "CPU" });
                            g.download_progress = 0.98;
                        }
                        match extract_runtime_zip(&zip_path, &target_dir) {
                            Ok(count) => {
                                let _ = std::fs::remove_file(&zip_path);
                                info!("Extracted {count} runtime files into {}", target_dir.display());
                                let mut g = state.lock().unwrap();
                                g.downloading = false;
                                g.download_progress = 1.0;
                                g.download_label.clear();
                                g.whisper_status = compute_idle_status(&g.config);
                            }
                            Err(e) => {
                                let _ = std::fs::remove_file(&zip_path);
                                warn!("Runtime extract failed: {e:#}");
                                set_download_error(&state, format!("Extract failed: {e}"));
                            }
                        }
                    }
                    Err(e) => {
                        warn!("Runtime download failed: {e:#}");
                        set_download_error(&state, format!("Runtime download failed: {e}"));
                    }
                }
            }
        }
    }
}

fn set_download_started(state: &Arc<Mutex<SharedWhisperState>>, label: &str) {
    let mut g = state.lock().unwrap();
    g.downloading = true;
    g.download_label = label.to_string();
    g.download_progress = 0.0;
    g.whisper_status = label.to_string();
}

fn set_download_error(state: &Arc<Mutex<SharedWhisperState>>, msg: String) {
    let mut g = state.lock().unwrap();
    g.downloading = false;
    g.download_label.clear();
    g.download_progress = 0.0;
    g.whisper_status = msg;
}

fn download_with_fallback(
    agent: &ureq::Agent,
    urls: &[&str],
    dest: &Path,
    est_bytes: u64,
    state: &Arc<Mutex<SharedWhisperState>>,
) -> anyhow::Result<()> {
    let mut last_err = None;
    for (idx, url) in urls.iter().enumerate() {
        info!("Downloading attempt {}/{}: {url}", idx + 1, urls.len());
        match stream_download(agent, url, dest, est_bytes, state) {
            Ok(()) => return Ok(()),
            Err(e) => {
                warn!("Download failed from {url}: {e:#}");
                last_err = Some(e);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("No download URLs available")))
}

fn stream_download(
    agent: &ureq::Agent,
    url: &str,
    dest: &Path,
    est_bytes: u64,
    state: &Arc<Mutex<SharedWhisperState>>,
) -> anyhow::Result<()> {
    let part = dest.with_extension("part");
    let mut resp = agent.get(url).call()?;
    let total = resp
        .body()
        .content_length()
        .filter(|&n| n > 0)
        .unwrap_or(est_bytes.max(1));
    let mut reader = resp
        .body_mut()
        .with_config()
        .limit(4 * 1024 * 1024 * 1024)
        .reader();
    let mut file = File::create(&part)?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut written: u64 = 0;
    let mut last_update = Instant::now();

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        written += n as u64;
        if last_update.elapsed() >= Duration::from_millis(120) {
            let frac = (written as f64 / total as f64).clamp(0.0, 0.99) as f32;
            state.lock().unwrap().download_progress = frac;
            last_update = Instant::now();
        }
    }
    file.flush()?;
    drop(file);

    if written < 1024 * 1024 {
        let _ = std::fs::remove_file(&part);
        return Err(anyhow::anyhow!("Downloaded file too small ({written} bytes)"));
    }
    if dest.exists() {
        let _ = std::fs::remove_file(dest);
    }
    std::fs::rename(&part, dest)?;
    Ok(())
}

fn extract_runtime_zip(zip_path: &Path, target_dir: &Path) -> anyhow::Result<usize> {
    std::fs::create_dir_all(target_dir)?;
    let file = File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut count = 0usize;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let Some(enclosed) = entry.enclosed_name() else {
            continue;
        };
        let Some(fname) = enclosed.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let lower = fname.to_ascii_lowercase();
        let keep = lower == "whisper-server.exe" || lower == "whisper-cli.exe" || lower.ends_with(".dll");
        if !keep {
            continue;
        }
        let out_path = target_dir.join(fname);
        let mut out_file = File::create(&out_path)?;
        std::io::copy(&mut entry, &mut out_file)?;
        count += 1;
    }

    if !target_dir.join("whisper-server.exe").is_file() {
        return Err(anyhow::anyhow!("whisper-server.exe missing in archive"));
    }
    Ok(count)
}

fn run_whisper_worker(state: Arc<Mutex<SharedWhisperState>>, rx: mpsc::Receiver<WorkerCmd>) {
    let local_agent = build_local_agent();
    let mut server: Option<ServerProcess> = None;

    while let Ok(cmd) = rx.recv() {
        match cmd {
            WorkerCmd::Shutdown => break,
            WorkerCmd::Transcribe(rec) => {
                let cfg = state.lock().unwrap().config.clone();
                {
                    let mut g = state.lock().unwrap();
                    g.transcribing = true;
                    g.whisper_status = "Transcribing audio...".to_string();
                }

                let res = transcribe_with_fallback(&mut server, &local_agent, &cfg, &rec, &state);
                match res {
                    Ok((text, backend_used)) => {
                        let txt_path = rec
                            .mp4_path
                            .as_deref()
                            .unwrap_or(&rec.wav_path)
                            .with_extension("txt");
                        if let Err(e) = std::fs::write(&txt_path, &text) {
                            warn!("Failed to write transcript {}: {e}", txt_path.display());
                        }
                        // Delete temp WAV only when MP4 exists and transcription succeeded.
                        if rec.mp4_path.is_some() {
                            let _ = std::fs::remove_file(&rec.wav_path);
                        }
                        let entry = TranscriptEntry {
                            id: Uuid::new_v4(),
                            timestamp_label: format_human_timestamp(),
                            mp4_path: rec
                                .mp4_path
                                .as_ref()
                                .map(|p| p.to_string_lossy().to_string())
                                .unwrap_or_default(),
                            txt_path: txt_path.to_string_lossy().to_string(),
                            text,
                            model_id: cfg
                                .custom_model_path
                                .as_deref()
                                .and_then(|p| Path::new(p).file_name().and_then(|s| s.to_str()))
                                .unwrap_or(&cfg.model_id)
                                .to_string(),
                            backend_used: backend_used.clone(),
                            duration_secs: rec.duration_secs,
                        };
                        let mut g = state.lock().unwrap();
                        g.transcribing = false;
                        g.active_backend = backend_used;
                        g.whisper_status = "Transcribed".to_string();
                        g.latest_transcript = Some(entry.clone());
                        g.recent_transcripts.insert(0, entry);
                        g.recent_transcripts.truncate(MAX_RECENT_TRANSCRIPTS);
                    }
                    Err(e) => {
                        warn!("Whisper transcription failed: {e:#}");
                        let mut g = state.lock().unwrap();
                        g.transcribing = false;
                        g.whisper_status = format!("Error: {e}");
                    }
                }
            }
        }
    }

    if let Some(mut s) = server.take() {
        s.kill();
    }
}

fn transcribe_with_fallback(
    server: &mut Option<ServerProcess>,
    agent: &ureq::Agent,
    cfg: &WhisperConfig,
    rec: &CompletedRecording,
    state: &Arc<Mutex<SharedWhisperState>>,
) -> anyhow::Result<(String, String)> {
    let model_path = resolve_model_path(cfg)
        .ok_or_else(|| anyhow::anyhow!("Selected Whisper model is not installed"))?;
    let wav_bytes = std::fs::read(&rec.wav_path)
        .map_err(|e| anyhow::anyhow!("Failed to read WAV {}: {e}", rec.wav_path.display()))?;
    if wav_bytes.len() <= 44 {
        return Err(anyhow::anyhow!("Recorded audio is empty"));
    }

    let cuda_exe = cuda_server_exe(&cfg.whisper_dir);
    let cpu_exe = cpu_server_exe(&cfg.whisper_dir);
    let try_cuda = cfg.use_cuda && cuda_exe.is_file();

    if try_cuda {
        match ensure_server(server, &cuda_exe, &model_path, &cfg.language, true, "CUDA", state) {
            Ok(()) => {
                let s = server.as_ref().unwrap();
                match run_inference(agent, s.port, &wav_bytes, &cfg.language) {
                    Ok(text) => return Ok((text, s.backend_label.clone())),
                    Err(e) => {
                        warn!("CUDA whisper inference failed, falling back to CPU: {e:#}");
                        if let Some(mut dead) = server.take() {
                            dead.kill();
                        }
                    }
                }
            }
            Err(e) => {
                warn!("CUDA whisper-server startup failed, falling back to CPU: {e:#}");
                if let Some(mut dead) = server.take() {
                    dead.kill();
                }
            }
        }
    }

    // CPU fallback: prefer standalone CPU runtime; CUDA package also ships ggml-cpu-*.dll for --no-gpu
    let (fallback_exe, label) = if cpu_exe.is_file() {
        (cpu_exe, if try_cuda { "CPU (fallback)" } else { "CPU" })
    } else if cuda_exe.is_file() {
        (cuda_exe, if try_cuda { "CPU (fallback)" } else { "CPU" })
    } else {
        return Err(anyhow::anyhow!("No Whisper runtime installed (download CUDA or CPU runtime)"));
    };

    ensure_server(server, &fallback_exe, &model_path, &cfg.language, false, label, state)?;
    let s = server.as_ref().unwrap();
    let text = run_inference(agent, s.port, &wav_bytes, &cfg.language)?;
    Ok((text, s.backend_label.clone()))
}

fn to_abs_path(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|d| d.join(p))
            .unwrap_or_else(|_| p.to_path_buf())
    }
}

fn ensure_server(
    slot: &mut Option<ServerProcess>,
    exe: &Path,
    model_path: &Path,
    language: &str,
    cuda_mode: bool,
    backend_label: &str,
    state: &Arc<Mutex<SharedWhisperState>>,
) -> anyhow::Result<()> {
    if let Some(ref mut existing) = slot {
        let same = existing.model_path == model_path
            && existing.language == language
            && existing.cuda_mode == cuda_mode
            && existing.child.try_wait().ok().flatten().is_none();
        if same {
            return Ok(());
        }
        existing.kill();
        *slot = None;
    }

    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    drop(listener);

    let abs_exe = to_abs_path(exe);
    let abs_model = to_abs_path(model_path);

    let mut cmd = Command::new(&abs_exe);
    cmd.args([
        "--host",
        "127.0.0.1",
        "--port",
        &port.to_string(),
        "--model",
        &abs_model.to_string_lossy(),
        "--language",
        language,
        "--no-timestamps",
    ]);
    if !cuda_mode {
        cmd.arg("--no-gpu");
    }
    if let Some(parent) = abs_exe.parent() {
        cmd.current_dir(parent);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    {
        let mut g = state.lock().unwrap();
        g.whisper_status = format!("Loading model on {backend_label}...");
        g.active_backend = backend_label.to_string();
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| anyhow::anyhow!("Failed to launch {}: {e}", exe.display()))?;

    let local_agent = build_local_agent();
    let health_url = format!("http://127.0.0.1:{port}/");
    let deadline = Instant::now() + Duration::from_secs(90);
    let mut ready = false;
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(anyhow::anyhow!("whisper-server exited early ({status})"));
        }
        if let Ok(resp) = local_agent.get(&health_url).call() {
            let code = resp.status().as_u16();
            if code < 500 {
                ready = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    if !ready {
        let _ = child.kill();
        let _ = child.wait();
        return Err(anyhow::anyhow!("whisper-server timed out waiting for readiness"));
    }

    info!("whisper-server ready on 127.0.0.1:{port} ({backend_label})");
    *slot = Some(ServerProcess {
        child,
        port,
        model_path: model_path.to_path_buf(),
        language: language.to_string(),
        cuda_mode,
        backend_label: backend_label.to_string(),
    });
    Ok(())
}

fn run_inference(
    agent: &ureq::Agent,
    port: u16,
    wav_bytes: &[u8],
    language: &str,
) -> anyhow::Result<String> {
    let boundary = format!("----StudioRsWhisper{}", Uuid::new_v4().simple());
    let body = build_multipart_wav_request(wav_bytes, "recording.wav", language, &boundary);
    let url = format!("http://127.0.0.1:{port}/inference");
    let content_type = format!("multipart/form-data; boundary={boundary}");

    let mut resp = agent
        .post(&url)
        .header("Content-Type", &content_type)
        .send(&body[..])?;
    let status = resp.status().as_u16();
    let text = resp.body_mut().read_to_string()?;
    if status >= 400 {
        return Err(anyhow::anyhow!("whisper-server HTTP {status}: {text}"));
    }
    parse_whisper_json_text(&text)
}

fn format_human_timestamp() -> String {
    #[cfg(windows)]
    unsafe {
        let st = windows::Win32::System::SystemInformation::GetLocalTime();
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    }
    #[cfg(not(windows))]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!("ts:{secs}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_contains_all_five_models_and_default() {
        assert_eq!(MODEL_CATALOG.len(), 5);
        let def = find_model_spec(DEFAULT_WHISPER_MODEL_ID).expect("default model present");
        assert_eq!(def.filename, "ggml-large-v3-turbo-q5_0.bin");
        assert!(find_model_spec("large-v3-q5_0").is_some());
        assert!(find_model_spec("large-v3-turbo").is_some());
        assert!(find_model_spec("medium-q5_0").is_some());
        assert!(find_model_spec("small-q5_1").is_some());
    }

    #[test]
    fn multipart_wav_request_contains_fields_and_bytes() {
        let wav = b"RIFFfakewav";
        let payload = build_multipart_wav_request(wav, "clip.wav", "fa", "BOUND123");
        let text = String::from_utf8_lossy(&payload);
        assert!(text.contains("--BOUND123\r\n"));
        assert!(text.contains("name=\"language\"\r\n\r\nfa\r\n"));
        assert!(text.contains("name=\"response_format\"\r\n\r\njson\r\n"));
        assert!(text.contains("name=\"temperature\"\r\n\r\n0.0\r\n"));
        assert!(text.contains("filename=\"clip.wav\""));
        assert!(text.contains("RIFFfakewav"));
        assert!(text.ends_with("--BOUND123--\r\n"));
    }

    #[test]
    fn parse_whisper_json_trims_text() {
        let ok = parse_whisper_json_text(r#"{"text": "  سلام دنیا  "}"#).unwrap();
        assert_eq!(ok, "سلام دنیا");
        assert!(parse_whisper_json_text("not json").is_err());
    }
}
