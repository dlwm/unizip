use super::{Response, archive_drag::DragSelection, issue};
use crate::model::Problem;
use std::{ffi::c_void, os::windows::ffi::OsStrExt, sync::OnceLock};
use tauri::{Emitter, WebviewWindow};
use tempfile::TempDir;

unsafe extern "C" {
    fn unizip_explorer_drag(hwnd: *mut c_void, session: *mut c_void) -> i32;
}

struct Staged {
    _directory: TempDir,
    paths: Vec<u16>,
}

struct Session {
    items: DragSelection,
    window: WebviewWindow,
    staged: OnceLock<Response<Staged>>,
}

impl Session {
    fn stage(&self) -> Response<Staged> {
        let directory = tempfile::Builder::new()
            .prefix("unizip-drag-")
            .tempdir()
            .map_err(Problem::from)?;
        self.items.extract(&self.window, &directory)?;
        let base = directory.path().join("items");
        let mut paths = Vec::new();
        for member in &self.items.roots {
            let path = crate::paths::join_archive(&base, member);
            std::fs::symlink_metadata(&path).map_err(Problem::from)?;
            paths.extend(path.as_os_str().encode_wide());
            paths.push(0);
        }
        paths.push(0);
        Ok(Staged {
            _directory: directory,
            paths,
        })
    }
}

#[tauri::command]
pub(super) async fn begin_archive_drag(
    window: WebviewWindow,
    items: DragSelection,
) -> Response<()> {
    items.root_kinds(&window)?;
    let session = Box::new(Session {
        window: window.clone(),
        items,
        staged: OnceLock::new(),
    });
    let (send, mut receive) = tauri::async_runtime::channel(1);
    let owner = window.clone();
    window
        .run_on_main_thread(move || {
            let result = owner
                .hwnd()
                .map(|hwnd| unsafe { unizip_explorer_drag(hwnd.0, Box::into_raw(session).cast()) });
            let _ = send.try_send(result);
        })
        .map_err(|_| issue("window", "无法开始系统拖动。"))?;
    match receive.recv().await {
        Some(Ok(0)) => Ok(()),
        Some(Ok(1)) => Err(issue("cancelled", "已取消拖出。")),
        Some(Ok(hr)) => Err(issue(
            "drag",
            format!("资源管理器拖出失败（0x{:08X}）。", hr as u32),
        )),
        _ => Err(issue("window", "拖动窗口已关闭。")),
    }
}

// The COM data object owns the session. The returned UTF-16 path list is valid until its final Release.
#[unsafe(no_mangle)]
unsafe extern "C" fn unizip_explorer_paths(
    context: *mut Session,
    length: *mut usize,
) -> *const u16 {
    let session = unsafe { &*context };
    let staged = session.staged.get_or_init(|| {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| session.stage()))
            .unwrap_or_else(|_| Err(issue("worker", "拖出任务异常退出。")));
        if let Err(error) = &result {
            let _ = session.window.emit("unizip-drag-error", &error.message);
        }
        result
    });
    match staged {
        Ok(files) => {
            unsafe { *length = files.paths.len() };
            files.paths.as_ptr()
        }
        Err(_) => std::ptr::null(),
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn unizip_explorer_release(context: *mut Session) {
    drop(unsafe { Box::from_raw(context) });
}
