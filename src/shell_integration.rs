#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod unix;

#[cfg(windows)]
mod windows;

#[cfg(all(target_os = "macos", feature = "desktop"))]
pub use macos::{keep_existing, refresh, set, status};

#[cfg(all(target_os = "linux", feature = "desktop"))]
pub use unix::{set, status};
#[cfg(windows)]
pub use windows::installer_command;
#[cfg(all(windows, feature = "desktop"))]
pub use windows::{open_menu_certificate, set, status};

#[derive(serde::Serialize)]
pub struct Status {
    pub decided: bool,
    pub enabled: bool,
    #[cfg(any(windows, target_os = "macos"))]
    pub partial: bool,
    #[cfg(windows)]
    pub classic_only: bool,
    #[cfg(windows)]
    pub has_menu_certificate: bool,
    #[cfg(windows)]
    pub default_formats: usize,
    #[cfg(windows)]
    pub supported_formats: usize,
    pub platform: &'static str,
}

#[cfg(unix)]
fn managed_text(path: &std::path::Path) -> std::io::Result<Option<String>> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !meta.is_file() || meta.len() > 16_384 {
        return Ok(None);
    }
    std::fs::read_to_string(path).map(Some)
}
