use smoothcap_domain::calculator::validate_output_dir;
use smoothcap_domain::{ClipMetadata, DomainError};
use smoothcap_mux::{probe_fmp4_duration_secs, trim_fmp4_lossless};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub fn scan_library(output_dir: &Path) -> Vec<ClipMetadata> {
    if validate_output_dir(output_dir).is_err() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(output_dir) else {
        return Vec::new();
    };

    let mut clips = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let is_screenshot = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp");
        let is_video = matches!(ext.as_str(), "mp4" | "mkv" | "mov");
        if !is_screenshot && !is_video {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let modified_epoch_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let filename = entry.file_name().to_string_lossy().into_owned();
        let duration_secs = if is_video && ext == "mp4" {
            probe_fmp4_duration_secs(&path)
        } else {
            None
        };
        let resolution_label = if is_screenshot {
            "PNG 무손실".to_string()
        } else {
            "fMP4".to_string()
        };

        clips.push(ClipMetadata {
            path: path.to_string_lossy().into_owned(),
            filename,
            size_bytes: meta.len(),
            modified_epoch_secs,
            is_screenshot,
            duration_secs,
            resolution_label,
        });
    }

    clips.sort_by_key(|a| std::cmp::Reverse(a.modified_epoch_secs));
    clips
}

pub fn safe_delete_clip(output_dir: &Path, clip_path: &Path) -> Result<(), DomainError> {
    let canonical_dir =
        fs::canonicalize(output_dir).map_err(|e| DomainError::InvalidOutputPath(e.to_string()))?;
    let canonical_clip =
        fs::canonicalize(clip_path).map_err(|e| DomainError::InvalidOutputPath(e.to_string()))?;
    if !canonical_clip.starts_with(&canonical_dir) {
        return Err(DomainError::InvalidOutputPath(
            "지정된 저장 폴더 외부의 파일은 삭제할 수 없습니다".to_string(),
        ));
    }
    fs::remove_file(&canonical_clip).map_err(|e| DomainError::Engine(e.to_string()))?;
    Ok(())
}

pub fn trim_clip_lossless(
    output_dir: &Path,
    clip_path: &Path,
    start_secs: f64,
    end_secs: f64,
) -> Result<PathBuf, DomainError> {
    let canonical_dir =
        fs::canonicalize(output_dir).map_err(|e| DomainError::InvalidOutputPath(e.to_string()))?;
    let canonical_clip =
        fs::canonicalize(clip_path).map_err(|e| DomainError::InvalidOutputPath(e.to_string()))?;
    if !canonical_clip.starts_with(&canonical_dir) {
        return Err(DomainError::InvalidOutputPath(
            "지정된 저장 폴더 외부의 파일은 편집할 수 없습니다".to_string(),
        ));
    }
    let stem = canonical_clip
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    let base_name = format!("{stem}_trim_{}s_{}s", start_secs as u64, end_secs as u64);
    let mut out_path = canonical_dir.join(format!("{base_name}.mp4"));
    let mut suffix = 2u32;
    while out_path.exists() {
        out_path = canonical_dir.join(format!("{base_name}_{suffix}.mp4"));
        suffix = suffix.saturating_add(1);
    }
    trim_fmp4_lossless(&canonical_clip, &out_path, start_secs, end_secs)?;
    Ok(out_path)
}
