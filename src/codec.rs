use crate::{
    model::{ArchiveStamp, EmbeddedZip, Encoding, Entry, Format, Kind, Problem, Result},
    paths::{archive_path, open_regular},
    zip_scan::Payload,
};
use libloading::Library;
use std::{
    cell::UnsafeCell,
    ffi::{CStr, CString, c_char, c_int, c_void},
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    ptr,
};
use zeroize::Zeroizing;

type Handle = *mut c_void;
#[cfg(windows)]
type Mode = u16;
#[cfg(not(windows))]
type Mode = libc::mode_t;
type Basic = unsafe extern "C" fn(Handle) -> c_int;
type CallbackRead = unsafe extern "C" fn(Handle, Handle, *mut *const c_void) -> isize;
type CallbackSeek = unsafe extern "C" fn(Handle, Handle, i64, c_int) -> i64;
type CallbackSkip = unsafe extern "C" fn(Handle, Handle, i64) -> i64;
type CallbackWrite = unsafe extern "C" fn(Handle, Handle, *const c_void, usize) -> isize;
type OptionFn = unsafe extern "C" fn(Handle, *const c_char, *const c_char, *const c_char) -> c_int;
type VersionFn = unsafe extern "C" fn() -> *const c_char;
type EntryString = unsafe extern "C" fn(Handle) -> *const c_char;

macro_rules! api {
    ($($name:ident: $ty:ty),+ $(,)?) => {
        pub struct Api { _library: Library, $($name: $ty),+ }
        impl Api {
            fn load(path: &Path) -> Result<Self> {
                let library = load_engine(path)?;
                unsafe {
                    Ok(Self {
                        $($name: *library.get::<$ty>(concat!(stringify!($name), "\0").as_bytes())
                            .map_err(|e| Problem::new("engine", format!("引擎缺少所需接口：{e}")))?),+,
                        _library: library,
                    })
                }
            }
        }
    };
}

api! {
    archive_version_number: unsafe extern "C" fn() -> c_int,
    archive_version_string: VersionFn,
    archive_error_string: EntryString,
    archive_zlib_version: VersionFn,
    archive_bzlib_version: VersionFn,
    archive_liblzma_version: VersionFn,
    archive_liblz4_version: VersionFn,
    archive_libzstd_version: VersionFn,
    archive_read_new: unsafe extern "C" fn() -> Handle,
    archive_read_free: Basic,
    archive_read_support_filter_gzip: Basic,
    archive_read_support_filter_bzip2: Basic,
    archive_read_support_filter_lzma: Basic,
    archive_read_support_filter_xz: Basic,
    archive_read_support_filter_lzip: Basic,
    archive_read_support_filter_lz4: Basic,
    archive_read_support_filter_zstd: Basic,
    archive_read_support_filter_compress: Basic,
    archive_read_support_filter_rpm: Basic,
    archive_read_support_format_tar: Basic,
    archive_read_support_format_zip: Basic,
    archive_read_support_format_zip_streamable: Basic,
    archive_read_support_format_zip_seekable: Basic,
    archive_read_support_format_7zip: Basic,
    archive_read_support_format_rar: Basic,
    archive_read_support_format_rar5: Basic,
    archive_read_support_format_cab: Basic,
    archive_read_support_format_cpio: Basic,
    archive_read_support_format_ar: Basic,
    archive_read_support_format_lha: Basic,
    archive_read_support_format_xar: Basic,
    archive_read_support_format_iso9660: Basic,
    archive_read_support_format_warc: Basic,
    archive_read_support_format_raw: Basic,
    archive_read_support_format_empty: Basic,
    archive_read_set_format_option: OptionFn,
    archive_read_add_passphrase: unsafe extern "C" fn(Handle, *const c_char) -> c_int,
    archive_read_set_seek_callback: unsafe extern "C" fn(Handle, Option<CallbackSeek>) -> c_int,
    archive_read_open2: unsafe extern "C" fn(Handle, Handle, Option<Basic>, Option<CallbackRead>, Option<CallbackSkip>, Option<Basic>) -> c_int,
    archive_format: Basic,
    archive_format_name: EntryString,
    archive_filter_code: unsafe extern "C" fn(Handle, c_int) -> c_int,
    archive_filter_name: unsafe extern "C" fn(Handle, c_int) -> *const c_char,
    archive_read_next_header: unsafe extern "C" fn(Handle, *mut Handle) -> c_int,
    archive_read_data_skip: Basic,
    archive_read_data: unsafe extern "C" fn(Handle, *mut c_void, usize) -> isize,
    archive_entry_pathname: EntryString,
    archive_entry_pathname_utf8: EntryString,
    archive_entry_symlink: EntryString,
    archive_entry_hardlink: EntryString,
    archive_entry_filetype: unsafe extern "C" fn(Handle) -> Mode,
    archive_entry_size_is_set: Basic,
    archive_entry_size: unsafe extern "C" fn(Handle) -> i64,
    archive_entry_mtime_is_set: Basic,
    archive_entry_mtime: unsafe extern "C" fn(Handle) -> i64,
    archive_entry_is_encrypted: Basic,
    archive_entry_new: unsafe extern "C" fn() -> Handle,
    archive_entry_free: unsafe extern "C" fn(Handle),
    archive_entry_set_pathname_utf8: unsafe extern "C" fn(Handle, *const c_char),
    archive_entry_set_size: unsafe extern "C" fn(Handle, i64),
    archive_entry_set_filetype: unsafe extern "C" fn(Handle, Mode),
    archive_entry_set_perm: unsafe extern "C" fn(Handle, Mode),
    archive_entry_set_mtime: unsafe extern "C" fn(Handle, i64, libc::c_long),
    archive_write_new: unsafe extern "C" fn() -> Handle,
    archive_write_free: Basic,
    archive_write_set_format_zip: Basic,
    archive_write_set_format_7zip: Basic,
    archive_write_set_format_pax_restricted: Basic,
    archive_write_add_filter_gzip: Basic,
    archive_write_set_format_option: OptionFn,
    archive_write_set_filter_option: OptionFn,
    archive_write_set_passphrase: unsafe extern "C" fn(Handle, *const c_char) -> c_int,
    archive_write_set_bytes_per_block: unsafe extern "C" fn(Handle, c_int) -> c_int,
    archive_write_open: unsafe extern "C" fn(Handle, Handle, Option<Basic>, Option<CallbackWrite>, Option<Basic>) -> c_int,
    archive_write_header: unsafe extern "C" fn(Handle, Handle) -> c_int,
    archive_write_data: unsafe extern "C" fn(Handle, *const c_void, usize) -> isize,
    archive_write_finish_entry: Basic,
    archive_write_close: Basic,
}

const WARN: c_int = -20;
const FILE: Mode = 0o100000;
const DIRECTORY: Mode = 0o040000;
const RAW: c_int = 0x90000;
const EMPTY: c_int = 0x60000;
const BLOCK: usize = 256 * 1024;

fn text(value: *const c_char) -> String {
    if value.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(value) }
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn load_engine(path: &Path) -> Result<Library> {
    #[cfg(windows)]
    let library = unsafe {
        use libloading::os::windows::*;
        Library::load_with_flags(
            path,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
        .map(libloading::Library::from)
    };
    #[cfg(not(windows))]
    let library = unsafe { Library::new(path) };
    library.map_err(|error| Problem::new("engine", error.to_string()))
}

pub fn engine_locations() -> [(&'static str, &'static str); 2] {
    #[cfg(target_os = "macos")]
    let (libarchive, seven) = ("libarchive.dylib", "unizip7.dylib");
    #[cfg(target_os = "linux")]
    let (libarchive, seven) = ("libarchive.so.13", "unizip7.so");
    #[cfg(windows)]
    let (libarchive, seven) = ("archive.dll", "unizip7.dll");
    [("UNIZIP_LIBARCHIVE", libarchive), ("UNIZIP_7ZIP", seven)]
}

pub fn engine_path(variable: &str, filename: &str) -> Result<Option<PathBuf>> {
    if let Some(path) = std::env::var_os(variable) {
        let path = PathBuf::from(path);
        if !path.is_absolute() || !path.is_file() {
            return Err(Problem::new(
                "engine",
                format!("{variable} 必须指向现有库的绝对路径。"),
            ));
        }
        return Ok(Some(path));
    }
    let binary = std::env::current_exe()?;
    let directory = binary
        .parent()
        .ok_or_else(|| Problem::new("engine", "无法定位应用目录。"))?;
    let bundled = std::env::var_os("UNIZIP_BUNDLED_RESOURCES")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|path| path.join(filename));
    let mut candidates = vec![
        directory.join(filename),
        directory.join("../Resources").join(filename),
    ];
    #[cfg(target_os = "linux")]
    candidates.push(directory.join("../lib/UniZip").join(filename));
    candidates.push(directory.join("../../.engine/runtime").join(filename));
    Ok(bundled.into_iter().chain(candidates).find(|p| p.is_file()))
}

fn archive_error(detail: String) -> Problem {
    // The bundled libarchive uses these messages for password retries. Other
    // encryption errors can mean unsupported methods or damaged input.
    if matches!(
        detail.as_str(),
        "Incorrect passphrase"
            | "Passphrase required for this entry"
            | "Too many incorrect passphrases"
    ) {
        return Problem::new(
            "password",
            format!("密码缺失、错误，或引擎不支持此加密方式。{detail}"),
        );
    }
    Problem::new(
        "archive",
        if detail.is_empty() {
            "归档读写失败。".into()
        } else {
            detail
        },
    )
}

impl Api {
    pub fn new() -> Result<Self> {
        let (variable, filename) = engine_locations()[0];
        let path = engine_path(variable, filename)?.ok_or_else(|| {
            Problem::new(
                "engine",
                "找不到 libarchive 3.8.11+。请按项目说明构建或安装 UniZip。",
            )
        })?;
        let api = Self::load(&path)?;
        if !(3_008_011..3_099_000).contains(&unsafe { (api.archive_version_number)() }) {
            return Err(Problem::new(
                "engine",
                format!("需要 libarchive 3.8.11+，当前为 {}。", api.version()),
            ));
        }
        Ok(api)
    }

    fn version(&self) -> String {
        text(unsafe { (self.archive_version_string)() })
    }

    fn error(&self, handle: Handle) -> Problem {
        let detail = text(unsafe { (self.archive_error_string)(handle) });
        archive_error(detail)
    }

    fn check(&self, handle: Handle, status: c_int) -> Result<()> {
        if status < 0 {
            Err(self.error(handle))
        } else {
            Ok(())
        }
    }
}

struct Input {
    file: File,
    buffer: Vec<u8>,
    start: u64,
    position: u64,
    length: u64,
}

unsafe extern "C" fn read_input(_: Handle, data: Handle, buffer: *mut *const c_void) -> isize {
    let input = unsafe { &mut *data.cast::<Input>() };
    let length = (input.length - input.position).min(input.buffer.len() as u64) as usize;
    match input.file.read(&mut input.buffer[..length]) {
        Ok(count) => {
            input.position += count as u64;
            crate::jobs::native_read(count);
            unsafe {
                *buffer = input.buffer.as_ptr().cast();
            }
            count as isize
        }
        Err(_) => -1,
    }
}

unsafe extern "C" fn seek_input(_: Handle, data: Handle, offset: i64, whence: c_int) -> i64 {
    let input = unsafe { &mut *data.cast::<Input>() };
    let origin = match whence {
        libc::SEEK_SET => 0,
        libc::SEEK_CUR => input.position,
        libc::SEEK_END => input.length,
        _ => return -1,
    };
    let Some(position) = origin
        .checked_add_signed(offset)
        .filter(|&pos| pos <= input.length)
    else {
        return -1;
    };
    match input.file.seek(SeekFrom::Start(input.start + position)) {
        Ok(_) => {
            input.position = position;
            position as i64
        }
        Err(_) => -1,
    }
}

unsafe extern "C" fn skip_input(_: Handle, data: Handle, request: i64) -> i64 {
    let input = unsafe { &mut *data.cast::<Input>() };
    let skip = (request.max(0) as u64).min(input.length - input.position);
    match input.file.seek(SeekFrom::Current(skip as i64)) {
        Ok(_) => {
            input.position += skip;
            skip as i64
        }
        Err(_) => -1,
    }
}

pub struct Reader<'a> {
    api: &'a Api,
    handle: Handle,
    input: Box<Input>,
    raw_name: String,
    embedded_zip: Option<EmbeddedZip>,
    expected_zip_entries: Option<u64>,
    zip_unpacked_bytes: Option<u64>,
    physical_size: u64,
    first: Option<Option<Entry>>,
}

impl<'a> Reader<'a> {
    pub fn open(
        api: &'a Api,
        path: &Path,
        encoding: Encoding,
        passwords: &[String],
    ) -> Result<Self> {
        Self::open_file(
            api,
            path,
            open_regular(path)?,
            encoding,
            passwords,
            true,
            None,
        )
    }

    pub fn open_file(
        api: &'a Api,
        path: &Path,
        mut file: File,
        encoding: Encoding,
        passwords: &[String],
        seekable_zip: bool,
        payload: Option<Payload>,
    ) -> Result<Self> {
        let physical_size = file.metadata()?.len();
        let ordinary_zip = if payload.is_none() && seekable_zip {
            file.seek(SeekFrom::Start(0))?;
            let mut signature = [0; 4];
            let count = file.read(&mut signature)?;
            if crate::zip_scan::starts_zip(&signature[..count]) {
                Some(
                    crate::zip_scan::leading(&mut file, physical_size)?.ok_or_else(|| {
                        Problem::new("archive", "ZIP 目录与条目结构不一致，或缺少完整的目录。")
                    })?,
                )
            } else {
                None
            }
        } else {
            None
        };
        let validated = payload.as_ref().or(ordinary_zip.as_ref());
        let zip_unpacked_bytes = validated.and_then(|zip| zip.unpacked_bytes);
        let expected_zip_entries = validated.map(|zip| zip.entries);
        let (start, end) =
            validated.map_or((0, physical_size), |zip| (zip.info.offset, zip.decode_end));
        if start > end || end > physical_size || end - start > i64::MAX as u64 {
            return Err(Problem::new("archive", "归档数据范围无效。"));
        }
        let length = end - start;
        if length == 0 {
            return Err(Problem::new("archive", "归档文件为空。"));
        }
        file.seek(SeekFrom::Start(start))?;
        let handle = unsafe { (api.archive_read_new)() };
        if handle.is_null() {
            return Err(Problem::new("engine", "无法初始化读取引擎。"));
        }
        let mut reader = Self {
            api,
            handle,
            input: Box::new(Input {
                file,
                start,
                position: 0,
                length,
                buffer: vec![0; BLOCK],
            }),
            raw_name: path
                .file_stem()
                .and_then(|p| p.to_str())
                .filter(|p| !p.is_empty())
                .unwrap_or("data")
                .to_owned(),
            embedded_zip: payload.map(|zip| zip.info),
            expected_zip_entries,
            zip_unpacked_bytes,
            physical_size,
            first: None,
        };
        reader.start(encoding, passwords, seekable_zip)?;
        Ok(reader)
    }

    fn start(
        &mut self,
        encoding: Encoding,
        passwords: &[String],
        seekable_zip: bool,
    ) -> Result<()> {
        let api = self.api;
        let a = self.handle;
        if self.expected_zip_entries.is_some() {
            api.check(a, unsafe {
                (api.archive_read_support_format_zip_seekable)(a)
            })?;
            return self.configure(encoding, passwords);
        }
        let zip = if seekable_zip {
            api.archive_read_support_format_zip
        } else {
            api.archive_read_support_format_zip_streamable
        };
        for register in [
            api.archive_read_support_format_tar,
            zip,
            api.archive_read_support_format_7zip,
            api.archive_read_support_format_rar,
            api.archive_read_support_format_rar5,
            api.archive_read_support_format_cab,
            api.archive_read_support_format_cpio,
            api.archive_read_support_format_ar,
            api.archive_read_support_format_lha,
            api.archive_read_support_format_iso9660,
            api.archive_read_support_format_warc,
            api.archive_read_support_format_raw,
            api.archive_read_support_format_empty,
            api.archive_read_support_filter_compress,
            api.archive_read_support_filter_rpm,
        ] {
            api.check(a, unsafe { register(a) })?;
        }
        let xar = unsafe { (api.archive_read_support_format_xar)(a) };
        if xar != WARN {
            api.check(a, xar)?;
        }
        // Register only native filters. Some libarchive builds fall back to a subprocess.
        for (version, filters) in [
            (
                api.archive_zlib_version,
                &[api.archive_read_support_filter_gzip][..],
            ),
            (
                api.archive_bzlib_version,
                &[api.archive_read_support_filter_bzip2][..],
            ),
            (
                api.archive_liblzma_version,
                &[
                    api.archive_read_support_filter_lzma,
                    api.archive_read_support_filter_xz,
                    api.archive_read_support_filter_lzip,
                ][..],
            ),
            (
                api.archive_liblz4_version,
                &[api.archive_read_support_filter_lz4][..],
            ),
            (
                api.archive_libzstd_version,
                &[api.archive_read_support_filter_zstd][..],
            ),
        ] {
            if !unsafe { version() }.is_null() {
                for register in filters {
                    api.check(a, unsafe { register(a) })?;
                }
            }
        }
        api.check(a, unsafe {
            (api.archive_read_set_format_option)(
                a,
                c"tar".as_ptr(),
                c"read_concatenated_archives".as_ptr(),
                c"1".as_ptr(),
            )
        })?;
        self.configure(encoding, passwords)
    }

    fn configure(&mut self, encoding: Encoding, passwords: &[String]) -> Result<()> {
        let api = self.api;
        let a = self.handle;
        if let Some(charset) = encoding.charset() {
            let charset = CString::new(charset).unwrap();
            api.check(a, unsafe {
                (api.archive_read_set_format_option)(
                    a,
                    ptr::null(),
                    c"hdrcharset".as_ptr(),
                    charset.as_ptr(),
                )
            })?;
        }
        for password in passwords {
            let mut bytes = Zeroizing::new(password.as_bytes().to_vec());
            bytes.push(0);
            api.check(a, unsafe {
                (api.archive_read_add_passphrase)(a, bytes.as_ptr().cast())
            })?;
        }
        api.check(a, unsafe {
            (api.archive_read_set_seek_callback)(a, Some(seek_input))
        })?;
        api.check(a, unsafe {
            (api.archive_read_open2)(
                a,
                (&mut *self.input as *mut Input).cast(),
                None,
                Some(read_input),
                Some(skip_input),
                None,
            )
        })
    }

    pub fn size(&self) -> u64 {
        self.embedded_zip
            .as_ref()
            .map_or(self.physical_size, |zip| zip.end - zip.offset)
    }

    pub fn embedded_zip(&self) -> Option<&EmbeddedZip> {
        self.embedded_zip.as_ref()
    }

    pub fn zip_totals(&self) -> Option<(usize, Option<u64>)> {
        Some((
            usize::try_from(self.expected_zip_entries?).ok()?,
            self.zip_unpacked_bytes,
        ))
    }

    pub fn zip_stamp(&self) -> Option<ArchiveStamp> {
        if self.embedded_zip.is_some() {
            return None;
        }
        const ZIP: c_int = 0x50000;
        let is_zip = unsafe {
            (self.api.archive_format)(self.handle) & 0xff0000 == ZIP
                && (self.api.archive_filter_code)(self.handle, 0) == 0
        };
        if !is_zip {
            return None;
        }
        self.input
            .file
            .metadata()
            .ok()
            .and_then(|meta| ArchiveStamp::from_metadata(&meta))
    }

    pub fn version(&self) -> String {
        self.api.version()
    }

    pub fn format(&self) -> Result<String> {
        let format = unsafe { (self.api.archive_format)(self.handle) };
        let filter = unsafe { (self.api.archive_filter_code)(self.handle, 0) };
        if matches!(format, RAW | EMPTY | 0) && filter == 0 {
            return Err(Problem::new("archive", "无法识别归档格式或文件已损坏。"));
        }
        let format_name = text(unsafe { (self.api.archive_format_name)(self.handle) });
        let filter_name = text(unsafe { (self.api.archive_filter_name)(self.handle, 0) });
        if filter == 0 {
            Ok(format_name)
        } else {
            Ok(format!("{format_name} / {filter_name}"))
        }
    }

    pub fn next(&mut self, id: usize) -> Result<Option<Entry>> {
        if let Some(first) = self.first.take() {
            debug_assert_eq!(id, 0);
            return Ok(first);
        }
        let mut e = ptr::null_mut();
        let a = self.handle;
        let api = self.api;
        let status = unsafe { (api.archive_read_next_header)(a, &mut e) };
        if let Some(expected) = self.expected_zip_entries
            && ((status == 1 && id as u64 != expected) || (status != 1 && id as u64 >= expected))
        {
            return Err(Problem::new(
                "archive",
                "ZIP 解码条目数与已验证目录不一致。",
            ));
        }
        if status == 1 {
            return Ok(None);
        }
        let encoding_warning = status == WARN && {
            let detail = text(unsafe { (api.archive_error_string)(a) });
            detail.contains("convert") || detail.contains("charset")
        };
        if !encoding_warning || e.is_null() {
            api.check(a, status)?;
        }
        if e.is_null() {
            return Err(Problem::new("archive", "归档条目无效。"));
        }
        if unsafe { (api.archive_format)(a) == RAW && (api.archive_filter_code)(a, 0) == 0 } {
            return Err(Problem::new("archive", "无法识别归档格式。"));
        }
        let native = unsafe { (api.archive_entry_pathname_utf8)(e) };
        let name = if native.is_null() {
            unsafe { (api.archive_entry_pathname)(e) }
        } else {
            native
        };
        let decoded = if name.is_null() {
            std::borrow::Cow::Borrowed("")
        } else {
            unsafe { CStr::from_ptr(name) }.to_string_lossy()
        };
        // A literal U+FFFD in a valid Unicode name is distinct from a lossy decoding.
        let encoding_warning = encoding_warning || matches!(decoded, std::borrow::Cow::Owned(_));
        let path = decoded.into_owned();
        let path = if unsafe { (api.archive_format)(a) == RAW } && path == "data" {
            self.raw_name.clone()
        } else {
            path
        };
        let filetype = unsafe { (api.archive_entry_filetype)(e) };
        let link = unsafe {
            !(api.archive_entry_symlink)(e).is_null() || !(api.archive_entry_hardlink)(e).is_null()
        };
        let size = unsafe {
            ((api.archive_entry_size_is_set)(e) != 0)
                .then(|| (api.archive_entry_size)(e))
                .and_then(|n| u64::try_from(n).ok())
        };
        let modified = unsafe {
            ((api.archive_entry_mtime_is_set)(e) != 0).then(|| (api.archive_entry_mtime)(e))
        };
        let encrypted = unsafe { (api.archive_entry_is_encrypted)(e) != 0 };
        let path_check = if filetype == DIRECTORY && !link && matches!(path.as_str(), "." | "./") {
            Ok(String::new())
        } else {
            archive_path(&path)
        };
        let blocked = if link || !matches!(filetype, FILE | DIRECTORY) {
            Some("链接或特殊文件".into())
        } else if encoding_warning {
            Some("文件名编码无法转换，请切换编码".into())
        } else {
            path_check.as_ref().err().map(|e| e.message.clone())
        };
        let kind = if blocked.is_some() {
            Kind::Blocked
        } else if filetype == DIRECTORY {
            Kind::Directory
        } else {
            Kind::File
        };
        let path =
            path_check.unwrap_or_else(|_| path.chars().take(crate::model::MAX_PATH).collect());
        Ok(Some(Entry {
            id,
            path,
            kind,
            size,
            modified,
            encrypted,
            blocked,
        }))
    }

    pub fn recognize(&mut self) -> Result<bool> {
        let first = self.next(0);
        if self.format().is_err() {
            return match first {
                Err(error) if error.code != "archive" => Err(error),
                _ => Ok(false),
            };
        }
        self.first = Some(first?);
        Ok(true)
    }

    pub fn skip(&self) -> Result<()> {
        self.api.check(self.handle, unsafe {
            (self.api.archive_read_data_skip)(self.handle)
        })
    }

    pub fn read(&self, buffer: &mut [u8]) -> Result<usize> {
        let count = unsafe {
            (self.api.archive_read_data)(self.handle, buffer.as_mut_ptr().cast(), buffer.len())
        };
        if count < 0 {
            Err(self.api.error(self.handle))
        } else {
            Ok(count as usize)
        }
    }
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        unsafe {
            (self.api.archive_read_free)(self.handle);
        }
    }
}

unsafe extern "C" fn write_output(
    _: Handle,
    data: Handle,
    buffer: *const c_void,
    size: usize,
) -> isize {
    let file = unsafe { &mut *data.cast::<crate::jobs::budget::Output>() };
    let bytes = unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), size) };
    file.write_all(bytes).map(|_| size as isize).unwrap_or(-1)
}

pub struct Writer<'a> {
    api: &'a Api,
    handle: Handle,
    output: Box<UnsafeCell<crate::jobs::budget::Output>>,
}

impl<'a> Writer<'a> {
    pub fn open(
        api: &'a Api,
        path: &Path,
        format: Format,
        level: u8,
        passwords: &[String],
    ) -> Result<Self> {
        let output = Box::new(UnsafeCell::new(crate::jobs::budget::Output::new(path)?));
        let handle = unsafe { (api.archive_write_new)() };
        if handle.is_null() {
            return Err(Problem::new("engine", "无法初始化写入引擎。"));
        }
        let mut writer = Self {
            api,
            handle,
            output,
        };
        writer.start(format, level, passwords)?;
        Ok(writer)
    }

    fn start(&mut self, format: Format, level: u8, passwords: &[String]) -> Result<()> {
        let api = self.api;
        let a = self.handle;
        let level = CString::new(level.to_string()).unwrap();
        let format_setter = match format {
            Format::Zip => api.archive_write_set_format_zip,
            Format::SevenZip => api.archive_write_set_format_7zip,
            Format::Tar | Format::TarGz => api.archive_write_set_format_pax_restricted,
        };
        api.check(a, unsafe { format_setter(a) })?;
        if matches!(format, Format::Zip) {
            // Set ZIP's UTF-8 filename flag independently of the host locale.
            api.check(a, unsafe {
                (api.archive_write_set_format_option)(
                    a,
                    ptr::null(),
                    c"hdrcharset".as_ptr(),
                    c"UTF-8".as_ptr(),
                )
            })?;
        }
        if matches!(format, Format::Zip | Format::SevenZip) {
            api.check(a, unsafe {
                (api.archive_write_set_format_option)(
                    a,
                    ptr::null(),
                    c"compression-level".as_ptr(),
                    level.as_ptr(),
                )
            })?;
        }
        if matches!(format, Format::TarGz) {
            api.check(a, unsafe { (api.archive_write_add_filter_gzip)(a) })?;
            api.check(a, unsafe {
                (api.archive_write_set_filter_option)(
                    a,
                    ptr::null(),
                    c"compression-level".as_ptr(),
                    level.as_ptr(),
                )
            })?;
        }
        if let Some(password) = passwords.first() {
            let mut bytes = Zeroizing::new(password.as_bytes().to_vec());
            bytes.push(0);
            api.check(a, unsafe {
                (api.archive_write_set_passphrase)(a, bytes.as_ptr().cast())
            })?;
            api.check(a, unsafe {
                (api.archive_write_set_format_option)(
                    a,
                    ptr::null(),
                    c"encryption".as_ptr(),
                    c"aes256".as_ptr(),
                )
            })?;
        }
        api.check(a, unsafe { (api.archive_write_set_bytes_per_block)(a, 0) })?;
        api.check(a, unsafe {
            (api.archive_write_open)(a, self.output.get().cast(), None, Some(write_output), None)
        })
    }

    pub fn header(
        &self,
        path: &str,
        dir: bool,
        size: u64,
        modified: Option<std::time::SystemTime>,
    ) -> Result<()> {
        let pathname =
            CString::new(path).map_err(|_| Problem::new("unsafe_path", "文件名无效。"))?;
        let api = self.api;
        let entry = unsafe { (api.archive_entry_new)() };
        if entry.is_null() {
            return Err(Problem::new("engine", "无法分配归档条目。"));
        }
        let status = unsafe {
            (api.archive_entry_set_pathname_utf8)(entry, pathname.as_ptr());
            (api.archive_entry_set_filetype)(entry, if dir { DIRECTORY } else { FILE });
            (api.archive_entry_set_perm)(entry, if dir { 0o700 } else { 0o600 });
            (api.archive_entry_set_size)(entry, size as i64);
            if let Some(time) = modified.and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            {
                (api.archive_entry_set_mtime)(
                    entry,
                    time.as_secs() as i64,
                    time.subsec_nanos() as libc::c_long,
                );
            }
            let status = (api.archive_write_header)(self.handle, entry);
            (api.archive_entry_free)(entry);
            status
        };
        api.check(self.handle, status)
    }

    pub fn write(&self, buffer: &[u8]) -> Result<()> {
        let count = unsafe {
            (self.api.archive_write_data)(self.handle, buffer.as_ptr().cast(), buffer.len())
        };
        if count < 0 {
            return Err(unsafe { &*self.output.get() }
                .error()
                .unwrap_or_else(|| self.api.error(self.handle)));
        }
        if count as usize != buffer.len() {
            return Err(Problem::new("io", "归档写入不完整。"));
        }
        Ok(())
    }

    pub fn finish_entry(&self) -> Result<()> {
        self.api.check(self.handle, unsafe {
            (self.api.archive_write_finish_entry)(self.handle)
        })
    }

    pub fn finish(&self) -> Result<()> {
        let status = unsafe { (self.api.archive_write_close)(self.handle) };
        if let Some(error) = unsafe { &*self.output.get() }.error() {
            return Err(error);
        }
        self.api.check(self.handle, status)?;
        unsafe { &*self.output.get() }.sync_all()?;
        Ok(())
    }
}

impl Drop for Writer<'_> {
    fn drop(&mut self) {
        unsafe {
            (self.api.archive_write_free)(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_retry_errors_call_for_another_password() {
        for detail in [
            "Incorrect passphrase",
            "Passphrase required for this entry",
            "Too many incorrect passphrases",
        ] {
            assert_eq!(archive_error(detail.into()).code, "password");
        }
        for detail in [
            "Truncated Zip encrypted body: only 9 bytes available",
            "Encrypted file is unsupported",
            "Failed to process passphrase",
            "Unknown encryption algorithm: 2",
        ] {
            let error = archive_error(detail.into());
            assert_eq!(error.code, "archive");
            assert_eq!(error.message, detail);
        }
    }
}
