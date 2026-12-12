#![cfg_attr(
    all(windows, not(debug_assertions), feature = "desktop"),
    windows_subsystem = "windows"
)]

mod codec;
mod confinement;
#[cfg(any(target_os = "macos", all(windows, feature = "desktop")))]
mod finder_extract;
mod jobs;
mod model;
mod paths;
mod seven;
mod volumes;
mod zip_scan;

#[cfg(any(feature = "desktop", test))]
mod reports;

#[cfg(feature = "desktop")]
mod desktop;
#[cfg(any(feature = "desktop", windows, all(test, target_os = "macos")))]
mod localization;
#[cfg(feature = "desktop")]
mod vault;
#[cfg(all(windows, feature = "desktop"))]
mod windows_taskbar;

#[cfg(any(feature = "desktop", windows, test))]
mod shell_integration;

fn main() {
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--shell-integration")) {
        let result = std::env::args()
            .nth(2)
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))
            .and_then(|action| shell_integration::installer_command(&action));
        if let Err(error) = result {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--worker")) {
        jobs::worker();
        return;
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--cli")) {
        jobs::cli();
        return;
    }
    #[cfg(all(windows, feature = "desktop"))]
    windows_taskbar::register_process();
    #[cfg(any(target_os = "macos", all(windows, feature = "desktop")))]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--extract-here")) {
        finder_extract::run(std::env::args_os().skip(2));
        return;
    }
    #[cfg(feature = "desktop")]
    desktop::run();
    #[cfg(not(feature = "desktop"))]
    jobs::cli();
}
