use super::{Response, issue};
use crate::{
    jobs::Request,
    model::{Kind, Outcome, Problem},
    paths,
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::TempDir;

const DIRECTORY: &str = "opened-entries";
const PREFIX: &str = "unizip-entry-";
const RETAIN: Duration = Duration::from_secs(24 * 60 * 60);

pub(super) fn prune(cache: &Path) {
    let root = cache.join(DIRECTORY);
    if !fs::symlink_metadata(&root).is_ok_and(|meta| meta.is_dir() && !paths::is_redirected(&meta))
    {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_str().is_some_and(|name| name.starts_with(PREFIX)) {
            continue;
        }
        let path = entry.path();
        if fs::symlink_metadata(&path).is_ok_and(|meta| {
            meta.is_dir()
                && !paths::is_redirected(&meta)
                && meta
                    .modified()
                    .is_ok_and(|modified| modified.elapsed().is_ok_and(|age| age >= RETAIN))
        }) {
            let _ = fs::remove_dir_all(path);
        }
    }
}

pub(super) struct Pending {
    folder: TempDir,
    file: PathBuf,
}

pub(super) fn prepare(request: Request, cache: &Path) -> Response<(Request, Pending)> {
    let Request::OpenEntry {
        source,
        encoding,
        entry,
        embedded,
    } = request
    else {
        return Err(issue("options", "请选择要打开的归档文件。"));
    };
    if entry.kind != Kind::File {
        return Err(issue("options", "请选择一个普通文件。"));
    }
    let member = paths::archive_path(&entry.path)?;
    let name = member.rsplit('/').next().unwrap_or(&member).to_owned();
    let root = cache.join(DIRECTORY);
    fs::create_dir_all(&root).map_err(Problem::from)?;
    let meta = fs::symlink_metadata(&root).map_err(Problem::from)?;
    if !meta.is_dir() || paths::is_redirected(&meta) {
        return Err(issue("unsafe_path", "打开归档条目的临时目录无效。"));
    }
    prune(cache);
    let folder = tempfile::Builder::new()
        .prefix(PREFIX)
        .tempdir_in(root)
        .map_err(Problem::from)?;
    let parent = folder.path().canonicalize().map_err(Problem::from)?;
    let file = parent.join(&name);
    Ok((
        Request::SaveEntry {
            source,
            encoding,
            entry,
            parent,
            name,
            embedded,
            max_bytes: None,
        },
        Pending { folder, file },
    ))
}

impl Pending {
    pub(super) fn finish(
        self,
        mut outcome: Outcome,
        open: impl FnOnce(&Path) -> Response<()>,
    ) -> Response<Outcome> {
        let Outcome::Processed {
            path,
            source_mark_unavailable: false,
            ..
        } = &mut outcome
        else {
            return Err(issue("open", "暂存文件未保留下载来源标记，请先另存文件。"));
        };
        if path.as_deref() != Some(self.file.as_path()) {
            return Err(issue("protocol", "暂存文件的位置无效。"));
        }
        paths::open_regular(&self.file)?;
        open(&self.file)?;
        // Viewers may reuse a running process and open the path after this call returns.
        // Keep the temporary copy across UniZip exits, and prune it on a later start.
        let _ = self.folder.keep();
        *path = None;
        Ok(outcome)
    }
}

#[cfg(windows)]
pub(super) fn open_with_system(file: &Path) -> Response<()> {
    use windows::{
        Win32::{
            System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            UI::{
                Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
                WindowsAndMessaging::SW_SHOWNORMAL,
            },
        },
        core::{HSTRING, PCWSTR, w},
    };

    let parent = file.parent().unwrap_or(file);
    let file = HSTRING::from(dunce::simplified(file).as_os_str());
    let directory = HSTRING::from(dunce::simplified(parent).as_os_str());
    let mut execute = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        lpDirectory: PCWSTR(directory.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    let result = unsafe {
        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = ShellExecuteExW(&mut execute);
        if initialized {
            CoUninitialize();
        }
        result
    };
    result.map_err(|error| issue("open", format!("系统无法打开此文件。{error}")))
}

#[cfg(target_os = "macos")]
pub(super) fn open_with_system(file: &Path) -> Response<()> {
    let status = std::process::Command::new("/usr/bin/open")
        .arg("--")
        .arg(file)
        .status()
        .map_err(Problem::from)?;
    if status.success() {
        Ok(())
    } else {
        Err(issue("open", "系统无法打开此文件。请检查默认应用。"))
    }
}

#[cfg(target_os = "linux")]
pub(super) fn open_with_system(file: &Path) -> Response<()> {
    let mut child = std::process::Command::new("/usr/bin/xdg-open")
        .arg(file)
        .spawn()
        .map_err(Problem::from)?;
    for _ in 0..6 {
        if let Some(status) = child.try_wait().map_err(Problem::from)? {
            return if status.success() {
                Ok(())
            } else {
                Err(issue("open", "系统无法打开此文件。请检查默认应用。"))
            };
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    // Some desktop handlers keep this helper alive while the viewer is open.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Encoding, Entry};

    fn request(kind: Kind, path: &str) -> Request {
        Request::OpenEntry {
            source: "input.zip".into(),
            encoding: Encoding::Auto,
            entry: Entry {
                id: 0,
                path: path.into(),
                kind,
                size: Some(3),
                modified: None,
                encrypted: false,
                blocked: None,
            },
            embedded: None,
        }
    }

    fn processed(path: PathBuf, source_mark_unavailable: bool) -> Outcome {
        Outcome::Processed {
            files: 1,
            bytes: 3,
            skipped: 0,
            path: Some(path),
            archive_bytes: None,
            source_mark_unavailable,
        }
    }

    #[test]
    fn opens_only_the_expected_file_and_keeps_it_for_the_viewer() {
        let cache = tempfile::tempdir().unwrap();
        let (save, pending) =
            prepare(request(Kind::File, "folder/picture.png"), cache.path()).unwrap();
        let path = pending.file.clone();
        assert!(matches!(save, Request::SaveEntry { name, .. } if name == "picture.png"));
        fs::write(&path, b"abc").unwrap();
        let result = pending
            .finish(processed(path.clone(), false), |file| {
                assert_eq!(file, path);
                assert_eq!(fs::read(file).unwrap(), b"abc");
                Ok(())
            })
            .unwrap();
        assert!(matches!(result, Outcome::Processed { path: None, .. }));
        assert!(path.exists());
    }

    #[test]
    fn refuses_to_open_invalid_or_unmarked_output_and_cleans_up() {
        let cache = tempfile::tempdir().unwrap();
        for request in [
            request(Kind::Directory, "folder"),
            request(Kind::File, "../escape.exe"),
        ] {
            assert!(prepare(request, cache.path()).is_err());
        }
        for (actual, unmarked) in [(Some("elsewhere.exe"), false), (None, true)] {
            let (_, pending) = prepare(request(Kind::File, "example.exe"), cache.path()).unwrap();
            let path = pending.file.clone();
            fs::write(&path, b"abc").unwrap();
            let output = actual.map_or_else(|| path.clone(), PathBuf::from);
            assert!(
                pending
                    .finish(processed(output, unmarked), |_| {
                        panic!("Unverified output must not reach the system opener")
                    })
                    .is_err()
            );
            assert!(!path.exists());
        }
        let (_, pending) = prepare(request(Kind::File, "example.exe"), cache.path()).unwrap();
        let path = pending.file.clone();
        fs::write(&path, b"abc").unwrap();
        assert!(
            pending
                .finish(processed(path.clone(), false), |_| Err(issue(
                    "open", "test"
                )))
                .is_err()
        );
        assert!(!path.exists());
    }
}
