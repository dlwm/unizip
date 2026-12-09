use crate::model::{Result, Task};
#[cfg(unix)]
use crate::{codec::engine_path, model::Problem, seven};
#[cfg(unix)]
use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(unix)]
struct ReadAccess {
    path: PathBuf,
    directory: bool,
    executable: bool,
}

#[cfg(unix)]
fn allowed(task: &Task) -> Result<(Vec<ReadAccess>, Option<PathBuf>)> {
    let mut read = Vec::new();
    let (archive, sources, stage) = match task {
        Task::Create { sources, stage, .. } => (None, sources.as_slice(), Some(stage)),
        Task::Revise {
            source,
            edit,
            stage,
            ..
        } => (Some(source), edit.sources(), Some(stage)),
        Task::Extract { source, stage, .. } | Task::Convert { source, stage, .. } => {
            (Some(source), &[][..], Some(stage))
        }
        Task::SaveEntry { source, stage, .. } => (Some(source), &[][..], Some(stage)),
        Task::SaveEmbedded { source, stage, .. } => (Some(source), &[][..], Some(stage)),
        Task::CreateEmbedded {
            carrier,
            archive,
            stage,
            ..
        } => {
            for source in [carrier, archive] {
                read.push(ReadAccess {
                    path: fs::canonicalize(source)?,
                    directory: false,
                    executable: false,
                });
            }
            (None, &[][..], Some(stage))
        }
        Task::RewriteComment { source, stage, .. } => (Some(source), &[][..], Some(stage)),
        Task::List { source, .. }
        | Task::Test { source, .. }
        | Task::Preview { source, .. }
        | Task::Inspect { source, .. }
        | Task::ScanEmbedded { source, .. } => (Some(source), &[][..], None),
    };
    for source in sources {
        let source = source.components().as_path();
        let metadata = fs::symlink_metadata(source)?;
        if !crate::paths::is_local_archive_source(&metadata) {
            continue;
        }
        read.push(ReadAccess {
            path: fs::canonicalize(source)?,
            directory: metadata.is_dir(),
            executable: false,
        });
    }
    if let Some(archive) = archive {
        let paths = match crate::jobs::sources::worker_paths(archive) {
            Some(paths) => paths.map(Path::to_owned).collect(),
            None => seven::input_paths(archive)?,
        };
        read.extend(paths.into_iter().map(|path| ReadAccess {
            path,
            directory: false,
            executable: false,
        }));
    }
    for (variable, filename) in crate::codec::engine_locations() {
        if let Some(path) = engine_path(variable, filename)? {
            read.push(ReadAccess {
                path: fs::canonicalize(path)?,
                directory: false,
                executable: true,
            });
        }
    }
    let stage_parent = stage
        .and_then(|p| p.parent())
        .map(fs::canonicalize)
        .transpose()?;
    Ok((read, stage_parent))
}

#[cfg(target_os = "macos")]
pub fn apply(task: &Task) -> Result<()> {
    use std::ffi::{CStr, CString, c_char, c_int};
    use std::fmt::Write as _;
    use std::ptr;

    unsafe extern "C" {
        fn sandbox_init(profile: *const c_char, flags: u64, error: *mut *mut c_char) -> c_int;
        fn sandbox_free_error(error: *mut c_char);
    }

    fn quoted(path: &Path) -> Result<String> {
        let path = path
            .to_str()
            .filter(|p| !p.chars().any(char::is_control))
            .ok_or_else(|| Problem::new("sandbox", "此路径无法应用解压进程的隔离规则。"))?;
        Ok(format!(
            "\"{}\"",
            path.replace('\\', "\\\\").replace('"', "\\\"")
        ))
    }

    let (read, stage) = allowed(task)?;
    let mut profile = String::from(
        r#"(version 1)
(deny default)
(allow sysctl-read)
(allow file-read-metadata)
(allow file-read* file-map-executable (subpath "/System") (subpath "/usr/lib"))
(allow file-read* (subpath "/usr/share/i18n") (subpath "/usr/share/locale"))
(allow file-read-data (literal "/dev/urandom") (literal "/dev/random") (literal "/dev/null"))
"#,
    );
    for access in read {
        let rule = if access.directory {
            "subpath"
        } else {
            "literal"
        };
        let operations = if access.executable {
            "file-read* file-map-executable"
        } else {
            "file-read*"
        };
        writeln!(
            profile,
            "(allow {operations} ({rule} {}))",
            quoted(&access.path)?
        )
        .unwrap();
    }
    if let Some(stage) = stage {
        writeln!(
            profile,
            "(allow file-read* file-write* (subpath {}))",
            quoted(&stage)?
        )
        .unwrap();
    }
    let profile = CString::new(profile).map_err(|_| Problem::new("sandbox", "无效的隔离规则。"))?;
    let mut error = ptr::null_mut();
    if unsafe { sandbox_init(profile.as_ptr(), 0, &mut error) } == 0 {
        return Ok(());
    }
    let detail = if error.is_null() {
        String::new()
    } else {
        let detail = unsafe { CStr::from_ptr(error) }
            .to_string_lossy()
            .into_owned();
        unsafe {
            sandbox_free_error(error);
        }
        detail
    };
    Err(Problem::new(
        "sandbox",
        format!("无法启用 macOS 解压进程隔离。{detail}"),
    ))
}

#[cfg(target_os = "linux")]
fn landlock_abi() -> i32 {
    use std::ffi::c_void;
    unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<c_void>(),
            0usize,
            1u32,
        ) as i32
    }
}

#[cfg(feature = "desktop")]
pub fn status() -> &'static str {
    #[cfg(target_os = "linux")]
    return match landlock_abi() {
        ..=0 => "此内核未提供 Landlock，任务仍受独立进程与资源限额保护。",
        1..=3 => "Landlock 文件访问隔离可用。此内核版本不支持 TCP 限制。",
        _ => "Landlock 文件访问与 TCP 隔离可用。",
    };
    #[cfg(target_os = "macos")]
    return "解码进程按任务限制输入、暂存、网络和子进程。";
    #[cfg(windows)]
    return "解码进程限制内存、子进程和动态代码。文件和网络访问仍使用当前用户权限。";
}

#[cfg(target_os = "linux")]
pub fn apply(task: &Task) -> Result<()> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::{ffi::OsStrExt, io::RawFd};
    use std::{ffi::CString, io};

    const READ_FILE: u64 = 1 << 2;
    const READ_DIR: u64 = 1 << 3;
    const STAGE_WRITE: u64 = (1 << 1) | (1 << 4) | (1 << 5) | (1 << 7) | (1 << 8);
    const TRUNCATE: u64 = 1 << 14;

    #[repr(C)]
    struct Ruleset {
        fs_access: u64,
        net_access: u64,
    }

    #[repr(C, packed)]
    struct Rule {
        access: u64,
        parent_fd: RawFd,
    }

    fn allow(fd: &OwnedFd, path: &Path, access: u64) -> Result<()> {
        let path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| Problem::new("sandbox", "无效的输入路径。"))?;
        let parent = unsafe { libc::open(path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        if parent < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let parent = unsafe { OwnedFd::from_raw_fd(parent) };
        let attr = Rule {
            access,
            parent_fd: parent.as_raw_fd(),
        };
        let status =
            unsafe { libc::syscall(libc::SYS_landlock_add_rule, fd.as_raw_fd(), 1, &attr, 0u32) };
        if status < 0 {
            Err(io::Error::last_os_error().into())
        } else {
            Ok(())
        }
    }

    let version = landlock_abi();
    if version <= 0 {
        let error = io::Error::last_os_error();
        if matches!(
            error.raw_os_error(),
            Some(libc::ENOSYS | libc::EOPNOTSUPP | libc::EPERM)
        ) {
            return Ok(());
        }
        return Err(Problem::new(
            "sandbox",
            format!("无法检测 Landlock。{error}"),
        ));
    }
    let (read, stage) = allowed(task)?;
    let bits = if version >= 3 {
        15
    } else if version >= 2 {
        14
    } else {
        13
    };
    let ruleset = Ruleset {
        fs_access: (1 << bits) - 1,
        net_access: if version >= 4 { 3 } else { 0 },
    };
    let size = if version >= 4 {
        size_of::<Ruleset>()
    } else {
        size_of::<u64>()
    };
    let fd = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, &ruleset, size, 0u32) };
    if fd < 0 {
        return Err(io::Error::last_os_error().into());
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd as _) };
    let mut read = read;
    for path in [
        "/usr/lib",
        "/usr/lib64",
        "/lib",
        "/lib64",
        "/usr/share/locale",
        "/dev/urandom",
        "/dev/random",
    ] {
        let path = Path::new(path);
        if path.exists() {
            read.push(ReadAccess {
                path: fs::canonicalize(path)?,
                directory: path.is_dir(),
                executable: false,
            });
        }
    }
    for access in read {
        let _ = access.executable;
        allow(
            &fd,
            &access.path,
            READ_FILE | if access.directory { READ_DIR } else { 0 },
        )?;
    }
    if let Some(stage) = stage {
        let truncate = if version >= 3 { TRUNCATE } else { 0 };
        allow(&fd, &stage, READ_FILE | READ_DIR | STAGE_WRITE | truncate)?;
    }
    let no_new_privileges = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
    let restricted =
        unsafe { libc::syscall(libc::SYS_landlock_restrict_self, fd.as_raw_fd(), 0u32) };
    if no_new_privileges != 0 || restricted != 0 {
        return Err(Problem::new("sandbox", "无法启用 Linux Landlock 隔离。"));
    }
    Ok(())
}

#[cfg(windows)]
pub fn apply(_: &Task) -> Result<()> {
    use crate::model::Problem;
    use windows_sys::Win32::System::Threading::{
        ProcessDynamicCodePolicy, ProcessExtensionPointDisablePolicy, ProcessImageLoadPolicy,
        SetProcessMitigationPolicy,
    };

    // The native readers and writers use linked code, never JIT or extension hooks.
    for (policy, flags) in [
        (ProcessDynamicCodePolicy, 1u32),
        (ProcessExtensionPointDisablePolicy, 1),
        (ProcessImageLoadPolicy, 0x07), // No remote/low-label images, prefer System32.
    ] {
        if unsafe {
            SetProcessMitigationPolicy(policy, (&raw const flags).cast(), size_of_val(&flags))
        } == 0
        {
            return Err(Problem::new(
                "sandbox",
                format!(
                    "无法启用 Windows 解码进程保护。{}",
                    std::io::Error::last_os_error()
                ),
            ));
        }
    }
    Ok(())
}

#[cfg(windows)]
pub struct WindowsJob(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl WindowsJob {
    pub fn new(child: &std::process::Child) -> Result<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::*;
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let job = Self(handle);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        limits.ProcessMemoryLimit = crate::jobs::WORKER_MEMORY as usize;
        let set = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of_val(&limits) as u32,
            )
        };
        if set == 0 || unsafe { AssignProcessToJobObject(handle, child.as_raw_handle()) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(job)
    }
}

#[cfg(windows)]
impl Drop for WindowsJob {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}
