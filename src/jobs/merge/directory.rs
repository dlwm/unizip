// Publication is relative to an opened destination directory on Unix. On
// Windows, directory handles prohibit rename/delete while their paths are used.
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io,
    path::Path,
};

#[cfg(unix)]
use std::{
    ffi::CString,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
};
#[cfg(windows)]
use std::{fs, os::windows::fs::OpenOptionsExt, path::PathBuf};

pub(super) enum Entry {
    Directory,
    File(String),
    Other,
}

pub(super) struct Directory {
    file: File,
    #[cfg(windows)]
    path: PathBuf,
}

impl Directory {
    pub(super) fn root(path: &Path) -> io::Result<(Self, Vec<Self>)> {
        #[cfg(unix)]
        {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(path)?;
            Ok((Self { file }, Vec::new()))
        }
        #[cfg(windows)]
        {
            let mut ancestors = path
                .ancestors()
                .skip(1)
                .filter(|item| item.has_root())
                .collect::<Vec<_>>();
            ancestors.reverse();
            let anchors = ancestors
                .into_iter()
                .map(Self::open)
                .collect::<io::Result<_>>()?;
            Ok((Self::open(path)?, anchors))
        }
    }

    #[cfg(windows)]
    fn open(path: &Path) -> io::Result<Self> {
        use windows_sys::Win32::Storage::FileSystem as win;
        let file = OpenOptions::new()
            .access_mode(win::FILE_READ_ATTRIBUTES)
            .share_mode(win::FILE_SHARE_READ | win::FILE_SHARE_WRITE)
            .custom_flags(win::FILE_FLAG_BACKUP_SEMANTICS | win::FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_dir() || crate::paths::is_redirected(&metadata) {
            return Err(io::Error::other("目标目录包含链接、重解析点或非目录条目。"));
        }
        Ok(Self {
            file,
            path: path.to_owned(),
        })
    }

    pub(super) fn child(&self, name: &OsStr) -> io::Result<Self> {
        #[cfg(unix)]
        {
            let name = CString::new(name.as_bytes())?;
            let fd = unsafe {
                libc::openat(
                    self.file.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let file = unsafe { File::from_raw_fd(fd) };
            if file.metadata()?.dev() != self.file.metadata()?.dev() {
                return Err(io::Error::other("目标子目录跨越了文件系统。"));
            }
            Ok(Self { file })
        }
        #[cfg(windows)]
        {
            Self::open(&self.path.join(name))
        }
    }

    pub(super) fn entry(
        &self,
        name: &OsStr,
        skip_existing: bool,
    ) -> crate::model::Result<Option<Entry>> {
        #[cfg(unix)]
        {
            let _ = skip_existing;
            let name = CString::new(name.as_bytes())
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
            let mut meta = std::mem::MaybeUninit::<libc::stat>::uninit();
            if unsafe {
                libc::fstatat(
                    self.file.as_raw_fd(),
                    name.as_ptr(),
                    meta.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            } != 0
            {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::NotFound {
                    return Ok(None);
                }
                return Err(error.into());
            }
            let meta = unsafe { meta.assume_init() };
            Ok(Some(match meta.st_mode & libc::S_IFMT {
                libc::S_IFDIR => Entry::Directory,
                libc::S_IFREG if meta.st_nlink == 1 => {
                    Entry::File(format!("{}:{}", meta.st_dev as u64, meta.st_ino))
                }
                _ => Entry::Other,
            }))
        }
        #[cfg(windows)]
        {
            let path = self.path.join(name);
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error.into()),
            };
            if crate::paths::is_redirected(&meta) {
                return Ok(Some(Entry::Other));
            }
            Ok(Some(if meta.is_dir() {
                Entry::Directory
            } else if meta.is_file() && !skip_existing {
                use windows_sys::Win32::Storage::FileSystem as win;
                let file = OpenOptions::new()
                    .access_mode(win::FILE_READ_ATTRIBUTES)
                    .share_mode(
                        win::FILE_SHARE_READ | win::FILE_SHARE_WRITE | win::FILE_SHARE_DELETE,
                    )
                    .custom_flags(win::FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(&path)?;
                let info = crate::paths::file_information(&file)?;
                if info.nNumberOfLinks > 1
                    || info.dwFileAttributes
                        & (win::FILE_ATTRIBUTE_DIRECTORY
                            | win::FILE_ATTRIBUTE_REPARSE_POINT
                            | win::FILE_ATTRIBUTE_DEVICE)
                        != 0
                {
                    Entry::Other
                } else {
                    Entry::File(crate::zip_scan::windows_identity(&info))
                }
            } else {
                Entry::Other
            }))
        }
    }

    pub(super) fn publish(&self, source: &Path, name: &OsStr, overwrite: bool) -> io::Result<()> {
        #[cfg(target_os = "macos")]
        {
            let from = CString::new(source.as_os_str().as_bytes())?;
            let name = CString::new(name.as_bytes())?;
            let flags = if overwrite { 0 } else { libc::RENAME_EXCL };
            if unsafe {
                libc::renameatx_np(
                    libc::AT_FDCWD,
                    from.as_ptr(),
                    self.file.as_raw_fd(),
                    name.as_ptr(),
                    flags,
                )
            } == 0
            {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        }
        #[cfg(target_os = "linux")]
        {
            use rustix::fs::{CWD, RenameFlags, renameat, renameat_with};
            if overwrite {
                renameat(CWD, source, &self.file, name).map_err(Into::into)
            } else {
                renameat_with(CWD, source, &self.file, name, RenameFlags::NOREPLACE)
                    .map_err(Into::into)
            }
        }
        #[cfg(windows)]
        {
            let _anchor = &self.file;
            let to = self.path.join(name);
            if overwrite {
                fs::rename(source, to)
            } else {
                crate::paths::publish(source, &to)
            }
        }
    }
}
