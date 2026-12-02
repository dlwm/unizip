use super::{Archive, Engine, Handle, Input, Spec, Wide, encode, seek_from};
use crate::{
    model::{Kind, MAX_OUTPUT, Problem, Result},
    paths::{is_redirected, open_regular},
};
use std::{
    fs::{self, Metadata},
    io::{Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

pub struct CreateItem {
    pub source: PathBuf,
    pub path: String,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

impl CreateItem {
    pub(crate) fn changed(&self) -> Problem {
        Problem::new("changed", format!("文件在压缩期间发生变化：{}", self.path))
    }

    pub(crate) fn matches(&self, meta: &Metadata) -> bool {
        !is_redirected(meta)
            && match self.size {
                Some(size) => meta.is_file() && meta.len() == size,
                None => meta.is_dir(),
            }
            && self.modified == meta.modified().ok()
    }
}

fn filetime(modified: SystemTime) -> Option<u64> {
    let epoch = 116_444_736_000_000_000i128;
    let ticks = |duration: std::time::Duration| {
        i128::from(duration.as_secs()) * 10_000_000 + i128::from(duration.subsec_nanos() / 100)
    };
    u64::try_from(match modified.duration_since(UNIX_EPOCH) {
        Ok(duration) => epoch + ticks(duration),
        Err(before) => epoch - ticks(before.duration()),
    })
    .ok()
}

#[repr(C)]
struct Item {
    path: *const Wide,
    size: u64,
    mtime: u64,
    directory: u32,
}

#[repr(C)]
struct Callbacks {
    context: Handle,
    open: unsafe extern "C" fn(Handle, u32, *mut Input) -> i32,
    progress: unsafe extern "C" fn(Handle, u64) -> i32,
    write: unsafe extern "C" fn(Handle, *const u8, u32) -> i32,
    seek: unsafe extern "C" fn(Handle, i64, u32, *mut u64) -> i32,
    resize: unsafe extern "C" fn(Handle, u64) -> i32,
}

type CreateFn = unsafe extern "C" fn(*const Item, u32, *const Wide, u8, u8, Callbacks) -> i32;
type Progress<'a> = dyn FnMut(usize, u64, &str) -> Result<()> + Send + 'a;
const MAX_ARCHIVE: u64 = MAX_OUTPUT + 1024 * 1024 * 1024;

struct State<'a> {
    items: &'a [CreateItem],
    update: &'a mut Progress<'a>,
    file: crate::jobs::budget::Output,
    position: u64,
    length: u64,
    files: usize,
    current: Option<usize>,
    problem: Option<Problem>,
}

fn callback(context: Handle, call: impl FnOnce(&mut State<'_>) -> Result<()>) -> i32 {
    let mutex = unsafe { &*context.cast::<Mutex<State<'_>>>() };
    let Ok(mut state) = mutex.lock() else {
        return -1;
    };
    if state.problem.is_some() {
        return -1;
    }
    match call(&mut state) {
        Ok(()) => 0,
        Err(error) => {
            state.problem = Some(error);
            -1
        }
    }
}

unsafe extern "C" fn open(context: Handle, index: u32, output: *mut Input) -> i32 {
    callback(context, |state| {
        let index = index as usize;
        let item = state
            .items
            .get(index)
            .ok_or_else(|| Problem::new("engine", "压缩引擎返回了无效的文件编号。"))?;
        let file = open_regular(&item.source)?;
        let metadata = file.metadata()?;
        if !item.matches(&metadata) {
            return Err(item.changed());
        }
        unsafe {
            output.write(Input::exact(file, metadata.len()));
        }
        state.files += 1;
        state.current = Some(index);
        Ok(())
    })
}

unsafe extern "C" fn progress(context: Handle, bytes: u64) -> i32 {
    callback(context, |state| {
        let name = state
            .current
            .map_or("", |index| state.items[index].path.as_str());
        (state.update)(state.files, bytes, name)
    })
}

fn output_limit() -> Problem {
    Problem::new("limit", "压缩包大小超过允许的范围。")
}

unsafe extern "C" fn write(context: Handle, data: *const u8, size: u32) -> i32 {
    if size == 0 {
        return 0;
    }
    if data.is_null() || size > isize::MAX as u32 {
        return -1;
    }
    callback(context, |state| {
        let end = state.position.saturating_add(u64::from(size));
        if end > MAX_ARCHIVE {
            return Err(output_limit());
        }
        let bytes = unsafe { std::slice::from_raw_parts(data, size as usize) };
        state.file.write_all(bytes)?;
        state.position = end;
        state.length = state.length.max(end);
        Ok(())
    })
}

unsafe extern "C" fn seek(context: Handle, offset: i64, origin: u32, output: *mut u64) -> i32 {
    callback(context, |state| {
        let relative = |base: u64| base.checked_add_signed(offset);
        let actual = match seek_from(offset, origin) {
            Some(SeekFrom::Start(absolute)) => Some(absolute),
            Some(SeekFrom::Current(_)) => relative(state.position),
            Some(SeekFrom::End(_)) => relative(state.length),
            None => None,
        }
        .filter(|value| *value <= MAX_ARCHIVE)
        .ok_or_else(output_limit)?;
        state.position = state.file.seek(SeekFrom::Start(actual))?;
        unsafe {
            *output = state.position;
        }
        Ok(())
    })
}

unsafe extern "C" fn resize(context: Handle, size: u64) -> i32 {
    callback(context, |state| {
        if size > MAX_ARCHIVE {
            return Err(output_limit());
        }
        state.file.set_len(size)?;
        state.length = size;
        Ok(())
    })
}

pub fn create(
    engine: &Engine,
    path: &Path,
    items: &[CreateItem],
    password: &str,
    level: u8,
    encrypt_names: bool,
    update: &mut Progress<'_>,
) -> Result<()> {
    let create = unsafe { engine._library.get::<CreateFn>(b"uz7_create\0") }.map_err(|_| {
        Problem::new(
            "engine",
            "当前 7-Zip 引擎缺少加密压缩接口。请使用 UniZip 附带的引擎。",
        )
    })?;
    let password_wide = Zeroizing::new(encode(password));
    let names: Vec<Vec<Wide>> = items.iter().map(|item| encode(&item.path)).collect();
    let inputs: Vec<Item> = items
        .iter()
        .zip(&names)
        .map(|(item, name)| Item {
            path: name.as_ptr(),
            size: item.size.unwrap_or(0),
            mtime: item.modified.and_then(filetime).unwrap_or(0),
            directory: u32::from(item.size.is_none()),
        })
        .collect();
    {
        let mut state = Mutex::new(State {
            items,
            update,
            file: crate::jobs::budget::Output::new(path)?,
            position: 0,
            length: 0,
            files: 0,
            current: None,
            problem: None,
        });
        let callbacks = Callbacks {
            context: (&mut state as *mut Mutex<State<'_>>).cast(),
            open,
            progress,
            write,
            seek,
            resize,
        };
        let rc = unsafe {
            create(
                inputs.as_ptr(),
                inputs.len() as u32,
                password_wide.as_ptr(),
                level,
                u8::from(encrypt_names),
                callbacks,
            )
        };
        let state = state
            .into_inner()
            .map_err(|_| Problem::new("engine", "压缩进程状态异常。"))?;
        if let Some(error) = state.problem {
            return Err(error);
        }
        if rc != 0 {
            return Err(Problem::new(
                "archive",
                "7z 加密压缩失败。请检查来源文件和目标磁盘。",
            ));
        }
        state.file.sync_all()?;
    }
    for item in items {
        if !item.matches(&fs::symlink_metadata(&item.source)?) {
            return Err(item.changed());
        }
    }

    let spec = Spec::detect(path, false)?
        .ok_or_else(|| Problem::new("archive", "压缩引擎没有生成有效的 7z。"))?;
    let without_password = Archive::open(engine, path, &spec, None);
    match without_password {
        Ok(_) if !encrypt_names => {}
        Err(error) if encrypt_names && error.code == "password" => {}
        _ => return Err(Problem::new("archive", "7z 文件名加密校验未通过。")),
    }
    let archive = Archive::open(engine, path, &spec, Some(password))?;
    let mut expected: std::collections::HashMap<_, _> = items
        .iter()
        .map(|item| (item.path.as_str(), item.size))
        .collect();
    for entry in archive.entries()? {
        let valid = match expected.remove(entry.path.as_str()) {
            Some(None) => entry.kind == Kind::Directory,
            Some(Some(size)) => {
                entry.kind == Kind::File
                    && entry.size == Some(size)
                    && (size == 0 || entry.encrypted)
            }
            None => false,
        };
        if !valid {
            return Err(Problem::new(
                "archive",
                format!("7z 条目的属性或加密标记与压缩设置不符：{}", entry.path),
            ));
        }
    }
    if !expected.is_empty() {
        return Err(Problem::new("archive", "7z 内容加密校验未通过。"));
    }
    Ok(())
}
