mod create;

pub use create::{CreateItem, create};

use crate::{
    codec::{engine_locations, engine_path},
    model::{Entry, Kind, MAX_ENTRIES, MAX_PATH, Problem, Result},
    paths::{archive_path, open_regular},
};
use libloading::Library;
use std::{
    collections::HashMap,
    ffi::c_void,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    ptr,
    sync::Mutex,
};
use zeroize::Zeroizing;

#[cfg(windows)]
type Wide = u16;
#[cfg(not(windows))]
type Wide = u32;
type Handle = *mut c_void;

fn encode(value: &str) -> Vec<Wide> {
    // 7-Zip uses UTF-16 code units internally, even when its wchar_t is wider.
    let units = value.encode_utf16();
    #[cfg(not(windows))]
    let units = units.map(Wide::from);
    units.chain([0]).collect()
}

fn decode(value: &[Wide]) -> Option<String> {
    #[cfg(windows)]
    return String::from_utf16(value).ok();
    #[cfg(not(windows))]
    {
        let mut output = String::new();
        let mut units = value.iter().copied();
        while let Some(unit) = units.next() {
            let scalar = if (0xd800..=0xdbff).contains(&unit) {
                let next = units.next().filter(|x| (0xdc00..=0xdfff).contains(x))?;
                0x10000 + ((unit - 0xd800) << 10) + (next - 0xdc00)
            } else {
                unit
            };
            output.push(char::from_u32(scalar)?);
        }
        Some(output)
    }
}

#[repr(C)]
struct Input {
    context: Handle,
    length: u64,
    read: unsafe extern "C" fn(Handle, *mut u8, u32, *mut u32) -> i32,
    seek: unsafe extern "C" fn(Handle, i64, u32, *mut u64) -> i32,
    close: unsafe extern "C" fn(Handle),
}

struct SourceStream {
    file: File,
    position: u64,
    limit: Option<u64>,
}

fn seek_from(offset: i64, origin: u32) -> Option<SeekFrom> {
    match origin {
        0 if offset >= 0 => Some(SeekFrom::Start(offset as u64)),
        1 => Some(SeekFrom::Current(offset)),
        2 => Some(SeekFrom::End(offset)),
        _ => None,
    }
}

impl Input {
    fn from_file(file: File) -> Result<Self> {
        let length = file.metadata()?.len();
        Ok(Self::new(file, length, None))
    }

    fn exact(file: File, length: u64) -> Self {
        Self::new(file, length, Some(length))
    }

    fn new(file: File, length: u64, limit: Option<u64>) -> Self {
        let stream = SourceStream {
            file,
            position: 0,
            limit,
        };
        Self {
            context: Box::into_raw(Box::new(Mutex::new(stream))).cast(),
            length,
            read: read_source,
            seek: seek_source,
            close: close_source,
        }
    }
}

unsafe extern "C" fn read_source(ctx: Handle, data: *mut u8, length: u32, done: *mut u32) -> i32 {
    unsafe {
        *done = 0;
    }
    if length == 0 {
        return 0;
    }
    if data.is_null() || length > isize::MAX as u32 {
        return -1;
    }
    let stream = unsafe { &*ctx.cast::<Mutex<SourceStream>>() };
    let Ok(mut stream) = stream.lock() else {
        return -1;
    };
    let mut length = length as usize;
    if let Some(limit) = stream.limit {
        length = (length as u64).min(limit.saturating_sub(stream.position)) as usize;
        if length == 0 {
            return 0;
        }
    }
    let bytes = unsafe { std::slice::from_raw_parts_mut(data, length) };
    match stream.file.read(bytes) {
        Ok(0) if stream.limit.is_some() => -1,
        Ok(actual) => {
            stream.position += actual as u64;
            crate::jobs::native_read(actual);
            unsafe {
                *done = actual as u32;
            }
            0
        }
        Err(_) => -1,
    }
}

unsafe extern "C" fn seek_source(ctx: Handle, offset: i64, origin: u32, done: *mut u64) -> i32 {
    let stream = unsafe { &*ctx.cast::<Mutex<SourceStream>>() };
    let Ok(mut stream) = stream.lock() else {
        return -1;
    };
    let Some(direction) = seek_from(offset, origin) else {
        return -1;
    };
    match stream.file.seek(direction) {
        Ok(actual) => {
            stream.position = actual;
            unsafe {
                *done = actual;
            }
            0
        }
        Err(_) => -1,
    }
}

unsafe extern "C" fn close_source(ctx: Handle) {
    drop(unsafe { Box::from_raw(ctx.cast::<Mutex<SourceStream>>()) });
}

#[repr(C)]
struct Volume {
    context: Handle,
    open: unsafe extern "C" fn(Handle, *const Wide, *mut Input) -> i32,
}

struct VolumeState {
    source: PathBuf,
    family: VolumeFamily,
    read: HashMap<PathBuf, u64>,
    problem: Option<Problem>,
}

#[derive(Clone, Copy)]
enum VolumeFamily {
    Split,
    ZipDisks(u32),
    Rar,
    None,
}

fn allowed_volume(source: &str, requested: &str, family: VolumeFamily) -> bool {
    if requested.contains(['/', '\\']) || archive_path(requested).as_deref().ok() != Some(requested)
    {
        return false;
    }
    let (Some((prefix, ext)), Some((stem, suffix))) =
        (source.rsplit_once('.'), requested.rsplit_once('.'))
    else {
        return false;
    };
    match family {
        VolumeFamily::ZipDisks(count) => {
            prefix.eq_ignore_ascii_case(stem)
                && crate::volumes::zip_disk_index(suffix).is_some_and(|index| index < count)
        }
        VolumeFamily::Split => {
            prefix.eq_ignore_ascii_case(stem)
                && suffix.len() >= 3
                && suffix.as_bytes().iter().all(u8::is_ascii_digit)
                && suffix.parse::<u32>().is_ok_and(|x| x > 0 && x <= 128)
        }
        VolumeFamily::Rar => {
            if !ext.eq_ignore_ascii_case("rar") {
                return false;
            }
            let source_lower = prefix.to_ascii_lowercase();
            let stem_lower = stem.to_ascii_lowercase();
            let part = |name: &str| {
                name.rsplit_once(".part")
                    .and_then(|(_, n)| n.parse::<u32>().ok())
            };
            if part(&source_lower).is_some() {
                return suffix.eq_ignore_ascii_case("rar")
                    && part(&stem_lower).is_some_and(|x| x <= 128)
                    && source_lower.rsplit_once(".part").map(|x| x.0)
                        == stem_lower.rsplit_once(".part").map(|x| x.0);
            }
            let bytes = suffix.as_bytes();
            prefix.eq_ignore_ascii_case(stem)
                && (suffix.eq_ignore_ascii_case("rar")
                    || (bytes.len() == 3
                        && matches!(bytes[0].to_ascii_lowercase(), b'r' | b's')
                        && bytes[1..].iter().all(u8::is_ascii_digit)))
        }
        VolumeFamily::None => false,
    }
}

unsafe extern "C" fn open_volume(ctx: Handle, requested: *const Wide, output: *mut Input) -> i32 {
    let mutex = unsafe { &*ctx.cast::<Mutex<VolumeState>>() };
    let Ok(mut state) = mutex.lock() else {
        return -1;
    };
    let mut units = Vec::new();
    if requested.is_null() {
        return -1;
    }
    for index in 0..1024 {
        let unit = unsafe { *requested.add(index) };
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    let Some(name) = (units.len() < 1024).then(|| decode(&units)).flatten() else {
        return -1;
    };
    let source_name = state
        .source
        .file_name()
        .and_then(|p| p.to_str())
        .unwrap_or("");
    if !allowed_volume(source_name, &name, state.family) {
        // The upstream split handler asks for the next volume even when the stream is complete.
        return 1;
    }
    let Some(path) =
        crate::jobs::sources::volume_path(&state.source, state.source.with_file_name(&name))
    else {
        return 1;
    };
    match open_regular(&path).and_then(|file| {
        if path != state.source
            && !state.read.contains_key(&path)
            && state.read.len() + 1 >= crate::model::MAX_VOLUMES
        {
            return Err(Problem::new("limit", "分卷超过 128 个。"));
        }
        Input::from_file(file)
    }) {
        Ok(input) => {
            if path != state.source {
                state.read.insert(path, input.length);
            }
            unsafe {
                output.write(input);
            }
            0
        }
        Err(e) if !path.exists() => {
            let _ = e;
            1
        }
        Err(e) => {
            state.problem = Some(e);
            -1
        }
    }
}

#[repr(C)]
struct Meta {
    size: u64,
    modified: i64,
    flags: u32,
    length: u32,
}

#[repr(C)]
struct Output {
    context: Handle,
    begin: unsafe extern "C" fn(Handle, u32) -> i32,
    write: unsafe extern "C" fn(Handle, *const u8, u32) -> i32,
    end: unsafe extern "C" fn(Handle, u32) -> i32,
}

pub trait Sink: Send {
    fn begin(&mut self, index: u32) -> Result<()>;
    fn write(&mut self, bytes: &[u8]) -> Result<()>;
    fn end(&mut self, index: u32) -> Result<()>;
}

struct OutputState<'a> {
    sink: &'a mut dyn Sink,
    error: Option<Problem>,
}

fn call_sink(ctx: Handle, operation: impl FnOnce(&mut dyn Sink) -> Result<()>) -> i32 {
    let mutex = unsafe { &*ctx.cast::<Mutex<OutputState<'_>>>() };
    let Ok(mut state) = mutex.lock() else {
        return -1;
    };
    if state.error.is_some() {
        return -1;
    }
    match operation(state.sink) {
        Ok(()) => 0,
        Err(error) => {
            state.error = Some(error);
            -1
        }
    }
}

unsafe extern "C" fn begin(ctx: Handle, index: u32) -> i32 {
    call_sink(ctx, |sink| sink.begin(index))
}

unsafe extern "C" fn write(ctx: Handle, data: *const u8, length: u32) -> i32 {
    if data.is_null() || length > isize::MAX as u32 {
        return -1;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data, length as usize) };
    call_sink(ctx, |sink| sink.write(bytes))
}

unsafe extern "C" fn end(ctx: Handle, index: u32) -> i32 {
    call_sink(ctx, |sink| sink.end(index))
}

type OpenFn =
    unsafe extern "C" fn(Input, Volume, *const Wide, *const Wide, u8, u8, *mut i32) -> Handle;
type MetaFn = unsafe extern "C" fn(Handle, u32, *mut Wide, u32, *mut Meta) -> i32;
type ExtractFn = unsafe extern "C" fn(Handle, *const u32, u32, Output, *const Wide) -> i32;

pub struct Engine {
    _library: Library,
    open: OpenFn,
    close: unsafe extern "C" fn(Handle),
    count: unsafe extern "C" fn(Handle) -> u32,
    meta: MetaFn,
    extract: ExtractFn,
    version: u32,
}

fn failure(status: i32) -> Problem {
    match status {
        1 => Problem::new("archive", "无法识别归档格式或文件已损坏。"),
        2 => Problem::new("password", "此归档需要密码，或提供的密码不正确。"),
        4 => Problem::new("io", "分卷读取或归档数据流处理失败。"),
        _ => Problem::new(
            "archive",
            "归档校验失败、缺少分卷或包含当前引擎不支持的数据。",
        ),
    }
}

impl Engine {
    pub fn load() -> Result<Option<Self>> {
        let (variable, filename) = engine_locations()[1];
        let Some(path) = engine_path(variable, filename)? else {
            return Ok(None);
        };
        let library = crate::codec::load_engine(&path)?;
        fn load<T: Copy>(library: &Library, name: &[u8]) -> Result<T> {
            unsafe { library.get::<T>(name) }
                .map(|s| *s)
                .map_err(|e| Problem::new("engine", e.to_string()))
        }
        let version =
            unsafe { load::<unsafe extern "C" fn() -> u32>(&library, b"uz7_version\0")?() };
        if version < 2606 {
            return Err(Problem::new("engine", "7-Zip 引擎版本低于 26.06。"));
        }
        Ok(Some(Self {
            open: load(&library, b"uz7_open\0")?,
            close: load(&library, b"uz7_close\0")?,
            count: load(&library, b"uz7_count\0")?,
            meta: load(&library, b"uz7_meta\0")?,
            extract: load(&library, b"uz7_extract\0")?,
            version,
            _library: library,
        }))
    }
}

pub struct Spec {
    candidates: &'static [(u8, &'static str)],
    family: VolumeFamily,
    split: bool,
}

impl Spec {
    pub fn by_content(source: &Path, header: &[u8], use_rar: bool) -> Option<Self> {
        let (candidates, family): (&'static [(u8, &'static str)], _) =
            if header.starts_with(b"Rar!\x1a\x07\x01\x00") {
                (&[(0xcc, "RAR5")], VolumeFamily::Rar)
            } else if header.starts_with(b"Rar!\x1a\x07\x00") || header.starts_with(b"RE~^") {
                (&[(0x03, "RAR")], VolumeFamily::Rar)
            } else if source.extension().is_some_and(|ext| ext == "001")
                && crate::zip_scan::starts_zip(header)
            {
                (&[(0x01, "ZIP")], VolumeFamily::Split)
            } else {
                let candidates: &'static [(u8, &'static str)] = match header {
                    h if h.starts_with(b"7z\xbc\xaf\x27\x1c") => &[(0x07, "7z")],
                    h if h.starts_with(b"ITSF\x03\0\0\0") => &[(0xe9, "CHM")],
                    h if h.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") => {
                        &[(0xe5, "OLE/Compound")]
                    }
                    h if h.starts_with(b"MSWIM\0\0\0") => &[(0xe6, "WIM")],
                    h if h.starts_with(b"vhdxfile") => &[(0xc4, "VHDX")],
                    h if h.starts_with(b"QFI\xfb") => &[(0xca, "QCOW")],
                    _ => return None,
                };
                (candidates, VolumeFamily::None)
            };
        if matches!(family, VolumeFamily::Rar) && !use_rar {
            return None;
        }
        Some(Self::new(candidates, family, &Self::name(source)))
    }

    fn name(source: &Path) -> String {
        source
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
    }

    fn new(candidates: &'static [(u8, &'static str)], family: VolumeFamily, name: &str) -> Self {
        let split = name.ends_with(".001");
        Self {
            candidates,
            split,
            family: if split { VolumeFamily::Split } else { family },
        }
    }

    pub fn split_zip(source: &Path) -> Option<Self> {
        let disks = crate::volumes::zip_disk_count(source)?;
        Some(Self {
            candidates: &[(0x01, "ZIP")],
            family: VolumeFamily::ZipDisks(disks),
            split: false,
        })
    }

    pub fn self_extracting() -> Self {
        Self::new(
            &[
                (0x09, "NSIS"),
                (0x07, "7z SFX"),
                (0xcc, "RAR5 SFX"),
                (0x03, "RAR SFX"),
            ],
            VolumeFamily::None,
            "",
        )
    }

    pub fn detect(source: &Path, use_rar: bool) -> Result<Option<Self>> {
        let mut file = open_regular(source)?;
        let mut signature = [0; 8];
        let count = file.read(&mut signature)?;
        Ok(Self::split_zip(source)
            .or_else(|| Self::by_content(source, &signature[..count], use_rar))
            .or_else(|| Self::by_name(source, use_rar)))
    }

    pub fn by_name(source: &Path, use_rar: bool) -> Option<Self> {
        let name = Self::name(source);
        let split = name.ends_with(".001");
        let base = if split {
            &name[..name.len() - 4]
        } else {
            &name
        };
        let suffix = base.rsplit_once('.').map_or("", |(_, suffix)| suffix);
        let (candidates, family): (&'static [(u8, &'static str)], _) = if suffix == "rar" {
            if !use_rar {
                return None;
            }
            (&[(0xcc, "RAR5"), (0x03, "RAR")], VolumeFamily::Rar)
        } else {
            let candidates: &'static [(u8, &'static str)] = match suffix {
                "7z" => &[(0x07, "7z")],
                "zip" | "zipx" if split => &[(0x01, "ZIP")],
                "arj" => &[(0x04, "ARJ")],
                "chm" | "chw" | "chi" | "chq" => &[(0xe9, "CHM")],
                "hxs" | "hxi" | "hxr" | "hxq" | "hxw" => &[(0xce, "HXS")],
                "msi" | "msp" | "doc" | "xls" | "ppt" => &[(0xe5, "OLE/Compound")],
                "nsis" => &[(0x09, "NSIS")],
                "dmg" => &[(0xe4, "DMG")],
                "apfs" => &[(0xc3, "APFS")],
                "hfs" | "hfsplus" => &[(0xe3, "HFS")],
                "iso" | "udf" => &[(0xe0, "UDF"), (0xe7, "ISO9660")],
                "wim" | "swm" | "esd" => &[(0xe6, "WIM")],
                "vhd" => &[(0xdc, "VHD")],
                "vhdx" => &[(0xc4, "VHDX")],
                "vmdk" => &[(0xc8, "VMDK")],
                "vdi" => &[(0xc9, "VDI")],
                "qcow" | "qcow2" => &[(0xca, "QCOW")],
                "squashfs" | "sqfs" => &[(0xd2, "SquashFS")],
                "cramfs" => &[(0xd3, "CramFS")],
                "gpt" => &[(0xcb, "GPT")],
                "mbr" => &[(0xdb, "MBR")],
                "ntfs" => &[(0xd9, "NTFS")],
                "fat" => &[(0xda, "FAT")],
                "ext" | "ext2" | "ext3" | "ext4" => &[(0xc7, "EXT")],
                "img" => &[
                    (0xda, "FAT"),
                    (0xd9, "NTFS"),
                    // An explicitly named EXT image can still be opened on demand.
                    // CVE-2026-17606 has no confirmed fixed upstream revision.
                    (0xcb, "GPT"),
                    (0xdb, "MBR"),
                ],
                "hex" | "ihex" => &[(0xcd, "Intel HEX")],
                "scap" | "uefif" => &[(0xd0, "UEFI")],
                "uefi" | "rom" => &[(0xd1, "UEFI")],
                "lzma86" => &[(0x0b, "LZMA86")],
                "ppmd" => &[(0x0d, "PPMd")],
                _ => return None,
            };
            (candidates, VolumeFamily::None)
        };
        Some(Self::new(candidates, family, &name))
    }
}

pub fn input_paths(source: &Path) -> Result<Vec<PathBuf>> {
    use std::fs;
    let metadata = fs::symlink_metadata(source)?;
    if !metadata.is_file() || crate::paths::is_redirected(&metadata) {
        return Err(Problem::new("io", "请选择普通文件。"));
    }
    let canonical = fs::canonicalize(source)?;
    let mut result = vec![canonical.clone()];
    if let Some(spec) = Spec::detect(&canonical, true)?
        && !matches!(spec.family, VolumeFamily::None)
        && let Some(directory) = canonical.parent()
        && let Some(source_name) = canonical.file_name().and_then(|p| p.to_str())
    {
        if matches!(spec.family, VolumeFamily::ZipDisks(count) if count > crate::model::MAX_VOLUMES as u32)
        {
            return Err(Problem::new("limit", "分卷超过 128 个。"));
        }
        for item in fs::read_dir(directory)? {
            let item = item?;
            if item.file_type()?.is_file()
                && item
                    .file_name()
                    .to_str()
                    .is_some_and(|name| allowed_volume(source_name, name, spec.family))
            {
                if result.len() == crate::model::MAX_VOLUMES + 2 {
                    return Err(Problem::new("limit", "分卷超过 128 个。"));
                }
                result.push(fs::canonicalize(item.path())?);
            }
        }
        if let VolumeFamily::ZipDisks(count) = spec.family {
            for index in 1..count {
                if !result.iter().any(|path| {
                    path.extension()
                        .and_then(|ext| ext.to_str())
                        .and_then(crate::volumes::zip_disk_index)
                        == Some(index)
                }) {
                    let missing = source.with_extension(format!("z{index:02}"));
                    return Err(Problem::new(
                        "archive",
                        format!(
                            "分卷不完整，同目录缺少「{}」。",
                            missing.file_name().unwrap_or_default().to_string_lossy()
                        ),
                    ));
                }
            }
        }
    }
    Ok(result)
}

pub struct Archive<'a> {
    engine: &'a Engine,
    handle: Handle,
    _volume: Box<Mutex<VolumeState>>,
    _name: Vec<Wide>,
    password: Zeroizing<Vec<Wide>>,
    pub format: &'static str,
    bytes: u64,
}

impl<'a> Archive<'a> {
    pub fn open(
        engine: &'a Engine,
        source: &Path,
        spec: &Spec,
        password: Option<&str>,
    ) -> Result<Self> {
        let name_str = source
            .file_name()
            .and_then(|p| p.to_str())
            .ok_or_else(|| Problem::new("unsafe_path", "来源文件名无法转换为 Unicode。"))?;
        let name = encode(name_str);
        let password = Zeroizing::new(password.map(encode).unwrap_or_default());
        let pass_ptr = if password.is_empty() {
            ptr::null()
        } else {
            password.as_ptr()
        };
        let mut volume = Box::new(Mutex::new(VolumeState {
            source: source.to_owned(),
            family: spec.family,
            read: HashMap::new(),
            problem: None,
        }));
        let mut last = failure(1);
        for (id, format) in spec.candidates {
            volume
                .get_mut()
                .map_err(|_| Problem::new("archive", "分卷信息无法读取。"))?
                .read
                .clear();
            let input = Input::from_file(open_regular(source)?)?;
            let bytes = input.length;
            let callbacks = Volume {
                context: (&mut *volume as *mut Mutex<VolumeState>).cast(),
                open: open_volume,
            };
            let mut status = 0;
            let handle = unsafe {
                (engine.open)(
                    input,
                    callbacks,
                    name.as_ptr(),
                    pass_ptr,
                    *id,
                    u8::from(spec.split),
                    &mut status,
                )
            };
            if !handle.is_null() {
                return Ok(Self {
                    engine,
                    handle,
                    _volume: volume,
                    _name: name,
                    password,
                    format,
                    bytes,
                });
            }
            if let Some(problem) = volume.get_mut().ok().and_then(|v| v.problem.take()) {
                return Err(problem);
            }
            last = failure(status);
            if status == 2 {
                return Err(last);
            }
        }
        Err(last)
    }

    pub fn volume_count(&self) -> Option<usize> {
        self._volume.lock().ok().map(|v| 1 + v.read.len())
    }

    pub fn archive_bytes(&self) -> u64 {
        self._volume
            .lock()
            .map(|v| {
                v.read
                    .values()
                    .fold(self.bytes, |sum, n| sum.saturating_add(*n))
            })
            .unwrap_or(self.bytes)
    }

    pub fn version(&self) -> String {
        format!(
            "7-Zip {}.{:02}",
            self.engine.version / 100,
            self.engine.version % 100
        )
    }

    pub fn entries(&self) -> Result<Vec<Entry>> {
        let count = unsafe { (self.engine.count)(self.handle) } as usize;
        if count > MAX_ENTRIES {
            return Err(Problem::new("limit", "归档条目超过 100,000 项。"));
        }
        let mut entries = Vec::with_capacity(count);
        let mut path_bytes = 0;
        let mut raw = [0; MAX_PATH];
        for id in 0..count {
            let mut meta = Meta {
                size: 0,
                modified: 0,
                flags: 0,
                length: 0,
            };
            let status = unsafe {
                (self.engine.meta)(
                    self.handle,
                    id as u32,
                    raw.as_mut_ptr(),
                    raw.len() as u32,
                    &mut meta,
                )
            };
            if status != 0 {
                return Err(failure(status));
            }
            let raw = decode(&raw[..(meta.length as usize).min(raw.len())]);
            let path = raw.as_deref().map_or_else(
                || Err(Problem::new("unsafe_path", "文件名编码无效")),
                |path| {
                    if meta.flags & 1 != 0 && matches!(path, "." | "./") {
                        Ok(String::new())
                    } else {
                        archive_path(path)
                    }
                },
            );
            let blocked = if meta.length as usize > MAX_PATH {
                Some("路径长度超限".into())
            } else if meta.flags & 2 != 0 {
                Some("链接、备用数据流或特殊文件".into())
            } else {
                path.as_ref().err().map(|e| e.message.clone())
            };
            let kind = if blocked.is_some() {
                Kind::Blocked
            } else if meta.flags & 1 != 0 {
                Kind::Directory
            } else {
                Kind::File
            };
            let path = path.unwrap_or_else(|_| raw.unwrap_or_default());
            path_bytes += path.len();
            if path_bytes > 24 * 1024 * 1024 {
                return Err(Problem::new("limit", "归档文件名总长度超限。"));
            }
            entries.push(Entry {
                id,
                path,
                kind,
                blocked,
                size: (meta.flags & 8 != 0).then_some(meta.size),
                modified: (meta.flags & 16 != 0).then_some(meta.modified),
                encrypted: meta.flags & 4 != 0,
            });
        }
        Ok(entries)
    }

    pub fn extract(&self, indices: &[u32], sink: &mut dyn Sink) -> Result<()> {
        let mut state = Mutex::new(OutputState { sink, error: None });
        let output = Output {
            context: (&mut state as *mut Mutex<OutputState<'_>>).cast(),
            begin,
            write,
            end,
        };
        let password = if self.password.is_empty() {
            ptr::null()
        } else {
            self.password.as_ptr()
        };
        let status = unsafe {
            (self.engine.extract)(
                self.handle,
                indices.as_ptr(),
                indices.len() as u32,
                output,
                password,
            )
        };
        if let Some(error) = state.into_inner().ok().and_then(|s| s.error) {
            return Err(error);
        }
        if status == 0 {
            Ok(())
        } else {
            Err(failure(status))
        }
    }
}

impl Drop for Archive<'_> {
    fn drop(&mut self) {
        unsafe {
            (self.engine.close)(self.handle);
        }
    }
}
