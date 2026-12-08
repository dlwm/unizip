use super::{Response, archive_drag::DragSelection, issue};
use crate::model::Problem;
use std::{
    ffi::c_void,
    fs::File,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::OnceLock,
};
use tauri::{Emitter, WebviewWindow};
use tempfile::TempDir;

unsafe extern "C" {
    fn unizip_create_drag_directory(parent: *mut c_void, path: *const u16) -> u32;
    fn unizip_explorer_drag(hwnd: *mut c_void, session: *mut c_void) -> i32;
}

enum DragDirectory {
    System(TempDir),
    Custom { path: PathBuf, guard: Option<File> },
}

impl DragDirectory {
    fn new(parent: Option<&Path>) -> Response<Self> {
        let Some(parent) = parent else {
            let temp = tempfile::Builder::new()
                .prefix("unizip-drag-")
                .tempdir()
                .map_err(Problem::from)?;
            return Ok(Self::System(temp));
        };
        if !parent.is_absolute() {
            return Err(issue("options", "拖出暂存位置必须是绝对路径。"));
        }
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        let parent = std::fs::canonicalize(parent).map_err(staging_error)?;
        let mut open = File::options();
        open.access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
        let parent_handle = open.open(&parent).map_err(staging_error)?;
        let path = parent.join(format!("unizip-drag-{}", uuid::Uuid::new_v4()));
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let error =
            unsafe { unizip_create_drag_directory(parent_handle.as_raw_handle(), wide.as_ptr()) };
        if error != 0 {
            return Err(issue(
                "io",
                format!(
                    "无法创建受保护的拖出暂存目录。请选择自己的 NTFS 文件夹，或恢复系统默认。（Windows {error}）"
                ),
            ));
        }

        // Pin the new directory while Shell holds any references to its files.
        let guard = open
            .open(&path)
            .and_then(|guard| {
                let meta = guard.metadata()?;
                if !meta.is_dir() || crate::paths::is_redirected(&meta) {
                    return Err(std::io::Error::other("暂存目录已变化"));
                }
                Ok(guard)
            })
            .map_err(|error| {
                let _ = std::fs::remove_dir(&path);
                staging_error(error)
            })?;
        Ok(Self::Custom {
            path,
            guard: Some(guard),
        })
    }

    fn path(&self) -> &Path {
        match self {
            Self::System(temp) => temp.path(),
            Self::Custom { path, .. } => path,
        }
    }
}

impl Drop for DragDirectory {
    fn drop(&mut self) {
        if let Self::Custom { path, guard } = self {
            // Clear the contents while the directory is pinned. After unlocking, only
            // remove an empty directory, even if a different one now occupies its name.
            if let Ok(entries) = std::fs::read_dir(&*path) {
                for entry in entries.flatten() {
                    if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                        let _ = std::fs::remove_dir_all(entry.path());
                    } else {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }
            drop(guard.take());
            let _ = std::fs::remove_dir(path);
        }
    }
}

fn staging_error(error: std::io::Error) -> crate::model::WorkerError {
    issue(
        "io",
        format!("拖出暂存文件夹不可用：{error}。请在设置中更换位置或恢复系统默认。"),
    )
}

pub(super) fn validate_directory(parent: &Path) -> Response<()> {
    let stage = DragDirectory::new(Some(parent))?;
    let probe = stage.path().join("probe");
    File::create_new(&probe).map_err(Problem::from)?;
    if !crate::paths::mark_download(&probe)? {
        return Err(issue(
            "io",
            "这个位置无法保留文件来源标记。请选择自己的 NTFS 文件夹。",
        ));
    }
    Ok(())
}

struct Session {
    directory: DragDirectory,
    items: DragSelection,
    window: WebviewWindow,
    staged: OnceLock<Response<Vec<u16>>>,
}

impl Session {
    fn stage(&self) -> Response<Vec<u16>> {
        self.items.extract(&self.window, self.directory.path())?;
        let base = self.directory.path().join("items");
        let mut paths = Vec::new();
        for member in &self.items.roots {
            let path = crate::paths::join_archive(&base, member);
            std::fs::symlink_metadata(&path).map_err(Problem::from)?;
            paths.extend(dunce::simplified(&path).as_os_str().encode_wide());
            paths.push(0);
        }
        paths.push(0);
        Ok(paths)
    }
}

#[tauri::command]
pub(super) async fn begin_archive_drag(
    window: WebviewWindow,
    items: DragSelection,
    staging_parent: Option<PathBuf>,
) -> Response<()> {
    items.root_kinds(&window)?;
    let directory = DragDirectory::new(staging_parent.as_deref())?;
    crate::jobs::budget::check_drag_space(directory.path(), items.known_file_bytes())?;
    let session = Box::new(Session {
        directory,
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
        Ok(paths) => {
            unsafe { *length = paths.len() };
            paths.as_ptr()
        }
        Err(_) => std::ptr::null(),
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn unizip_explorer_release(context: *mut Session) {
    drop(unsafe { Box::from_raw(context) });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_a_custom_ntfs_folder_and_removes_only_its_own_files() {
        let parent = tempfile::tempdir().unwrap();
        let existing = parent.path().join("existing.txt");
        std::fs::write(&existing, "keep").unwrap();
        validate_directory(parent.path()).unwrap();
        let first = DragDirectory::new(Some(parent.path())).unwrap();
        let second = DragDirectory::new(Some(parent.path())).unwrap();
        assert_eq!(
            first.path().parent().unwrap(),
            std::fs::canonicalize(parent.path()).unwrap()
        );
        assert_ne!(first.path(), second.path());
        let path = first.path().to_owned();
        let file = path.join("payload.bin");
        std::fs::write(&file, b"data").unwrap();
        assert!(crate::paths::mark_download(&file).unwrap());
        assert!(
            std::fs::read_to_string(file.with_file_name("payload.bin:Zone.Identifier"))
                .unwrap()
                .contains("ZoneId=3")
        );
        drop(first);
        assert!(!path.exists());
        drop(second);
        assert_eq!(std::fs::read_dir(parent.path()).unwrap().count(), 1);
        assert_eq!(std::fs::read_to_string(existing).unwrap(), "keep");
        assert!(DragDirectory::new(Some(&parent.path().join("missing"))).is_err());
    }
}
