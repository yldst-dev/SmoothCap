use chrono::Local;
use smoothcap_domain::calculator::{sanitize_filename_segment, validate_output_dir};
use smoothcap_domain::{AppConfig, ContainerFormat, DomainError};
use std::fs;
use std::path::{Path, PathBuf};

pub fn config_file_path() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("SmoothCap").join("config.toml")
}

pub fn load_or_create_config(default_output_dir: PathBuf) -> AppConfig {
    let path = config_file_path();
    if let Ok(raw) = fs::read_to_string(&path)
        && let Ok(parsed) = toml::from_str::<AppConfig>(&raw)
        && validate_output_dir(&parsed.output_dir).is_ok()
    {
        return parsed;
    }
    AppConfig::default_for_dir(default_output_dir)
}

pub fn save_config(config: &AppConfig) -> Result<(), DomainError> {
    validate_output_dir(&config.output_dir)?;
    let path = config_file_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| DomainError::Engine(e.to_string()))?;
    }
    let serialized =
        toml::to_string_pretty(config).map_err(|e| DomainError::Engine(e.to_string()))?;
    let tmp_path = path.with_extension("toml.tmp");
    fs::write(&tmp_path, serialized).map_err(|e| DomainError::Engine(e.to_string()))?;
    fs::rename(&tmp_path, &path).map_err(|e| DomainError::Engine(e.to_string()))?;
    Ok(())
}

pub fn ensure_output_dir(dir: &Path) -> Result<(), DomainError> {
    validate_output_dir(dir)?;
    fs::create_dir_all(dir).map_err(|e| DomainError::InvalidOutputPath(e.to_string()))?;
    Ok(())
}

pub fn build_media_output_path(
    output_dir: &Path,
    prefix: &str,
    game_name: &str,
    ext: &str,
) -> Result<PathBuf, DomainError> {
    ensure_output_dir(output_dir)?;
    let safe_prefix = sanitize_filename_segment(prefix);
    let safe_game = sanitize_filename_segment(game_name);
    let stamp = Local::now().format("%Y-%m-%d_%H-%M-%S_%3f");
    let filename = format!("{safe_prefix}_{safe_game}_{stamp}.{ext}");
    Ok(output_dir.join(filename))
}

pub fn container_extension(format: ContainerFormat) -> &'static str {
    match format {
        ContainerFormat::FragmentedMp4 => "mp4",
        ContainerFormat::Matroska => "mkv",
    }
}
