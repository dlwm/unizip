use crate::model::{MAX_PATH, Problem, Result};
use icu_normalizer::ComposingNormalizer;
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

pub(crate) const MAX_COMPONENT_BYTES: usize = 255;

fn unsafe_character(c: char) -> bool {
    c.is_control()
        || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\u{061c}'
            | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
            | '\u{feff}')
}

fn component_issue(part: &str) -> Option<String> {
    if part.is_empty() {
        return Some("路径中有空段（例如连续的分隔符）。".into());
    }
    if part == "." || part == ".." {
        return Some("不能使用“.”或“..”作为此处的路径段。".into());
    }
    if part.len() > MAX_COMPONENT_BYTES {
        return Some(format!(
            "长度为 {} 字节，单个名称最多 {MAX_COMPONENT_BYTES} 字节。",
            part.len()
        ));
    }
    if part.ends_with(' ') {
        return Some("末尾有空格。".into());
    }
    if part.ends_with('.') {
        return Some("末尾有句点。".into());
    }
    if let Some(c) = part.chars().find(|&c| unsafe_character(c)) {
        if matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
            return Some(format!("包含文件名不允许的字符“{c}”。"));
        }
        return Some(format!("包含不可见字符 U+{:04X}。", u32::from(c)));
    }
    let stem = part
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|n| {
            matches!(
                n,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    reserved.then(|| format!("“{stem}”是 Windows 保留名称，即使带扩展名也不能使用。"))
}

fn component_error(part: &str, reason: &str) -> Problem {
    if part.is_empty() {
        return Problem::new("unsafe_path", reason);
    }
    let mut preview = String::new();
    let mut chars = part.chars();
    for c in chars.by_ref().take(60) {
        if unsafe_character(c) && !c.is_ascii_graphic() {
            use std::fmt::Write;
            let _ = write!(preview, "\\u{{{:04X}}}", u32::from(c));
        } else {
            preview.push(c);
        }
    }
    if chars.next().is_some() {
        preview.push('…');
    }
    Problem::new("unsafe_path", format!("名称“{preview}”无法使用。{reason}"))
}

pub fn archive_path(original: &str) -> Result<String> {
    let path = original.replace('\\', "/");
    if path.starts_with('/')
        || path
            .as_bytes()
            .get(..2)
            .is_some_and(|prefix| prefix[0].is_ascii_alphabetic() && prefix[1] == b':')
    {
        return Err(Problem::new(
            "unsafe_path",
            "归档条目使用了绝对路径或 Windows 盘符。",
        ));
    }
    if path.len() > MAX_PATH {
        return Err(Problem::new(
            "unsafe_path",
            format!("路径长度为 {} 字节，最多 {MAX_PATH} 字节。", path.len()),
        ));
    }
    let path = path.trim_end_matches('/');
    let mut parts = Vec::new();
    for part in path.split('/') {
        if part == "." && parts.is_empty() {
            continue;
        }
        if parts.len() >= 64 {
            return Err(Problem::new("unsafe_path", "路径最多允许 64 段。"));
        }
        if let Some(reason) = component_issue(part) {
            return Err(component_error(part, &reason));
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return Err(Problem::new("unsafe_path", "空文件名"));
    }
    Ok(parts.join("/"))
}

pub fn output_path(parent: &Path, name: &str) -> Result<PathBuf> {
    if name.is_empty() {
        return Err(Problem::new("unsafe_path", "请输入输出名称。"));
    }
    if name.contains(['/', '\\']) {
        return Err(component_error(name, "输出名称不能包含路径分隔符。"));
    }
    if let Some(reason) = component_issue(name) {
        return Err(component_error(name, &reason));
    }
    let parent = fs::canonicalize(parent)?;
    if !parent.is_dir() {
        return Err(Problem::new("io", "请选择一个现有文件夹。"));
    }
    Ok(parent.join(name))
}

pub fn destination(parent: &Path, name: &str) -> Result<PathBuf> {
    let target = output_path(parent, name)?;
    if occupied(&target)? {
        return Err(Problem::new("exists", "输出位置已存在，请换一个名称。"));
    }
    Ok(target)
}

fn occupied(target: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(target) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub(crate) fn numbered_name(name: &str, extension: &str, number: usize) -> String {
    let stem = name.strip_suffix(extension).unwrap_or(name);
    let suffix = format!(" ({number})");
    let end = stem.floor_char_boundary(MAX_COMPONENT_BYTES - suffix.len() - extension.len());
    format!("{}{suffix}{extension}", &stem[..end])
}

pub fn publish_output(
    stage: &Path,
    target: PathBuf,
    keep_both: bool,
    extension: &str,
    cancelled: impl Fn() -> bool,
) -> Result<PathBuf> {
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    let attempts = if keep_both { 1000 } else { 1 };
    for number in 1..=attempts {
        if cancelled() {
            return Err(Problem::new("cancelled", "操作已取消。"));
        }
        let candidate = if number == 1 {
            target.clone()
        } else {
            target.with_file_name(numbered_name(name, extension, number))
        };
        if occupied(&candidate)? {
            continue;
        }
        match publish(stage, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists || occupied(&candidate)? => {
            }
            Err(error) => return Err(error.into()),
        }
    }
    Err(Problem::new("exists", "输出位置已存在，请换一个名称。"))
}

pub(super) fn portable_key(path: &str) -> String {
    ComposingNormalizer::new_nfkc()
        .normalize(path)
        .chars()
        .flat_map(char::to_lowercase)
        .collect::<String>()
}

#[derive(Default)]
pub struct PathTree(HashMap<String, (String, bool, bool)>);

impl PathTree {
    pub fn insert(&mut self, path: &str, directory: bool) -> Result<()> {
        let key = portable_key(path);
        // Compare parents independently because normalization can change their lengths.
        let mut display = String::new();
        for (position, name) in path.split('/').enumerate() {
            if position > 0 {
                display.push('/');
            }
            display.push_str(name);
            let leaf = display.len() == path.len();
            let dir = !leaf || directory;
            let normalized = if leaf {
                key.clone()
            } else {
                ComposingNormalizer::new_nfkc()
                    .normalize(&display)
                    .chars()
                    .flat_map(char::to_lowercase)
                    .collect()
            };
            let item = self
                .0
                .entry(normalized)
                .or_insert_with(|| (display.clone(), dir, false));
            if item.0 != display || item.1 != dir || (leaf && item.2) {
                return Err(Problem::new(
                    "collision",
                    format!("归档包含重复名称或文件与文件夹冲突：{path}"),
                ));
            }
            item.2 |= leaf;
            if self.0.len() > crate::model::MAX_ENTRIES * 2 {
                return Err(Problem::new("limit", "解压目录和文件总数超出限制。"));
            }
        }
        Ok(())
    }
}

pub fn open_regular(path: &Path) -> Result<fs::File> {
    let file = open_existing(path, false)?;
    crate::jobs::sources::verify_open(path, &file)?;
    Ok(file)
}

pub(crate) fn open_existing(path: &Path, write: bool) -> Result<fs::File> {
    let before = fs::symlink_metadata(path)?;
    if !before.is_file() || is_redirected(&before) {
        return Err(Problem::new("io", "请选择普通文件。"));
    }
    let mut open = fs::OpenOptions::new();
    open.read(true).write(write);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        open.custom_flags(0x00200000);
    }
    let file = open.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || is_redirected(&meta) {
        return Err(Problem::new("io", "请选择普通文件。"));
    }
    Ok(file)
}

pub(crate) fn is_local_archive_source(meta: &fs::Metadata) -> bool {
    !is_redirected(meta) && (meta.is_dir() || meta.is_file())
}

pub fn is_redirected(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        return meta.file_attributes() & 0x400 != 0;
    }
    #[cfg(not(windows))]
    meta.file_type().is_symlink()
}

pub fn new_file(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

pub fn join_archive(root: &Path, member: &str) -> PathBuf {
    let mut path = root.to_owned();
    path.extend(member.split('/'));
    path
}

pub fn verify_output(root: &Path, extract: bool, cancelled: impl Fn() -> bool) -> Result<bool> {
    let mut stack = vec![(root.to_owned(), 0)];
    let mut count = 0;
    let mut bytes = 0u64;
    let mut marked = true;
    loop {
        let Some((path, depth)) = stack.pop() else {
            return Ok(marked);
        };
        if cancelled() {
            return Err(Problem::new("cancelled", "操作已取消。"));
        }
        let meta = fs::symlink_metadata(&path)?;
        count += 1;
        if count > crate::model::MAX_ENTRIES * 2 + 1 || depth > 64 {
            return Err(Problem::new("limit", "暂存目录超过允许的范围。"));
        }
        if is_redirected(&meta)
            || (depth == 0 && meta.is_dir() != extract)
            || (!meta.is_dir() && !meta.is_file())
        {
            return Err(Problem::new("sandbox", "暂存目录中发现非预期文件。"));
        }
        if meta.is_dir() {
            for item in fs::read_dir(path)? {
                if stack.len() + count > crate::model::MAX_ENTRIES * 2 {
                    return Err(Problem::new("limit", "暂存目录的条目数超限。"));
                }
                let item = item?;
                let name = item.file_name();
                if !name.to_str().is_some_and(|part| {
                    component_issue(part).is_none() && !part.contains(['/', '\\'])
                }) {
                    return Err(Problem::new("unsafe_path", "暂存目录中出现不安全名称。"));
                }
                stack.push((item.path(), depth + 1));
            }
        } else {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.nlink() != 1 || meta.mode() & 0o7111 != 0 {
                    return Err(Problem::new(
                        "sandbox",
                        "暂存目录中发现硬链接或可执行权限。",
                    ));
                }
            }
            #[cfg(windows)]
            let _checked_file = {
                use std::os::windows::fs::OpenOptionsExt;
                use windows_sys::Win32::Storage::FileSystem as win;
                // The tree walk already read the directory entry. Check the actual handle
                // once and keep the file pinned while applying the source mark.
                let file = fs::OpenOptions::new()
                    .access_mode(win::FILE_READ_ATTRIBUTES)
                    .share_mode(win::FILE_SHARE_READ | win::FILE_SHARE_WRITE)
                    .custom_flags(win::FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(&path)?;
                let info = file_information(&file)?;
                if info.nNumberOfLinks > 1
                    || info.dwFileAttributes
                        & (win::FILE_ATTRIBUTE_DIRECTORY
                            | win::FILE_ATTRIBUTE_REPARSE_POINT
                            | win::FILE_ATTRIBUTE_DEVICE)
                        != 0
                {
                    return Err(Problem::new("sandbox", "暂存目录中发现链接或非普通文件。"));
                }
                file
            };
            if extract {
                bytes = bytes.saturating_add(meta.len());
                if meta.len() > crate::model::MAX_FILE || bytes > crate::model::MAX_OUTPUT {
                    return Err(Problem::new("limit", "暂存数据超出允许的大小。"));
                }
                marked &= mark_download(&path)?;
            }
        }
    }
}

#[cfg(windows)]
pub(crate) fn file_information(
    file: &fs::File,
) -> io::Result<windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

pub(crate) fn mark_download(path: &Path) -> Result<bool> {
    #[cfg(target_os = "macos")]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| Problem::new("unsafe_path", "输出路径无效。"))?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let value = format!("0081;{stamp:x};UniZip;");
        let status = unsafe {
            libc::setxattr(
                path.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
                libc::XATTR_NOFOLLOW,
            )
        };
        if status != 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ENOTSUP) {
                return Ok(false);
            }
            return Err(error.into());
        }
    }
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        let mut stream = OsString::from(path);
        stream.push(":Zone.Identifier");
        if let Err(error) = fs::write(Path::new(&stream), b"[ZoneTransfer]\r\nZoneId=3\r\n") {
            if matches!(error.raw_os_error(), Some(1 | 50 | 123)) {
                return Ok(false);
            }
            return Err(error.into());
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = path;
    Ok(true)
}

// A concurrent creation of the destination must never turn publication into a replacement.
pub fn publish(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let from = CString::new(from.as_os_str().as_bytes())?;
        let to = CString::new(to.as_os_str().as_bytes())?;
        if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } == 0 {
            return Ok(());
        }
        Err(io::Error::last_os_error())
    }
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(Into::into)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let from: Vec<u16> = from.as_os_str().encode_wide().chain([0]).collect();
        let to: Vec<u16> = to.as_os_str().encode_wide().chain([0]).collect();
        if unsafe {
            windows_sys::Win32::Storage::FileSystem::MoveFileExW(from.as_ptr(), to.as_ptr(), 0)
        } != 0
        {
            return Ok(());
        }
        Err(io::Error::last_os_error())
    }
}

pub fn reset_locale() {
    #[cfg(unix)]
    unsafe {
        if libc::setlocale(libc::LC_CTYPE, c"en_US.UTF-8".as_ptr()).is_null() {
            libc::setlocale(libc::LC_CTYPE, c"C.UTF-8".as_ptr());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_portable_paths() {
        assert_eq!(archive_path("./项目\\文档.txt").unwrap(), "项目/文档.txt");
        assert_eq!(archive_path("nested/dir/").unwrap(), "nested/dir");
        assert_eq!(archive_path("项目/原名�.txt").unwrap(), "项目/原名�.txt");
    }

    #[test]
    fn rejects_unsafe_components() {
        for (input, detail) in [
            (".", "空文件名"),
            ("../file", "不能使用“.”或“..”"),
            ("/file", "绝对路径"),
            ("C:/file", "Windows 盘符"),
            ("C:file", "Windows 盘符"),
            ("dir/COM¹.log", "“COM¹”是 Windows 保留名称"),
            ("dir/trailing. ", "末尾有空格"),
            ("dir/trailing.", "末尾有句点"),
            ("dir/item:stream", "不允许的字符“:”"),
            ("dir//item", "路径中有空段"),
            ("dir/invisible\u{202e}txt", "包含不可见字符 U+202E"),
        ] {
            let error = archive_path(input).unwrap_err();
            assert_eq!(error.code, "unsafe_path");
            assert!(error.message.contains(detail), "{input:?}: {error:?}");
        }
        let invisible = archive_path("dir/invisible\u{202e}txt")
            .unwrap_err()
            .message;
        assert!(invisible.contains(r"invisible\u{202E}txt"));
        assert!(!invisible.contains('\u{202e}'));
        assert!(
            archive_path(&"a/".repeat(65))
                .unwrap_err()
                .message
                .contains("64 段")
        );
        assert!(
            archive_path(&"字".repeat(86))
                .unwrap_err()
                .message
                .contains("255 字节")
        );
    }

    #[test]
    fn detects_portable_name_collisions() {
        let mut tree = PathTree::default();
        tree.insert("dir/é.txt", false).unwrap();
        tree.insert("dir", true).unwrap();
        assert!(tree.insert("dir/e\u{301}.txt", false).is_err());
        assert!(tree.insert("Dir/other.txt", false).is_err());
        assert!(tree.insert("dir", false).is_err());
    }
}
