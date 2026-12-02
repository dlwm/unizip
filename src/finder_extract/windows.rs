use super::{Activity, Cancellation, PathBuf, Result, extract};
use std::{sync::mpsc, time::Duration};
use windows::{
    Win32::{
        System::Com::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, w},
};

pub(super) fn run(paths: Vec<PathBuf>) -> Result<()> {
    let cancellation = Cancellation::default();
    let worker_cancel = cancellation.clone();
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        extract(
            paths,
            worker_cancel,
            |event| {
                let _ = tx.send(event);
            },
            |_, _| None,
        )
    });
    // All COM calls stay in this apartment. The decoder stays in its confined worker.
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let panel: Option<IProgressDialog> =
            CoCreateInstance(&CLSID_ProgressDialog, None, CLSCTX_INPROC_SERVER).ok();
        if let Some(panel) = &panel {
            let _ = panel.SetTitle(w!("UniZip · 解压到当前文件夹"));
            let _ = panel.StartProgressDialog(None, None, PROGDLG_MARQUEEPROGRESS, None);
        }
        loop {
            if panel
                .as_ref()
                .is_some_and(|p| p.HasUserCancelled().as_bool())
            {
                cancellation.cancel();
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(event) => {
                    if let Some(panel) = &panel {
                        let (line, text) = match event {
                            Activity::Started {
                                name,
                                position,
                                total,
                            } => (1, format!("{position}/{total} · {name}")),
                            Activity::Progress(p) => {
                                (2, format!("{} 个文件 · {} MiB", p.files, p.bytes >> 20))
                            }
                        };
                        let _ = panel.SetLine(line, &HSTRING::from(text), false, None);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        if let Some(panel) = panel {
            let _ = panel.StopProgressDialog();
        }
        if initialized {
            CoUninitialize();
        }
        let result = worker.join().unwrap_or_else(|_| {
            Err(crate::model::Problem::new("worker", "解压进程提前退出。").into())
        });
        if let Err(error) = &result {
            let text = format!("{}\n可通过「解压到…」输入密码或调整选项。", error.message);
            MessageBoxW(
                None,
                &HSTRING::from(text),
                w!("UniZip"),
                MB_OK | MB_ICONWARNING,
            );
        }
        result
    }
}
