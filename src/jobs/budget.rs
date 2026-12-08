use crate::model::{MAX_OUTPUT, Problem, Result};
use std::{
    fs::File,
    io::{self, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
    sync::atomic::{AtomicU64, Ordering},
};

const DISK_RESERVE: u64 = 256 * 1024 * 1024;
const MAX_STAGED: u64 = 2 * MAX_OUTPUT;
const DISK_CHECK_INTERVAL: u64 = 16 * 1024 * 1024;

struct Staging {
    bytes: AtomicU64,
    directory: Option<PathBuf>,
}

static STAGING: OnceLock<Staging> = OnceLock::new();
static DATA_LIMIT: OnceLock<u64> = OnceLock::new();

pub(super) fn start_staging(data_limit: u64, directory: Option<PathBuf>) {
    let _ = DATA_LIMIT.set(data_limit.min(MAX_OUTPUT));
    let _ = STAGING.set(Staging {
        bytes: AtomicU64::new(0),
        directory,
    });
}

pub(super) fn check_data(total: u64) -> Result<()> {
    if total > *DATA_LIMIT.get().unwrap_or(&MAX_OUTPUT) {
        return Err(Problem::new("batch_limit", "批量任务的剩余数据预算不足。"));
    }
    Ok(())
}

pub(super) fn check_disk(path: &Path) -> Result<()> {
    if available_bytes(path)? < DISK_RESERVE {
        return Err(Problem::new(
            "disk_space",
            "目标磁盘剩余空间不足（需保留 256 MiB）。请选择其他文件夹或释放空间。",
        ));
    }
    Ok(())
}

#[cfg(any(windows, test))]
pub(crate) fn check_drag_space(path: &Path, known_bytes: u64) -> Result<()> {
    drag_space(available_bytes(path)?, known_bytes)
}

#[cfg(any(windows, test))]
fn drag_space(available: u64, known_bytes: u64) -> Result<()> {
    if available < DISK_RESERVE || available - DISK_RESERVE < known_bytes {
        let mib = 1024 * 1024;
        return Err(Problem::new(
            "disk_space",
            format!(
                "拖出暂存位置可用 {} MiB，所选文件至少需要 {} MiB，另需预留 256 MiB。可使用「解压到…」，或在设置中更换暂存文件夹。",
                available / mib,
                known_bytes.div_ceil(mib)
            ),
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn available_bytes(path: &Path) -> io::Result<u64> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    let name = CString::new(path.as_os_str().as_bytes())?;
    let mut data = MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(name.as_ptr(), data.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let data = unsafe { data.assume_init() };
    Ok((data.f_bavail as u64).saturating_mul(data.f_frsize as u64))
}

#[cfg(windows)]
fn available_bytes(path: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0;
    let success = unsafe {
        GetDiskFreeSpaceExW(
            name.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if success == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(available)
}

#[derive(Debug)]
pub(crate) struct StagingLimit;

impl std::fmt::Display for StagingLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("暂存写入超过 256 GiB。")
    }
}

impl std::error::Error for StagingLimit {}

fn charge(bytes: u64) -> io::Result<()> {
    let Some(staging) = STAGING.get() else {
        return Ok(());
    };
    let previous = staging
        .bytes
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
            used.checked_add(bytes).filter(|&total| total <= MAX_STAGED)
        })
        .map_err(|_| io::Error::other(StagingLimit))?;
    if previous / DISK_CHECK_INTERVAL != (previous + bytes) / DISK_CHECK_INTERVAL
        && let Some(directory) = &staging.directory
        && available_bytes(directory)?.saturating_sub(bytes) < DISK_RESERVE
    {
        return Err(io::ErrorKind::StorageFull.into());
    }
    Ok(())
}

pub(crate) struct Output {
    file: File,
    len: u64,
    position: u64,
    error: Option<Problem>,
}

impl Output {
    pub(crate) fn new(path: &Path) -> io::Result<Self> {
        Ok(Self {
            file: crate::paths::new_file(path)?,
            len: 0,
            position: 0,
            error: None,
        })
    }

    pub(crate) fn set_modified(&self, time: std::time::SystemTime) -> io::Result<()> {
        self.file.set_modified(time)
    }

    pub(crate) fn sync_all(&self) -> io::Result<()> {
        self.file.sync_all()
    }

    pub(crate) fn set_len(&mut self, len: u64) -> io::Result<()> {
        self.reserve_through(len)?;
        self.file.set_len(len)?;
        Ok(())
    }

    pub(crate) fn error(&self) -> Option<Problem> {
        self.error.clone()
    }

    fn reserve_through(&mut self, end: u64) -> io::Result<()> {
        if end > self.len {
            if let Err(error) = charge(end - self.len) {
                self.error = Some(match error.kind() {
                    io::ErrorKind::StorageFull => {
                        Problem::new("disk_space", "目标磁盘剩余空间不足。")
                    }
                    _ if error
                        .get_ref()
                        .is_some_and(|cause| cause.is::<StagingLimit>()) =>
                    {
                        Problem::new("limit", error.to_string())
                    }
                    _ => Problem::new("io", error.to_string()),
                });
                return Err(error);
            }
            self.len = end;
        }
        Ok(())
    }
}

impl Write for Output {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.reserve_through(self.position.saturating_add(data.len() as u64))?;
        let written = self.file.write(data)?;
        self.position += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Seek for Output {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.position = self.file.seek(position)?;
        Ok(self.position)
    }
}

#[cfg(test)]
mod drag_tests {
    use super::*;

    #[test]
    fn drag_keeps_the_reserve_and_checks_known_sizes_without_overflow() {
        assert!(drag_space(DISK_RESERVE + 10, 10).is_ok());
        assert!(drag_space(DISK_RESERVE + 9, 10).is_err());
        assert!(drag_space(DISK_RESERVE - 1, 0).is_err());
        assert!(drag_space(u64::MAX, u64::MAX).is_err());
        assert!(
            check_drag_space(std::path::Path::new("not-an-existing-directory/child"), 0).is_err()
        );
    }
}
