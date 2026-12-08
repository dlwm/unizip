use super::{Response, archive_drag::DragSelection, issue};
use crate::{model::Problem, paths};
use std::{
    collections::HashSet,
    ffi::{CStr, CString, c_char, c_void},
    os::unix::ffi::OsStrExt,
    path::Path,
    sync::Mutex,
};
use tauri::{Emitter, WebviewWindow};
use tempfile::TempDir;

unsafe extern "C" {
    fn unizip_begin_drag(view: *mut c_void, context: *mut c_void, items: *const c_char) -> bool;
}

struct Session {
    items: DragSelection,
    window: WebviewWindow,
    // Finder can request multiple promises for one gesture. Decode only once.
    staging: Mutex<PromiseFiles>,
}

#[derive(Default)]
struct PromiseFiles {
    directory: Option<Response<TempDir>>,
    finished: HashSet<usize>,
}

impl Session {
    fn write(&self, index: usize, destination: &Path) -> Response<()> {
        let member = self
            .items
            .roots
            .get(index)
            .ok_or_else(|| issue("options", "拖出项目无效。"))?;
        let parent = destination
            .parent()
            .ok_or_else(|| issue("options", "拖出位置无效。"))?;
        let mut staging = self
            .staging
            .lock()
            .map_err(|_| issue("worker", "拖出任务已中断。"))?;
        if staging.finished.contains(&index) {
            return Err(issue("changed", "此拖出请求已完成。"));
        }
        let directory = staging
            .directory
            .get_or_insert_with(|| {
                let stage = tempfile::Builder::new()
                    .prefix(".unizip-drag-")
                    .tempdir_in(parent)
                    .map_err(Problem::from)?;
                self.items.extract(&self.window, stage.path())?;
                Ok(stage)
            })
            .as_ref();
        let result = match directory {
            Ok(dir) => {
                paths::publish(&dir.path().join("items").join(member), destination).map_err(|err| {
                    if err.kind() == std::io::ErrorKind::AlreadyExists {
                        issue("exists", "目标位置已有同名项目。")
                    } else {
                        Problem::from(err).into()
                    }
                })
            }
            Err(error) => Err(error.clone()),
        };
        staging.finished.insert(index);
        if staging.finished.len() == self.items.roots.len() {
            staging.directory.take();
        }
        result
    }
}

#[tauri::command]
pub(super) async fn begin_archive_drag(
    window: WebviewWindow,
    items: DragSelection,
) -> Response<()> {
    let kinds = items.root_kinds(&window)?;
    let names: Vec<_> = items.roots.iter().zip(kinds).map(|(root, directory)| {
        serde_json::json!({"name": Path::new(root).file_name().unwrap().to_str(), "directory": directory})
    }).collect();
    let names = CString::new(serde_json::to_vec(&names).unwrap()).unwrap();
    let session = Box::new(Session {
        items,
        window: window.clone(),
        staging: Mutex::default(),
    });
    let (sender, mut started) = tauri::async_runtime::channel(1);
    window
        .with_webview(move |webview| {
            let ok = unsafe {
                unizip_begin_drag(
                    webview.inner().cast(),
                    Box::into_raw(session).cast(),
                    names.as_ptr(),
                )
            };
            let _ = sender.try_send(ok);
        })
        .map_err(|_| issue("window", "无法开始拖出。"))?;
    if started.recv().await != Some(true) {
        return Err(issue("cancelled", "已取消拖出。"));
    }
    Ok(())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn unizip_write_promise(
    context: *mut Session,
    index: usize,
    destination: *const c_char,
) -> *mut c_char {
    let session = unsafe { &*context };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let dest = unsafe { CStr::from_ptr(destination) };
        session.write(
            index,
            Path::new(std::ffi::OsStr::from_bytes(dest.to_bytes())),
        )
    }))
    .unwrap_or_else(|_| Err(issue("worker", "拖出任务异常退出。")));
    match result {
        Ok(()) => std::ptr::null_mut(),
        Err(error) => {
            let _ = session.window.emit("unizip-drag-error", &error.message);
            CString::new(error.message.replace('\0', ""))
                .unwrap()
                .into_raw()
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn unizip_release_drag(context: *mut Session) {
    drop(unsafe { Box::from_raw(context) });
}

#[unsafe(no_mangle)]
unsafe extern "C" fn unizip_free_drag_error(error: *mut c_char) {
    drop(unsafe { CString::from_raw(error) });
}
