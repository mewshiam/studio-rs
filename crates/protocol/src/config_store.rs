use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::Serialize;

pub const MAX_CONFIG_BACKUPS: usize = 20;
pub const AUTO_BACKUP_MIN_INTERVAL_SECS: u64 = 10;
pub const BACKUP_DIR_NAME: &str = "config_backups";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigBackupInfo {
    pub path: PathBuf,
    pub filename: String,
    pub label: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    Unchanged,
    Saved { backup_created: Option<PathBuf> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadOutcome<T> {
    Loaded(T),
    RecoveredFromBackup { value: T, source: String },
    NotFound,
}

/// Converts Unix epoch seconds into `(year, month, day, hour, minute, second)` in UTC
/// using Howard Hinnant's civil-from-days algorithm.
fn civil_from_unix_secs(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let hour = (sod / 3_600) as u32;
    let minute = ((sod % 3_600) / 60) as u32;
    let second = (sod % 60) as u32;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m, d, hour, minute, second)
}

pub fn format_utc_timestamp(secs: u64) -> String {
    let (y, m, d, hh, mm, ss) = civil_from_unix_secs(secs);
    format!("{y:04}{m:02}{d:02}_{hh:02}{mm:02}{ss:02}")
}

pub fn format_now_utc_display() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let (y, m, d, hh, mm, ss) = civil_from_unix_secs(secs);
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02} UTC")
}

fn now_utc_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format_utc_timestamp(secs)
}

fn parent_dir_or_dot(path: &Path) -> PathBuf {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

fn file_stem_str(config_path: &Path) -> String {
    config_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("config")
        .to_string()
}

pub fn backups_dir_for(config_path: &Path) -> PathBuf {
    parent_dir_or_dot(config_path).join(BACKUP_DIR_NAME)
}

pub fn bak_path_for(config_path: &Path) -> PathBuf {
    let mut name = config_path
        .file_name()
        .map(|s| s.to_os_string())
        .unwrap_or_else(|| "config.json".into());
    name.push(".bak");
    parent_dir_or_dot(config_path).join(name)
}

/// Atomically writes `data` to `target` via a sibling temp file + `sync_all()` + rename
/// (with brief retries for transient Windows AV locks and copy fallback).
pub fn atomic_write_bytes(target: &Path, data: &[u8]) -> io::Result<()> {
    let parent = parent_dir_or_dot(target);
    fs::create_dir_all(&parent)?;

    let fname = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("config.json");
    let tmp_path = parent.join(format!("{fname}.tmp.{}", std::process::id()));

    {
        let mut f = File::create(&tmp_path)?;
        f.write_all(data)?;
        f.sync_all()?;
    }

    let mut last_err: Option<io::Error> = None;
    for attempt in 0..3 {
        match fs::rename(&tmp_path, target) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && attempt < 2 => {
                last_err = Some(e);
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                last_err = Some(e);
                break;
            }
        }
    }

    match fs::copy(&tmp_path, target) {
        Ok(_) => {
            let _ = fs::remove_file(&tmp_path);
            Ok(())
        }
        Err(copy_err) => {
            let _ = fs::remove_file(&tmp_path);
            Err(last_err.unwrap_or(copy_err))
        }
    }
}

fn format_backup_label(stem: &str, filename: &str) -> String {
    let prefix = format!("{stem}_");
    if let Some(rest) = filename.strip_prefix(&prefix).and_then(|s| s.strip_suffix(".json")) {
        if rest.len() >= 15 && rest.as_bytes()[8] == b'_' {
            let base = format!(
                "{}-{}-{} {}:{}:{}",
                &rest[0..4],
                &rest[4..6],
                &rest[6..8],
                &rest[9..11],
                &rest[11..13],
                &rest[13..15]
            );
            if rest.len() > 15 {
                return format!("{base} ({}) UTC", &rest[16..]);
            }
            return format!("{base} UTC");
        }
    }
    filename.to_string()
}

fn collect_snapshot_paths(config_path: &Path) -> Vec<(String, PathBuf)> {
    let dir = backups_dir_for(config_path);
    let stem = file_stem_str(config_path);
    let prefix = format!("{stem}_");
    let mut items = Vec::new();
    let Ok(rd) = fs::read_dir(&dir) else {
        return items;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.starts_with(&prefix) && name.ends_with(".json") {
            items.push((name.to_string(), p));
        }
    }
    items.sort_by(|a, b| b.0.cmp(&a.0));
    items
}

fn prune_old_backups(config_path: &Path, keep: usize) {
    let items = collect_snapshot_paths(config_path);
    if items.len() <= keep {
        return;
    }
    for (_, p) in &items[keep..] {
        let _ = fs::remove_file(p);
    }
}

fn unique_snapshot_path(config_path: &Path) -> PathBuf {
    let dir = backups_dir_for(config_path);
    let stem = file_stem_str(config_path);
    let ts = now_utc_timestamp();
    let base = dir.join(format!("{stem}_{ts}.json"));
    if !base.exists() {
        return base;
    }
    for i in 1..1000u32 {
        let candidate = dir.join(format!("{stem}_{ts}_{i}.json"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}_{ts}_extra.json"))
}

fn write_snapshot(config_path: &Path, data: &[u8]) -> io::Result<PathBuf> {
    let snap = unique_snapshot_path(config_path);
    atomic_write_bytes(&snap, data)?;
    prune_old_backups(config_path, MAX_CONFIG_BACKUPS);
    Ok(snap)
}

/// Lists timestamped rotating snapshots (newest first) followed by the `.bak` mirror if present.
pub fn list_config_backups(config_path: &Path) -> Vec<ConfigBackupInfo> {
    let stem = file_stem_str(config_path);
    let mut out = Vec::new();
    for (filename, path) in collect_snapshot_paths(config_path) {
        let size_bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let label = format_backup_label(&stem, &filename);
        out.push(ConfigBackupInfo {
            path,
            filename,
            label,
            size_bytes,
        });
    }

    let bak = bak_path_for(config_path);
    if bak.is_file() {
        let filename = bak
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("config.json.bak")
            .to_string();
        let size_bytes = fs::metadata(&bak).map(|m| m.len()).unwrap_or(0);
        out.push(ConfigBackupInfo {
            path: bak,
            filename,
            label: "Latest .bak mirror".to_string(),
            size_bytes,
        });
    }
    out
}

/// Saves JSON atomically to `path` while maintaining `<path>.bak` and rotating snapshots
/// inside `config_backups/`.
pub fn save_json_with_backup<T: Serialize>(
    path: &Path,
    value: &T,
    force_backup: bool,
) -> io::Result<SaveOutcome> {
    let new_text = serde_json::to_string_pretty(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let new_bytes = new_text.as_bytes();
    let existing = fs::read(path).ok();

    if !force_backup {
        if let Some(ref old) = existing {
            if old.as_slice() == new_bytes {
                return Ok(SaveOutcome::Unchanged);
            }
        }
    }

    let mut backup_created: Option<PathBuf> = None;
    let bak_path = bak_path_for(path);

    if let Some(ref old) = existing {
        if serde_json::from_slice::<serde_json::Value>(old).is_ok() {
            let _ = atomic_write_bytes(&bak_path, old);
            if !force_backup {
                let snapshots = collect_snapshot_paths(path);
                let should_snapshot = match snapshots.first() {
                    None => true,
                    Some((_, newest_path)) => {
                        let differs = fs::read(newest_path)
                            .map(|b| b.as_slice() != old.as_slice())
                            .unwrap_or(true);
                        let age_ok = fs::metadata(newest_path)
                            .and_then(|m| m.modified())
                            .ok()
                            .and_then(|mt| SystemTime::now().duration_since(mt).ok())
                            .map(|d| d.as_secs() >= AUTO_BACKUP_MIN_INTERVAL_SECS)
                            .unwrap_or(true);
                        differs && age_ok
                    }
                };
                if should_snapshot {
                    if let Ok(snap) = write_snapshot(path, old) {
                        backup_created = Some(snap);
                    }
                }
            }
        }
    }

    atomic_write_bytes(path, new_bytes)?;

    if !bak_path.exists() {
        let _ = atomic_write_bytes(&bak_path, new_bytes);
    }

    if force_backup {
        let snap = write_snapshot(path, new_bytes)?;
        backup_created = Some(snap);
    }

    Ok(SaveOutcome::Saved { backup_created })
}

fn preserve_corrupt_file(path: &Path) {
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("config.json");
    let ts = now_utc_timestamp();
    let corrupt_path = parent_dir_or_dot(path).join(format!("{fname}.corrupt.{ts}"));
    if fs::rename(path, &corrupt_path).is_err() {
        let _ = fs::copy(path, &corrupt_path);
    }
}

/// Loads JSON from `path`, falling back to `<path>.bak` and then newest valid snapshot
/// in `config_backups/` (while preserving any corrupt primary file as `*.corrupt.<ts>`).
pub fn load_json_with_recovery<T: DeserializeOwned>(path: &Path) -> LoadOutcome<T> {
    let primary_existed = path.exists();
    if primary_existed {
        if let Ok(bytes) = fs::read(path) {
            if let Ok(val) = serde_json::from_slice::<T>(&bytes) {
                return LoadOutcome::Loaded(val);
            }
        }
        preserve_corrupt_file(path);
    }

    let bak = bak_path_for(path);
    if bak.is_file() {
        if let Ok(bytes) = fs::read(&bak) {
            if let Ok(val) = serde_json::from_slice::<T>(&bytes) {
                let _ = atomic_write_bytes(path, &bytes);
                let src = bak
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("config.json.bak")
                    .to_string();
                return LoadOutcome::RecoveredFromBackup {
                    value: val,
                    source: src,
                };
            }
        }
    }

    for info in list_config_backups(path) {
        if info.path == bak {
            continue;
        }
        if let Ok(bytes) = fs::read(&info.path) {
            if let Ok(val) = serde_json::from_slice::<T>(&bytes) {
                let _ = atomic_write_bytes(path, &bytes);
                return LoadOutcome::RecoveredFromBackup {
                    value: val,
                    source: info.filename,
                };
            }
        }
    }

    LoadOutcome::NotFound
}

/// Validates `backup_path` as `T`, saves a safety snapshot of the current valid config,
/// and atomically restores `backup_path` into `config_path`.
pub fn restore_config_backup<T: DeserializeOwned + Serialize>(
    config_path: &Path,
    backup_path: &Path,
) -> io::Result<T> {
    let raw = fs::read(backup_path)?;
    let restored: T = serde_json::from_slice(&raw)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("Invalid backup JSON: {e}")))?;

    if let Ok(old) = fs::read(config_path) {
        if serde_json::from_slice::<serde_json::Value>(&old).is_ok() {
            let _ = atomic_write_bytes(&bak_path_for(config_path), &old);
            let _ = write_snapshot(config_path, &old);
        }
    }

    let formatted = serde_json::to_string_pretty(&restored)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    atomic_write_bytes(config_path, formatted.as_bytes())?;
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};
    use uuid::Uuid;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    struct SampleCfg {
        name: String,
        value: u32,
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("studio_rs_cfg_test_{label}_{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn utc_timestamp_formatting_matches_expected() {
        assert_eq!(format_utc_timestamp(0), "19700101_000000");
        assert_eq!(format_utc_timestamp(1_735_689_600), "20250101_000000");
    }

    #[test]
    fn save_unchanged_and_rotating_backup_pruning() {
        let dir = temp_dir("save_prune");
        let path = dir.join("config.json");
        let cfg1 = SampleCfg {
            name: "alpha".into(),
            value: 1,
        };

        let out1 = save_json_with_backup(&path, &cfg1, false).unwrap();
        assert!(matches!(out1, SaveOutcome::Saved { .. }));
        assert!(path.is_file());
        assert!(bak_path_for(&path).is_file());

        let out2 = save_json_with_backup(&path, &cfg1, false).unwrap();
        assert_eq!(out2, SaveOutcome::Unchanged);

        for i in 0..(MAX_CONFIG_BACKUPS + 5) {
            let cfg = SampleCfg {
                name: format!("snap-{i}"),
                value: i as u32,
            };
            let out = save_json_with_backup(&path, &cfg, true).unwrap();
            assert!(matches!(
                out,
                SaveOutcome::Saved {
                    backup_created: Some(_)
                }
            ));
        }

        let snapshots = collect_snapshot_paths(&path);
        assert_eq!(snapshots.len(), MAX_CONFIG_BACKUPS);
        let listed = list_config_backups(&path);
        assert_eq!(listed.len(), MAX_CONFIG_BACKUPS + 1); // + .bak mirror

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovery_from_bak_and_snapshot_dir() {
        let dir = temp_dir("recovery");
        let path = dir.join("config.json");
        let v1 = SampleCfg {
            name: "first".into(),
            value: 10,
        };
        let v2 = SampleCfg {
            name: "second".into(),
            value: 20,
        };

        save_json_with_backup(&path, &v1, true).unwrap();
        save_json_with_backup(&path, &v2, false).unwrap();
        // Corrupt primary file -> recovers from .bak (which holds v1)
        fs::write(&path, b"{ broken json").unwrap();

        match load_json_with_recovery::<SampleCfg>(&path) {
            LoadOutcome::RecoveredFromBackup { value, source } => {
                assert_eq!(value, v1);
                assert_eq!(source, "config.json.bak");
            }
            other => panic!("expected recovery from .bak, got {other:?}"),
        }

        // Confirm corrupt copy was preserved
        let corrupt_exists = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("config.json.corrupt."));
        assert!(corrupt_exists);

        // Remove primary and .bak -> recovers from newest snapshot in config_backups/
        fs::remove_file(&path).unwrap();
        fs::remove_file(bak_path_for(&path)).unwrap();
        match load_json_with_recovery::<SampleCfg>(&path) {
            LoadOutcome::RecoveredFromBackup { value, source } => {
                assert_eq!(value, v1);
                assert!(source.starts_with("config_") && source.ends_with(".json"));
            }
            other => panic!("expected recovery from snapshot, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_validates_and_preserves_current_config() {
        let dir = temp_dir("restore");
        let path = dir.join("config.json");
        let v1 = SampleCfg {
            name: "v1".into(),
            value: 1,
        };
        let v2 = SampleCfg {
            name: "v2".into(),
            value: 2,
        };

        let out = save_json_with_backup(&path, &v1, true).unwrap();
        let snap_v1 = match out {
            SaveOutcome::Saved {
                backup_created: Some(p),
            } => p,
            _ => panic!("expected snapshot path"),
        };
        save_json_with_backup(&path, &v2, false).unwrap();

        // Corrupt backup must fail without modifying active config
        let bad_bak = dir.join("bad.json");
        fs::write(&bad_bak, b"not-json").unwrap();
        assert!(restore_config_backup::<SampleCfg>(&path, &bad_bak).is_err());
        match load_json_with_recovery::<SampleCfg>(&path) {
            LoadOutcome::Loaded(cur) => assert_eq!(cur, v2),
            other => panic!("expected untouched v2, got {other:?}"),
        }

        let restored: SampleCfg = restore_config_backup(&path, &snap_v1).unwrap();
        assert_eq!(restored, v1);
        match load_json_with_recovery::<SampleCfg>(&path) {
            LoadOutcome::Loaded(cur) => assert_eq!(cur, v1),
            other => panic!("expected restored v1, got {other:?}"),
        }
        // Pre-restore v2 should now live in config.json.bak
        let bak_val: SampleCfg = serde_json::from_slice(&fs::read(bak_path_for(&path)).unwrap()).unwrap();
        assert_eq!(bak_val, v2);

        let _ = fs::remove_dir_all(&dir);
    }
}
