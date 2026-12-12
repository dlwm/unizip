use crate::{localization, windows_taskbar};
use std::cell::RefCell;
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::EM_LIMITTEXT, Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, w},
};
use zeroize::Zeroizing;

const DIALOG: usize = 460;
const HEADING: i32 = 461;
const ARCHIVE: i32 = 462;
const SOURCE: i32 = 463;
const CHOICES: i32 = 464;
const PASSWORD: i32 = 465;
const PASSWORD_LABEL: i32 = 466;

type Answer = (usize, Zeroizing<String>);

struct Prompt<'a> {
    heading: &'a str,
    detail: &'a str,
    choices: &'a [String],
    answer: RefCell<Option<Answer>>,
}

pub(super) fn prompt(
    owner: HWND,
    heading: &str,
    detail: &str,
    choices: &[String],
) -> Option<Answer> {
    let module = unsafe { GetModuleHandleW(PCWSTR::null()).ok()? };
    let prompt = Prompt {
        heading,
        detail,
        choices,
        answer: RefCell::new(None),
    };
    // DialogBoxParamW calls the dialog procedure synchronously while prompt lives.
    unsafe {
        DialogBoxParamW(
            Some(HINSTANCE(module.0)),
            PCWSTR(DIALOG as *const u16),
            Some(owner),
            Some(handle_dialog),
            LPARAM((&raw const prompt) as isize),
        );
    }
    prompt.answer.into_inner()
}

unsafe extern "system" fn handle_dialog(
    window: HWND,
    message: u32,
    parameter: WPARAM,
    data: LPARAM,
) -> isize {
    unsafe {
        if message == WM_INITDIALOG {
            let prompt = &*(data.0 as *const Prompt<'_>);
            SetWindowLongPtrW(window, GWLP_USERDATA, data.0);
            windows_taskbar::set_window_icons(window);
            for (id, text) in [
                (HEADING, prompt.heading),
                (ARCHIVE, prompt.detail),
                (SOURCE, localization::text("密码来源")),
                (PASSWORD_LABEL, localization::text("压缩包密码")),
                (IDOK.0, localization::text("解压")),
                (IDCANCEL.0, localization::text("取消")),
            ] {
                let _ = SetDlgItemTextW(window, id, &HSTRING::from(text));
            }
            for choice in prompt.choices {
                let text = HSTRING::from(choice);
                SendDlgItemMessageW(
                    window,
                    CHOICES,
                    CB_ADDSTRING,
                    WPARAM(0),
                    LPARAM(text.as_ptr() as isize),
                );
            }
            SendDlgItemMessageW(window, CHOICES, CB_SETCURSEL, WPARAM(0), LPARAM(0));
            SendDlgItemMessageW(window, PASSWORD, EM_LIMITTEXT, WPARAM(1024), LPARAM(0));
            if let Ok(combo) = GetDlgItem(Some(window), CHOICES) {
                let _ = EnableWindow(combo, prompt.choices.len() > 1);
            }
            return 1;
        }

        if message == WM_CLOSE {
            let _ = EndDialog(window, IDCANCEL.0 as isize);
            return 1;
        }
        if message != WM_COMMAND {
            return 0;
        }
        let control = (parameter.0 & 0xffff) as i32;
        let command = (parameter.0 >> 16) as u32;
        if control == IDCANCEL.0 {
            let _ = EndDialog(window, IDCANCEL.0 as isize);
            return 1;
        }
        let selected = SendDlgItemMessageW(window, CHOICES, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
        if control == CHOICES && command == CBN_SELCHANGE {
            if let Ok(field) = GetDlgItem(Some(window), PASSWORD) {
                let _ = EnableWindow(field, selected == 0);
                if selected != 0 {
                    let _ = SetWindowTextW(field, w!(""));
                }
            }
        } else if control == IDOK.0 {
            let pointer = GetWindowLongPtrW(window, GWLP_USERDATA) as *const Prompt<'_>;
            if let (Some(prompt), Ok(index)) = (pointer.as_ref(), usize::try_from(selected)) {
                let mut buffer = Zeroizing::new([0u16; 1025]);
                let length = GetDlgItemTextW(window, PASSWORD, &mut *buffer) as usize;
                if let Ok(secret) = String::from_utf16(&buffer[..length]) {
                    *prompt.answer.borrow_mut() = Some((index, Zeroizing::new(secret)));
                }
                let _ = SetDlgItemTextW(window, PASSWORD, w!(""));
            }
            let _ = EndDialog(window, IDOK.0 as isize);
        } else {
            return 0;
        }
        1
    }
}
