use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Shell::SetCurrentProcessExplicitAppUserModelID,
            WindowsAndMessaging::{
                GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED, LoadImageW,
                SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SendMessageW, WM_SETICON,
            },
        },
    },
    core::{PCWSTR, w},
};

pub fn register_process() {
    // Tauri's NSIS and MSI shortcuts use the bundle identifier.
    if let Err(error) = unsafe { SetCurrentProcessExplicitAppUserModelID(w!("app.unizip.desktop")) }
    {
        eprintln!("Failed to set the Windows taskbar app ID: {error}");
    }
}

pub fn set_window_icons(window: HWND) {
    use tauri::utils::platform::WINDOWS_APP_ICON_RESOURCE_ID;

    // LR_SHARED keeps each resource valid for the lifetime of the window.
    unsafe {
        let Ok(module) = GetModuleHandleW(PCWSTR::null()) else {
            return;
        };
        for (kind, width, height) in [
            (ICON_SMALL, SM_CXSMICON, SM_CYSMICON),
            (ICON_BIG, SM_CXICON, SM_CYICON),
        ] {
            if let Ok(icon) = LoadImageW(
                Some(HINSTANCE(module.0)),
                PCWSTR(WINDOWS_APP_ICON_RESOURCE_ID as usize as *const u16),
                IMAGE_ICON,
                GetSystemMetrics(width),
                GetSystemMetrics(height),
                LR_SHARED,
            ) {
                SendMessageW(
                    window,
                    WM_SETICON,
                    Some(WPARAM(kind as usize)),
                    Some(LPARAM(icon.0 as isize)),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::{
            Shell::GetCurrentProcessExplicitAppUserModelID,
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WM_GETICON, WS_CAPTION,
            },
        },
    };

    #[test]
    fn hidden_window_has_small_and_large_icons_and_the_shortcut_app_id() {
        register_process();
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        unsafe {
            let id = GetCurrentProcessExplicitAppUserModelID().unwrap();
            let actual = id.to_string();
            CoTaskMemFree(Some(id.as_ptr().cast()));
            assert_eq!(actual.unwrap(), config["identifier"].as_str().unwrap());

            let window = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("UniZip icon test"),
                WS_CAPTION,
                0,
                0,
                100,
                100,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            set_window_icons(window);
            let get_icon =
                |kind| SendMessageW(window, WM_GETICON, Some(WPARAM(kind as usize)), None);
            let small = get_icon(ICON_SMALL);
            let large = get_icon(ICON_BIG);
            DestroyWindow(window).unwrap();
            assert_ne!(small.0, 0, "small title-bar icon is missing");
            assert_ne!(large.0, 0, "large taskbar icon is missing");
        }
    }
}
