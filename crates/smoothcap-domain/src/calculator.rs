use crate::error::DomainError;
use crate::media::VideoCodec;
use std::path::{Component, Path};

pub fn recommended_bitrate_mbps(width: u32, height: u32, fps: u32, codec: VideoCodec) -> u32 {
    let mpix_per_sec = (width as f64 * height as f64 * fps as f64) / 1_000_000.0;
    let codec_factor = match codec {
        VideoCodec::Av1 => 0.085,
        VideoCodec::Hevc => 0.105,
        VideoCodec::H264 => 0.145,
        VideoCodec::ProRes => 0.450,
    };
    let raw = (mpix_per_sec * codec_factor).round() as u32;
    let max_cap = if codec == VideoCodec::ProRes {
        500
    } else if mpix_per_sec >= 1500.0 {
        350
    } else {
        150
    };
    raw.clamp(10, max_cap)
}

pub fn bitrate_quality_hint(
    width: u32,
    height: u32,
    fps: u32,
    codec: VideoCodec,
    bitrate_mbps: u32,
) -> String {
    let rec = recommended_bitrate_mbps(width, height, fps, codec);
    let ratio = bitrate_mbps as f64 / rec.max(1) as f64;
    if ratio < 0.65 {
        format!("권장 비트레이트({rec} Mbps)보다 낮아 화질이 저하될 수 있습니다")
    } else if ratio < 0.90 {
        format!("표준 고화질 구간 ({fps}Hz 권장 {rec} Mbps)")
    } else if ratio <= 1.35 {
        format!("권장 비트레이트 ({fps}Hz 무손실급)")
    } else {
        format!("초고화질 아카이브 구간 ({fps}Hz 디스크 사용량 증가)")
    }
}

pub fn estimate_recording_hours(free_bytes: u64, video_mbps: u32, audio_kbps: u32) -> f64 {
    let total_bytes_per_sec =
        ((video_mbps as f64 * 1_000_000.0) + (audio_kbps as f64 * 1_000.0)) / 8.0;
    if total_bytes_per_sec <= 0.0 {
        return 0.0;
    }
    (free_bytes as f64 / total_bytes_per_sec) / 3600.0
}

pub fn estimate_replay_ram_bytes(duration_secs: u32, video_mbps: u32, audio_kbps: u32) -> u64 {
    let total_bytes_per_sec =
        ((video_mbps as f64 * 1_000_000.0) + (audio_kbps as f64 * 1_000.0)) / 8.0;
    (total_bytes_per_sec * duration_secs as f64).ceil() as u64
}

pub fn format_duration_hms(total_secs: u64) -> String {
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

pub fn format_bytes_human(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let b = bytes as f64;
    if b >= TB {
        format!("{:.2} TB", b / TB)
    } else if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn sanitize_filename_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    for ch in raw.chars() {
        if out.len() >= 64 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else if ch.is_whitespace() && !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    let upper = trimmed.to_ascii_uppercase();
    let is_windows_reserved = matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if trimmed.is_empty() || is_windows_reserved {
        "Capture".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn validate_output_dir(path: &Path) -> Result<(), DomainError> {
    let text = path.to_string_lossy();
    if text.trim().is_empty() || text.contains('\0') {
        return Err(DomainError::InvalidOutputPath(text.into_owned()));
    }
    for component in path.components() {
        if matches!(component, Component::ParentDir) {
            return Err(DomainError::InvalidOutputPath(text.into_owned()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn computes_240hz_qhd_av1_recommended_bitrate() {
        let rec = recommended_bitrate_mbps(2560, 1440, 240, VideoCodec::Av1);
        assert!((70..=85).contains(&rec), "unexpected rec: {rec}");
    }

    #[test]
    fn estimates_recording_hours_from_free_disk() {
        let free_512gb = 512 * 1024 * 1024 * 1024_u64;
        let hours = estimate_recording_hours(free_512gb, 80, 320);
        assert!(hours > 14.0 && hours < 16.0, "unexpected hours: {hours}");
    }

    #[test]
    fn estimates_replay_ram_footprint() {
        let bytes = estimate_replay_ram_bytes(120, 80, 320);
        assert!(bytes > 1_200_000_000 && bytes < 1_210_000_000);
    }

    #[test]
    fn sanitizes_traversal_and_reserved_names() {
        assert_eq!(
            sanitize_filename_segment("../../Apex Legends!"),
            "Apex_Legends"
        );
        assert_eq!(sanitize_filename_segment("CON"), "Capture");
        assert_eq!(sanitize_filename_segment("   "), "Capture");
    }

    #[test]
    fn rejects_parent_traversal_output_dir() {
        assert!(validate_output_dir(&PathBuf::from("/tmp/../etc")).is_err());
        assert!(validate_output_dir(&PathBuf::from("/tmp/SmoothCap")).is_ok());
    }
}
