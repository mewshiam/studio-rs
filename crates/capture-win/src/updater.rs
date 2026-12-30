use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use tracing::{info, warn};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES_LATEST_API: &str = "https://api.github.com/repos/mewshiam/studio-rs/releases/latest";
const RELEASE_ASSET_NAME: &str = "studio-rs-windows-x64.zip";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: String,
    pub release_notes: String,
    pub html_url: String,
    pub download_url: String,
    pub asset_size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate { checked_version: String },
    UpdateAvailable(ReleaseInfo),
    Downloading { version: String, progress: f32 },
    Installing { version: String },
    ReadyToRestart { version: String },
    Error(String),
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

pub fn parse_semver(tag: &str) -> Option<(u32, u32, u32)> {
    let trimmed = tag.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    let patch = parts.next()?.parse::<u32>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(c), Some(l)) => l > c,
        _ => false,
    }
}

/// Removes leftover `*.exe.old` backups from a prior in-app self-update.
pub fn cleanup_old_update_backups() {
    let Ok(cur) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = cur.parent() else {
        return;
    };
    for name in ["studio-node.exe.old", "operator-desk.exe.old"] {
        let p = dir.join(name);
        if p.exists() {
            let _ = std::fs::remove_file(&p);
        }
    }
    let staging = dir.join(".update_staging");
    if staging.is_dir() {
        let _ = std::fs::remove_dir_all(&staging);
    }
}

/// Relaunches the current executable with the original CLI arguments (excluding argv[0]).
pub fn relaunch_current_exe() -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    std::process::Command::new(exe).args(args).spawn()?;
    Ok(())
}

fn build_github_agent(timeout_secs: u64) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let cfg = ureq::config::Config::builder()
        .tls_config(tls)
        .max_redirects(10)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(timeout_secs)))
        .timeout_per_read(Some(Duration::from_secs(timeout_secs)))
        .build();
    ureq::Agent::new_with_config(cfg)
}

#[derive(Clone)]
pub struct AppUpdater {
    status: Arc<Mutex<UpdateStatus>>,
}

impl Default for AppUpdater {
    fn default() -> Self {
        Self::new()
    }
}

impl AppUpdater {
    pub fn new() -> Self {
        Self {
            status: Arc::new(Mutex::new(UpdateStatus::Idle)),
        }
    }

    pub fn status(&self) -> UpdateStatus {
        self.status.lock().unwrap().clone()
    }

    pub fn check_for_updates(&self, silent_on_error: bool) {
        {
            let mut g = self.status.lock().unwrap();
            if matches!(
                *g,
                UpdateStatus::Checking | UpdateStatus::Downloading { .. } | UpdateStatus::Installing { .. }
            ) {
                return;
            }
            *g = UpdateStatus::Checking;
        }
        let status_c = Arc::clone(&self.status);
        std::thread::Builder::new()
            .name("app-update-check".into())
            .spawn(move || {
                match fetch_latest_release() {
                    Ok(Some(info)) => {
                        info!("Update available: {} -> {}", CURRENT_VERSION, info.version);
                        *status_c.lock().unwrap() = UpdateStatus::UpdateAvailable(info);
                    }
                    Ok(None) => {
                        *status_c.lock().unwrap() = UpdateStatus::UpToDate {
                            checked_version: CURRENT_VERSION.to_string(),
                        };
                    }
                    Err(e) => {
                        if silent_on_error {
                            warn!("Silent update check failed: {e:#}");
                            *status_c.lock().unwrap() = UpdateStatus::Idle;
                        } else {
                            warn!("Update check failed: {e:#}");
                            *status_c.lock().unwrap() = UpdateStatus::Error(format!("{e}"));
                        }
                    }
                }
            })
            .ok();
    }

    pub fn download_and_install(&self, info: ReleaseInfo) {
        {
            let mut g = self.status.lock().unwrap();
            if matches!(
                *g,
                UpdateStatus::Downloading { .. } | UpdateStatus::Installing { .. }
            ) {
                return;
            }
            *g = UpdateStatus::Downloading {
                version: info.version.clone(),
                progress: 0.0,
            };
        }
        let status_c = Arc::clone(&self.status);
        std::thread::Builder::new()
            .name("app-update-install".into())
            .spawn(move || {
                if let Err(e) = perform_download_and_install(&info, &status_c) {
                    warn!("Update install failed: {e:#}");
                    *status_c.lock().unwrap() = UpdateStatus::Error(format!("Update failed: {e}"));
                } else {
                    *status_c.lock().unwrap() = UpdateStatus::ReadyToRestart {
                        version: info.version.clone(),
                    };
                }
            })
            .ok();
    }
}

fn fetch_latest_release() -> anyhow::Result<Option<ReleaseInfo>> {
    let agent = build_github_agent(30);
    let ua = format!("studio-rs/{CURRENT_VERSION}");
    let mut resp = agent
        .get(RELEASES_LATEST_API)
        .header("User-Agent", &ua)
        .header("Accept", "application/vnd.github+json")
        .call()?;

    let mut body = String::new();
    resp.body_mut()
        .with_config()
        .limit(4 * 1024 * 1024)
        .reader()
        .read_to_string(&mut body)?;

    let gh: GhRelease = serde_json::from_str(&body)
        .map_err(|e| anyhow::anyhow!("Invalid GitHub release JSON: {e}"))?;

    if !is_newer_version(CURRENT_VERSION, &gh.tag_name) {
        return Ok(None);
    }

    let asset = gh
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(RELEASE_ASSET_NAME))
        .ok_or_else(|| anyhow::anyhow!("Asset '{RELEASE_ASSET_NAME}' missing in {}", gh.tag_name))?;

    Ok(Some(ReleaseInfo {
        version: gh.tag_name.trim_start_matches(['v', 'V']).to_string(),
        tag_name: gh.tag_name,
        release_notes: gh.body.trim().to_string(),
        html_url: gh.html_url,
        download_url: asset.browser_download_url.clone(),
        asset_size_bytes: asset.size,
    }))
}

fn perform_download_and_install(
    info: &ReleaseInfo,
    status: &Arc<Mutex<UpdateStatus>>,
) -> anyhow::Result<()> {
    let cur_exe = std::env::current_exe()?;
    let exe_dir = cur_exe
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Cannot determine application directory"))?
        .to_path_buf();
    let cur_exe_name = cur_exe
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| anyhow::anyhow!("Invalid executable name"))?
        .to_string();

    let staging = exe_dir.join(".update_staging");
    if staging.exists() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    std::fs::create_dir_all(&staging)?;

    let zip_path = staging.join("update.zip");
    let agent = build_github_agent(120);
    let ua = format!("studio-rs/{CURRENT_VERSION}");
    let mut resp = agent
        .get(&info.download_url)
        .header("User-Agent", &ua)
        .call()?;

    let total = resp
        .body()
        .content_length()
        .filter(|&n| n > 0)
        .unwrap_or(info.asset_size_bytes.max(1));

    let mut reader = resp
        .body_mut()
        .with_config()
        .limit(512 * 1024 * 1024)
        .reader();
    let mut file = File::create(&zip_path)?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut written: u64 = 0;
    let mut last_tick = Instant::now();
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        written += n as u64;
        if last_tick.elapsed() >= Duration::from_millis(120) {
            let p = (written as f64 / total as f64).clamp(0.0, 0.99) as f32;
            *status.lock().unwrap() = UpdateStatus::Downloading {
                version: info.version.clone(),
                progress: p,
            };
            last_tick = Instant::now();
        }
    }
    file.flush()?;
    drop(file);

    *status.lock().unwrap() = UpdateStatus::Installing {
        version: info.version.clone(),
    };

    let extracted = extract_release_files(&zip_path, &staging)?;
    let current_staged = staging.join(&cur_exe_name);
    let current_meta = std::fs::metadata(&current_staged)
        .map_err(|_| anyhow::anyhow!("Updated '{cur_exe_name}' not found in release zip"))?;
    if current_meta.len() <= 65_536 {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(anyhow::anyhow!(
            "Downloaded '{cur_exe_name}' is unexpectedly small ({} bytes)",
            current_meta.len()
        ));
    }

    // Swap executables safely (Windows allows renaming a running .exe in-place).
    let mut swapped: Vec<(PathBuf, PathBuf)> = Vec::new();
    for fname in ["studio-node.exe", "operator-desk.exe"] {
        if !extracted.iter().any(|n| n.eq_ignore_ascii_case(fname)) {
            continue;
        }
        let staged = staging.join(fname);
        if !staged.is_file() {
            continue;
        }
        let target = exe_dir.join(fname);
        let backup = exe_dir.join(format!("{fname}.old"));
        if backup.exists() {
            let _ = std::fs::remove_file(&backup);
        }
        let had_existing = target.exists();
        if had_existing {
            if let Err(e) = std::fs::rename(&target, &backup) {
                rollback_swapped(&swapped);
                let _ = std::fs::remove_dir_all(&staging);
                return Err(anyhow::anyhow!("Failed to backup {fname}: {e}"));
            }
        }
        if let Err(e) = std::fs::rename(&staged, &target) {
            if had_existing {
                let _ = std::fs::rename(&backup, &target);
            }
            rollback_swapped(&swapped);
            let _ = std::fs::remove_dir_all(&staging);
            return Err(anyhow::anyhow!("Failed to replace {fname}: {e}"));
        }
        swapped.push((target, backup));
    }

    let staged_readme = staging.join("README.md");
    if staged_readme.is_file() {
        let _ = std::fs::copy(&staged_readme, exe_dir.join("README.md"));
    }

    let _ = std::fs::remove_dir_all(&staging);
    info!("Installed studio-rs v{} into {}", info.version, exe_dir.display());
    Ok(())
}

fn rollback_swapped(swapped: &[(PathBuf, PathBuf)]) {
    for (target, backup) in swapped.iter().rev() {
        if backup.exists() {
            let _ = std::fs::remove_file(target);
            let _ = std::fs::rename(backup, target);
        }
    }
}

fn extract_release_files(zip_path: &Path, staging: &Path) -> anyhow::Result<Vec<String>> {
    let file = File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut extracted = Vec::new();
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
        let keep = fname.eq_ignore_ascii_case("studio-node.exe")
            || fname.eq_ignore_ascii_case("operator-desk.exe")
            || fname.eq_ignore_ascii_case("README.md");
        if !keep {
            continue;
        }
        let dest = staging.join(fname);
        let mut out = File::create(&dest)?;
        std::io::copy(&mut entry, &mut out)?;
        extracted.push(fname.to_string());
    }
    Ok(extracted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parsing_and_comparison() {
        assert_eq!(parse_semver("0.5.0"), Some((0, 5, 0)));
        assert_eq!(parse_semver("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_semver("V0.10.1-beta.1"), Some((0, 10, 1)));
        assert_eq!(parse_semver("invalid"), None);

        assert!(is_newer_version("0.5.0", "v0.5.1"));
        assert!(is_newer_version("0.5.0", "v0.10.0"));
        assert!(is_newer_version("0.5.0", "1.0.0"));
        assert!(!is_newer_version("0.5.0", "v0.5.0"));
        assert!(!is_newer_version("0.5.0", "v0.4.9"));
        assert!(!is_newer_version("0.5.0", "whisper-models"));
    }
}
