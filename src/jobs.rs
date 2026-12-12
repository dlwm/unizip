pub(crate) mod budget;
mod convert;
mod embedded_zip;
mod extract_layout;
mod inspect;
mod merge;
mod preview;
mod revise;
pub(crate) mod sources;
mod split;
mod zip_comment;

use crate::{
    codec::{Api, Reader, Writer},
    model::{
        self, ArchiveStamp, BatchItem, BatchResult, Conversion, CreateSettings, Edit,
        EmbeddedTarget, Encoding, Entry, Event, ExtractionLayout, ExtractionPlacement, Format,
        Kind, Listing, MergeConflict, Outcome, Problem, Progress, Result, Split, Task, WorkerError,
    },
    paths::{self, PathTree},
    seven, volumes, zip_scan,
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use zeroize::{Zeroize, Zeroizing};

const MAX_PROTOCOL: u64 = 64 * 1024 * 1024;
const MAX_WORKER_TRAFFIC: u64 = 2 * MAX_PROTOCOL;
const MAX_LISTING_PATH_BYTES: usize = 24 * 1024 * 1024;
const MAX_DURATION: Duration = Duration::from_secs(30 * 60);
const MAX_IDLE: Duration = Duration::from_secs(8 * 60);
const MAX_BATCH_DURATION: Duration = Duration::from_secs(2 * 60 * 60);
const MAX_BATCH_OUTPUT: u64 = 2 * model::MAX_OUTPUT;
pub(crate) const WORKER_MEMORY: u64 = 2 * 1024 * 1024 * 1024;
const MAX_PROGRESS_EVENTS: usize = 16_000;
const MAX_PROGRESS_PATH: usize = 2048;
static NATIVE_READS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn native_read(bytes: usize) {
    if bytes != 0 {
        NATIVE_READS.fetch_add(bytes as u64, Ordering::Relaxed);
    }
}

fn send(out: &Mutex<impl Write>, event: Event) -> Result<()> {
    let mut out = out
        .lock()
        .map_err(|_| Problem::new("protocol", "进程输出不可用。"))?;
    serde_json::to_writer(&mut *out, &event)
        .map_err(|e| Problem::new("protocol", e.to_string()))?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}

struct Report<'a, W> {
    out: &'a Mutex<W>,
    last: Instant,
    total_bytes: Option<u64>,
    total_items: Option<usize>,
    extracting: bool,
}

impl<W: Write> Report<'_, W> {
    fn progress(&mut self, files: usize, bytes: u64, path: &str) -> Result<()> {
        if self.last.elapsed() >= Duration::from_millis(140) {
            self.send_progress(files, bytes, path)?;
        }
        Ok(())
    }

    fn send_progress(&mut self, files: usize, bytes: u64, path: &str) -> Result<()> {
        self.last = Instant::now();
        send(
            self.out,
            Event::Progress(Progress {
                files,
                bytes,
                path: path[..path.floor_char_boundary(MAX_PROGRESS_PATH)].to_owned(),
                total_bytes: self.total_bytes,
                volumes: None,
                total_items: self.total_items,
            }),
        )
    }
}

fn list(reader: &mut Reader<'_>, report: &mut Report<'_, impl Write>) -> Result<Outcome> {
    let mut entries = Vec::new();
    let mut editable = true;
    let mut initial_stamp = None;
    let mut bytes = 0u64;
    let mut path_bytes = 0;
    let mut id = 0;
    while let Some(entry) = reader.next(id)? {
        check_entry_count(id)?;
        if id == 0 {
            initial_stamp = reader.zip_stamp();
        }
        id += 1;
        editable &= entry.kind != Kind::Blocked && !entry.encrypted;
        if entry.path.is_empty() && entry.kind == Kind::Directory {
            reader.skip()?;
            continue;
        }
        path_bytes += entry.path.len();
        if path_bytes > MAX_LISTING_PATH_BYTES {
            return Err(Problem::new("limit", "归档文件名总长度超限。"));
        }
        if entry.kind == Kind::File {
            bytes = bytes.saturating_add(entry.size.unwrap_or(0));
        }
        report.progress(entries.len(), 0, &entry.path)?;
        entries.push(entry);
        reader.skip()?;
    }
    if id == 0 {
        initial_stamp = reader.zip_stamp();
    }
    Ok(Outcome::Listing {
        listing: Listing {
            entries,
            format: reader.format()?,
            engine: reader.version(),
            bytes,
            archive_bytes: reader.size(),
            embedded_zip: reader.embedded_zip().cloned(),
            embedded_target: None,
            input_identity: None,
            first_volume: None,
            volume_stem: None,
            editable_zip: if editable && initial_stamp == reader.zip_stamp() {
                initial_stamp
            } else {
                None
            },
        },
    })
}

fn check_entry_count(index: usize) -> Result<()> {
    if index >= model::MAX_ENTRIES {
        return Err(Problem::new("limit", "归档条目超过 100,000 项。"));
    }
    Ok(())
}

fn check_size(file: u64, total: u64) -> Result<()> {
    if file > model::MAX_FILE || total > model::MAX_OUTPUT {
        return Err(Problem::new(
            "limit",
            "数据超出限额（单文件 32 GiB、单次 128 GiB）。",
        ));
    }
    budget::check_data(total)
}

fn timestamp(seconds: i64) -> Option<SystemTime> {
    if seconds >= 0 {
        UNIX_EPOCH.checked_add(Duration::from_secs(seconds as u64))
    } else {
        UNIX_EPOCH.checked_sub(Duration::from_secs(seconds.unsigned_abs()))
    }
}

struct OpenFile {
    entry: Entry,
    file: Option<budget::Output>,
    bytes: u64,
}

struct Contents<'a, 'b, W> {
    stage: Option<&'a Path>,
    selection: Option<HashMap<usize, Entry>>,
    max_bytes: Option<u64>,
    tree: PathTree,
    directory_times: Vec<(PathBuf, SystemTime)>,
    last_parent: Option<PathBuf>,
    report: &'a mut Report<'b, W>,
    active: Option<OpenFile>,
    files: usize,
    bytes: u64,
    skipped: usize,
}

impl<'a, 'b, W: Write> Contents<'a, 'b, W> {
    fn new(
        stage: Option<&'a Path>,
        selection: Option<&[Entry]>,
        max_bytes: Option<u64>,
        report: &'a mut Report<'b, W>,
    ) -> Self {
        Self {
            stage,
            selection: selection.map(|entries| entries.iter().map(|e| (e.id, e.clone())).collect()),
            max_bytes,
            report,
            tree: PathTree::default(),
            directory_times: Vec::new(),
            last_parent: None,
            active: None,
            files: 0,
            bytes: 0,
            skipped: 0,
        }
    }

    fn include(&mut self, entry: &Entry) -> Result<bool> {
        if let Some(selection) = &mut self.selection {
            let Some(expected) = selection.remove(&entry.id) else {
                return Ok(false);
            };
            if &expected != entry {
                return Err(Problem::new(
                    "changed",
                    "归档内容已变化，请重新打开后再选择条目。",
                ));
            }
        }
        if entry.kind == Kind::Blocked {
            self.skipped += 1;
            return Ok(false);
        }
        if root_entry(entry) {
            return Ok(false);
        }
        if self.stage.is_some() {
            self.tree
                .insert(&entry.path, entry.kind == Kind::Directory)?;
        }
        if entry.kind == Kind::Directory {
            if let Some(output) = self
                .stage
                .map(|root| paths::join_archive(root, &entry.path))
            {
                fs::create_dir_all(&output)?;
                if let Some(time) = entry.modified.and_then(timestamp) {
                    self.directory_times.push((output, time));
                }
            }
            return Ok(false);
        }
        if let Some(size) = entry.size {
            check_read_size(size, self.bytes.saturating_add(size), self.max_bytes)?;
        }
        Ok(true)
    }

    fn open(&mut self, entry: Entry) -> Result<()> {
        if self.active.is_some() {
            return Err(Problem::new("archive", "归档引擎返回了重叠数据流。"));
        }
        let output = self
            .stage
            .map(|root| paths::join_archive(root, &entry.path));
        let file = if let Some(path) = &output {
            let parent = path
                .parent()
                .ok_or_else(|| Problem::new("io", "无效的输出目录。"))?;
            if self.last_parent.as_deref() != Some(parent) {
                fs::create_dir_all(parent)?;
                self.last_parent = Some(parent.to_owned());
            }
            Some(budget::Output::new(path)?)
        } else {
            None
        };
        self.active = Some(OpenFile {
            entry,
            file,
            bytes: 0,
        });
        Ok(())
    }

    fn write(&mut self, data: &[u8]) -> Result<()> {
        let active = self
            .active
            .as_mut()
            .ok_or_else(|| Problem::new("archive", "归档数据流缺少条目。"))?;
        active.bytes += data.len() as u64;
        check_read_size(active.bytes, self.bytes + active.bytes, self.max_bytes)?;
        if let Some(file) = &mut active.file {
            file.write_all(data)?;
        }
        self.report
            .progress(self.files, self.bytes + active.bytes, &active.entry.path)
    }

    fn close(&mut self, id: usize) -> Result<()> {
        let active = self
            .active
            .take()
            .filter(|a| a.entry.id == id)
            .ok_or_else(|| Problem::new("archive", "归档数据流与条目不匹配。"))?;
        if active.entry.size.is_some_and(|n| n != active.bytes) {
            return Err(Problem::new("archive", "解压后文件大小与归档记录不符。"));
        }
        if let Some(file) = active.file
            && let Some(time) = active.entry.modified.and_then(timestamp)
        {
            let _ = file.set_modified(time);
        }
        self.bytes += active.bytes;
        self.files += 1;
        self.report
            .progress(self.files, self.bytes, &active.entry.path)
    }

    fn finish(mut self) -> Result<Outcome> {
        if self.active.is_some() {
            return Err(Problem::new("archive", "归档条目数据不完整。"));
        }
        if self.selection.is_some_and(|entries| !entries.is_empty()) {
            return Err(Problem::new("changed", "归档内容已变化，请重新打开。"));
        }
        // Later child writes can change the parent mtime.
        self.directory_times
            .sort_by_key(|(path, _)| std::cmp::Reverse(path.components().count()));
        #[cfg(unix)]
        for (dir, time) in self.directory_times {
            if let Ok(file) = fs::File::open(dir) {
                let _ = file.set_modified(time);
            }
        }
        if self.report.extracting {
            self.report.total_items = Some(self.files);
            self.report.total_bytes = Some(self.bytes);
            self.report.send_progress(self.files, self.bytes, "")?;
        }
        Ok(Outcome::Processed {
            files: self.files,
            bytes: self.bytes,
            skipped: self.skipped,
            path: None,
            archive_bytes: None,
            source_mark_unavailable: false,
        })
    }
}

fn root_entry(entry: &Entry) -> bool {
    entry.path.is_empty() && entry.kind == Kind::Directory
}

fn check_read_size(file: u64, total: u64, max_bytes: Option<u64>) -> Result<()> {
    if max_bytes.is_some_and(|limit| total > limit) {
        return Err(Problem::new("limit", "所选文件的数据量超出本次读取上限。"));
    }
    check_size(file, total)
}

fn process(
    reader: &mut Reader<'_>,
    stage: Option<&Path>,
    selection: Option<&[Entry]>,
    max_bytes: Option<u64>,
    report: &mut Report<'_, impl Write>,
) -> Result<Outcome> {
    if report.extracting {
        let totals = match selection {
            Some(entries) => Some((
                entries.len(),
                entries.iter().try_fold(0u64, |n, e| n.checked_add(e.size?)),
            )),
            None => reader.zip_totals(),
        };
        report.total_items = totals.map(|(count, _)| count);
        report.total_bytes = totals
            .and_then(|(_, size)| size)
            .filter(|n| *n <= model::MAX_OUTPUT);
        report.send_progress(0, 0, "")?;
    }
    let mut contents = Contents::new(stage, selection, max_bytes, report);
    let mut buffer = vec![0; 512 * 1024];
    let mut id = 0;
    while let Some(entry) = reader.next(id)? {
        check_entry_count(id)?;
        if contents.include(&entry)? {
            contents.open(entry)?;
            loop {
                let count = reader.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                contents.write(&buffer[..count])?;
            }
            contents.close(id)?;
        } else {
            // ZIP's directory counts every record. Remove skipped records from
            // the remaining work once the decoder has classified them.
            if selection.is_none() && contents.report.extracting {
                contents.report.total_items =
                    contents.report.total_items.map(|n| n.saturating_sub(1));
                contents.report.total_bytes = contents
                    .report
                    .total_bytes
                    .and_then(|n| n.checked_sub(entry.size.unwrap_or(0)));
            }
            reader.skip()?;
        }
        id += 1;
    }
    reader.format()?;
    contents.finish()
}

struct SevenSink<'a, 'b, W> {
    contents: Contents<'a, 'b, W>,
    entries: HashMap<u32, Entry>,
}

impl<W: Write + Send> seven::Sink for SevenSink<'_, '_, W> {
    fn begin(&mut self, index: u32) -> Result<()> {
        let entry = self
            .entries
            .remove(&index)
            .ok_or_else(|| Problem::new("archive", "归档数据流包含未选择的条目。"))?;
        self.contents.open(entry)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.contents.write(bytes)
    }

    fn end(&mut self, index: u32) -> Result<()> {
        self.contents.close(index as usize)
    }
}

fn process_seven(
    archive: &seven::Archive<'_>,
    stage: Option<&Path>,
    selection: Option<&[Entry]>,
    max_bytes: Option<u64>,
    report: &mut Report<'_, impl Write + Send>,
) -> Result<Outcome> {
    let mut contents = Contents::new(stage, selection, max_bytes, report);
    let mut entries = HashMap::new();
    let mut indices = Vec::new();
    for entry in archive.entries()? {
        if contents.include(&entry)? {
            indices.push(entry.id as u32);
            entries.insert(entry.id as u32, entry);
        }
    }
    let volumes = archive.volume_count().filter(|n| *n > 1);
    if contents.report.extracting {
        contents.report.total_items = Some(entries.len());
        contents.report.total_bytes = entries
            .values()
            .try_fold(0u64, |n, e| n.checked_add(e.size?))
            .filter(|n| *n <= model::MAX_OUTPUT);
    }
    if volumes.is_some() || contents.report.extracting {
        send(
            contents.report.out,
            Event::Progress(Progress {
                files: 0,
                bytes: 0,
                path: String::new(),
                volumes,
                total_items: contents.report.total_items,
                total_bytes: contents.report.total_bytes,
            }),
        )?;
    }
    let mut sink = SevenSink { contents, entries };
    archive.extract(&indices, &mut sink)?;
    if !sink.entries.is_empty() {
        return Err(Problem::new("archive", "有归档条目未完成校验。"));
    }
    sink.contents.finish()
}

fn listing_seven(archive: &seven::Archive<'_>) -> Result<Outcome> {
    let entries: Vec<_> = archive
        .entries()?
        .into_iter()
        .filter(|entry| !root_entry(entry))
        .collect();
    let bytes = entries
        .iter()
        .filter(|e| e.kind == Kind::File)
        .fold(0u64, |sum, e| sum.saturating_add(e.size.unwrap_or(0)));
    Ok(Outcome::Listing {
        listing: Listing {
            entries,
            format: archive.format.into(),
            engine: archive.version(),
            bytes,
            archive_bytes: archive.archive_bytes(),
            editable_zip: None,
            first_volume: None,
            volume_stem: None,
            embedded_zip: None,
            embedded_target: None,
            input_identity: None,
        },
    })
}

#[derive(Clone, Copy)]
enum ReadAction<'a> {
    List,
    Files {
        stage: Option<&'a Path>,
        selection: Option<&'a [Entry]>,
        max_bytes: Option<u64>,
    },
    Preview(&'a Entry),
}

fn reading(
    source: &Path,
    encoding: Encoding,
    passwords: &[String],
    embedded: Option<&EmbeddedTarget>,
    action: ReadAction<'_>,
    report: &mut Report<'_, impl Write + Send>,
) -> Result<Outcome> {
    model::validate_passwords(passwords)?;
    let mut file = paths::open_regular(source)?;
    let mut header = [0; 14];
    let length = file.read(&mut header)?;
    let header = &header[..length];
    let starts_zip = zip_scan::starts_zip(header);
    if embedded.is_none()
        && starts_zip
        && source
            .extension()
            .and_then(|ext| ext.to_str())
            .and_then(volumes::zip_disk_index)
            .is_some()
    {
        // A streaming reader can extract early files from a lone .z01. Require the
        // directory-bearing ZIP unless this part has its own complete directory.
        let len = file.metadata()?.len();
        if !zip_scan::ends_numbered_set(&mut file, len, 0)? {
            return Err(Problem::new(
                "archive",
                format!(
                    "请补齐同目录的「{}」及其分卷后重试。",
                    source
                        .with_extension("zip")
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                ),
            ));
        }
        file.rewind()?;
    }
    // RAR5 names are UTF-8. RAR4 encrypted headers require the bundled decoder
    // even when a legacy filename encoding was selected for browsing.
    let use_rar = matches!(encoding, Encoding::Auto)
        || header.starts_with(b"Rar!\x1a\x07\x01\x00")
        || (header.starts_with(b"Rar!\x1a\x07\x00")
            && header.get(9) == Some(&0x73)
            && header.get(10).is_some_and(|flags| flags & 0x80 != 0));
    if embedded.is_none()
        && let Some(spec) = seven::Spec::split_zip(source)
            .or_else(|| seven::Spec::by_content(source, header, use_rar))
        && let Some(engine) = seven::Engine::load()?
        && let Some(outcome) = read_seven(&engine, source, &spec, passwords, action, report, false)?
    {
        return Ok(outcome);
    }
    let api = Api::new()?;
    if embedded.is_none() {
        // Seekable ZIP bids by its footer and can mistake stored inner ZIPs
        // for the outer TAR or another archive. Try the leading formats first.
        let mut reader = Reader::open_file(
            &api,
            source,
            file.try_clone()?,
            encoding,
            passwords,
            starts_zip,
            None,
        )?;
        if starts_zip || reader.recognize()? {
            return read_libarchive(&mut reader, action, report);
        }
        drop(reader);

        let hint = if header.starts_with(b"MZ") {
            Some(seven::Spec::self_extracting())
        } else {
            seven::Spec::by_name(source, use_rar)
        };
        if let Some(spec) = hint
            && let Some(engine) = seven::Engine::load()?
            && let Some(outcome) =
                read_seven(&engine, source, &spec, passwords, action, report, true)?
        {
            return Ok(outcome);
        }
    }
    let before = file.metadata()?;
    let source_stamp = zip_scan::source(&file, &before).ok();
    let payload = if let Some(target) = embedded {
        if source_stamp.as_ref() != Some(&target.source) {
            return Err(zip_scan::changed());
        }
        zip_scan::selected(&mut file, before.len(), target)?
    } else {
        zip_scan::find(&mut file, before.len(), |bytes| {
            report.progress(0, bytes, "正在扫描内嵌 ZIP")
        })?
        .ok_or_else(|| Problem::new("archive", "无法识别归档格式或文件已损坏。"))?
    };
    let target = source_stamp.as_ref().map(|stamp| payload.target(stamp));
    let mut reader = Reader::open_file(
        &api,
        source,
        file.try_clone()?,
        encoding,
        passwords,
        true,
        Some(payload),
    )?;
    let mut outcome = read_libarchive(&mut reader, action, report)?;
    let after = file.metadata()?;
    if before.len() != after.len() || before.modified()? != after.modified()? {
        return Err(zip_scan::changed());
    }
    if let Some(stamp) = source_stamp {
        verify_embedded_source(source, &stamp)?;
    }
    if let Outcome::Listing { listing } = &mut outcome {
        listing.embedded_target = target;
    }
    Ok(outcome)
}

fn verify_embedded_source(path: &Path, expected: &model::EmbeddedSource) -> Result<()> {
    let current = paths::open_regular(path).map_err(|_| zip_scan::changed())?;
    if zip_scan::source(&current, &current.metadata()?)
        .as_ref()
        .ok()
        != Some(expected)
    {
        return Err(zip_scan::changed());
    }
    Ok(())
}

fn scan_embedded(
    source: &Path,
    embedded: Option<&EmbeddedTarget>,
    report: &mut Report<'_, impl Write>,
) -> Result<Outcome> {
    let mut file = paths::open_regular(source)?;
    let metadata = file.metadata()?;
    let stamp = zip_scan::source(&file, &metadata)?;
    if embedded.is_some_and(|target| target.source != stamp) {
        return Err(zip_scan::changed());
    }
    let (candidates, more) = zip_scan::candidates(&mut file, metadata.len(), &stamp, |bytes| {
        report.progress(0, bytes, "正在扫描内嵌 ZIP")
    })?;
    verify_embedded_source(source, &stamp)?;
    Ok(Outcome::EmbeddedCandidates { candidates, more })
}

fn save_embedded(
    source: &Path,
    target: &EmbeddedTarget,
    stage: &Path,
    report: &mut Report<'_, impl Write>,
) -> Result<Outcome> {
    let mut input = paths::open_regular(source).map_err(|_| zip_scan::changed())?;
    let metadata = input.metadata()?;
    if zip_scan::source(&input, &metadata)? != target.source {
        return Err(zip_scan::changed());
    }
    let payload = zip_scan::selected(&mut input, metadata.len(), target)?;
    if !payload.info.standalone {
        return Err(Problem::new(
            "options",
            "此自解压归档的偏移依赖外层文件。可直接解压其中的文件。",
        ));
    }
    let length = payload.info.end - payload.info.offset;
    if length > model::MAX_OUTPUT {
        return Err(Problem::new("limit", "内嵌 ZIP 超过 128 GiB。"));
    }
    input.seek(SeekFrom::Start(payload.info.offset))?;
    let mut output = budget::Output::new(stage)?;
    embedded_zip::copy_bytes(&mut input, &mut output, length, |copied| {
        report.progress(0, copied, "正在复制内嵌 ZIP")
    })?;
    output.flush()?;
    if zip_scan::source(&input, &input.metadata()?)? != target.source {
        return Err(zip_scan::changed());
    }
    verify_embedded_source(source, &target.source)?;
    Ok(Outcome::Processed {
        files: payload.entries as usize,
        bytes: length,
        skipped: 0,
        path: None,
        archive_bytes: None,
        source_mark_unavailable: false,
    })
}

fn read_libarchive(
    reader: &mut Reader<'_>,
    action: ReadAction<'_>,
    report: &mut Report<'_, impl Write>,
) -> Result<Outcome> {
    match action {
        ReadAction::Files {
            stage,
            selection,
            max_bytes,
        } => process(reader, stage, selection, max_bytes, report),
        ReadAction::Preview(entry) => preview::libarchive(reader, entry),
        ReadAction::List => list(reader, report),
    }
}

fn read_seven(
    engine: &seven::Engine,
    source: &Path,
    spec: &seven::Spec,
    passwords: &[String],
    action: ReadAction<'_>,
    report: &mut Report<'_, impl Write + Send>,
    allow_unrecognized: bool,
) -> Result<Option<Outcome>> {
    let mut candidates = std::iter::once(None)
        .chain(passwords.iter().map(|p| Some(p.as_str())))
        .peekable();
    while let Some(password) = candidates.next() {
        let outcome = match seven::Archive::open(engine, source, spec, password) {
            Ok(archive) => match action {
                ReadAction::List => listing_seven(&archive),
                ReadAction::Files {
                    stage,
                    selection,
                    max_bytes,
                } => process_seven(&archive, stage, selection, max_bytes, report),
                ReadAction::Preview(entry) => preview::seven(&archive, entry),
            },
            Err(error) if allow_unrecognized && password.is_none() && error.code == "archive" => {
                return Ok(None);
            }
            Err(error) => Err(error),
        };
        if matches!(&outcome, Err(error) if error.code == "password") && candidates.peek().is_some()
        {
            if let ReadAction::Files {
                stage: Some(stage), ..
            } = action
            {
                fs::remove_dir_all(stage)?;
                fs::create_dir(stage)?;
            }
            continue;
        }
        return outcome.map(Some);
    }
    unreachable!("the first attempt does not need a password");
}

struct WriteEntries<'a, 'b, W> {
    writer: Writer<'a>,
    report: &'a mut Report<'b, W>,
    tree: PathTree,
    buffer: Vec<u8>,
    files: usize,
    entries: usize,
    bytes: u64,
}

impl<'a, 'b, W: Write> WriteEntries<'a, 'b, W> {
    fn new(writer: Writer<'a>, report: &'a mut Report<'b, W>) -> Self {
        Self {
            writer,
            report,
            tree: PathTree::default(),
            buffer: vec![0; 512 * 1024],
            files: 0,
            entries: 0,
            bytes: 0,
        }
    }

    fn write(
        &mut self,
        path: &str,
        size: Option<u64>,
        modified: Option<SystemTime>,
        mut read: impl FnMut(&mut [u8]) -> Result<usize>,
    ) -> Result<()> {
        check_entry_count(self.entries)?;
        let name = paths::archive_path(path)?;
        if let Some(size) = size {
            check_size(size, self.bytes.saturating_add(size))?;
        }
        self.tree.insert(&name, size.is_none())?;
        self.writer
            .header(&name, size.is_none(), size.unwrap_or(0), modified)?;
        if let Some(size) = size {
            let mut produced = 0;
            loop {
                let count = read(&mut self.buffer)?;
                if count == 0 {
                    break;
                }
                produced += count as u64;
                if produced > size {
                    return Err(Problem::new(
                        "changed",
                        format!("文件大小与读取记录不符：{name}"),
                    ));
                }
                self.writer.write(&self.buffer[..count])?;
                self.report
                    .progress(self.files, self.bytes + produced, &name)?;
            }
            if produced != size {
                return Err(Problem::new(
                    "changed",
                    format!("文件大小与读取记录不符：{name}"),
                ));
            }
            self.bytes += produced;
            self.files += 1;
        }
        self.writer.finish_entry()?;
        self.entries += 1;
        self.report.progress(self.files, self.bytes, &name)
    }

    fn add_local(&mut self, roots: Vec<PathBuf>, directory: &str) -> Result<()> {
        let initial = self.entries;
        visit_local(roots, directory, initial, false, |path, name, meta| {
            if meta.is_dir() {
                self.write(name, None, meta.modified().ok(), |_| Ok(0))
            } else {
                self.write_local_file(path, name, None)
            }
        })?;
        if self.entries == initial {
            return Err(Problem::new("options", "没有可加入的文件或文件夹。"));
        }
        Ok(())
    }

    fn write_local_file(
        &mut self,
        path: &Path,
        name: &str,
        planned: Option<&seven::CreateItem>,
    ) -> Result<()> {
        let mut file = paths::open_regular(path)?;
        let meta = file.metadata()?;
        if let Some(item) = planned
            && !item.matches(&meta)
        {
            return Err(item.changed());
        }
        self.write(name, Some(meta.len()), meta.modified().ok(), |out| {
            Ok(file.read(out)?)
        })?;
        if file.metadata()?.modified().ok() != meta.modified().ok() {
            return Err(Problem::new(
                "changed",
                format!("文件在压缩期间发生变化：{name}"),
            ));
        }
        Ok(())
    }

    fn finish(self) -> Result<Outcome> {
        self.writer.finish()?;
        Ok(Outcome::Processed {
            files: self.files,
            bytes: self.bytes,
            skipped: 0,
            path: None,
            archive_bytes: None,
            source_mark_unavailable: false,
        })
    }
}

fn visit_local(
    roots: Vec<PathBuf>,
    directory: &str,
    mut seen: usize,
    source_delivery: bool,
    mut visit: impl FnMut(&Path, &str, fs::Metadata) -> Result<()>,
) -> Result<()> {
    let mut stack: Vec<_> = roots
        .into_iter()
        .rev()
        // A trailing separator can make symlink_metadata follow a directory link.
        .map(|path| (path.components().as_path().to_owned(), directory.to_owned()))
        .collect();
    while let Some((path, parent_name)) = stack.pop() {
        check_entry_count(seen)?;
        seen += 1;
        let meta = fs::symlink_metadata(&path)?;
        if !paths::is_local_archive_source(&meta) {
            continue;
        }
        let part = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Problem::new("unsafe_path", "来源文件名无法转换为 Unicode。"))?;
        let part = archive_component(part)?;
        let name = if parent_name.is_empty() {
            part
        } else {
            paths::archive_path(&format!("{parent_name}/{part}"))?
        };
        let directory = meta.is_dir();
        visit(&path, &name, meta)?;
        if directory {
            let mut children = Vec::new();
            for child in fs::read_dir(path)? {
                let child = child?;
                // Filter only descendants. An explicitly selected directory is included.
                if source_delivery
                    && matches!(
                        child.file_name().to_str(),
                        Some(".git" | "node_modules" | "target")
                    )
                    && child.file_type()?.is_dir()
                {
                    continue;
                }
                check_entry_count(seen + stack.len() + children.len())?;
                children.push(child.path());
            }
            children.sort_unstable_by(|a, b| b.file_name().cmp(&a.file_name()));
            stack.extend(children.into_iter().map(|path| (path, name.clone())));
        }
    }
    Ok(())
}

fn create(
    stage: &Path,
    roots: Vec<PathBuf>,
    settings: CreateSettings,
    passwords: &[String],
    report: &mut Report<'_, impl Write + Send>,
) -> Result<Outcome> {
    let CreateSettings {
        format,
        level,
        encrypt_names,
        source_delivery,
    } = settings;
    if roots.is_empty() || roots.len() > model::MAX_ENTRIES || level > 9 || passwords.len() > 1 {
        return Err(Problem::new(
            "options",
            "压缩来源、压缩级别或密码选项无效。",
        ));
    }
    if encrypt_names && !(matches!(format, Format::SevenZip) && passwords.len() == 1) {
        return Err(Problem::new(
            "options",
            "文件名加密需要选择 7z 并设置密码。",
        ));
    }
    if !passwords.is_empty() && !matches!(format, Format::Zip | Format::SevenZip) {
        return Err(Problem::new("options", "密码加密适用于 ZIP 和 7z。"));
    }
    let encrypted_seven = matches!((format, passwords), (Format::SevenZip, [_]));
    let mut items = Vec::new();
    let mut tree = PathTree::default();
    let mut bytes = 0u64;
    let mut files = 0;
    let mut path_bytes = 0;
    visit_local(roots, "", 0, source_delivery, |source, path, meta| {
        let directory = meta.is_dir();
        if encrypted_seven {
            tree.insert(path, directory)?;
            path_bytes += path.len();
            if path_bytes > MAX_LISTING_PATH_BYTES {
                return Err(Problem::new("limit", "归档文件名总长度超限。"));
            }
        }
        if !directory {
            check_size(meta.len(), bytes.saturating_add(meta.len()))?;
            bytes += meta.len();
            files += 1;
        }
        items.push(seven::CreateItem {
            source: source.to_owned(),
            path: path.to_owned(),
            size: (!directory).then_some(meta.len()),
            modified: meta.modified().ok(),
        });
        Ok(())
    })?;
    if items.is_empty() {
        return Err(Problem::new("options", "没有可压缩的文件或文件夹。"));
    }
    report.total_bytes = Some(bytes);
    report.send_progress(0, 0, "")?;
    if let (Format::SevenZip, [password]) = (format, passwords) {
        return create_encrypted_seven(
            stage,
            &items,
            password,
            level,
            encrypt_names,
            (files, bytes),
            report,
        );
    }
    let api = Api::new()?;
    let mut archive =
        WriteEntries::new(Writer::open(&api, stage, format, level, passwords)?, report);
    for item in &items {
        if item.size.is_none() {
            archive.write(&item.path, None, item.modified, |_| Ok(0))?;
        } else {
            archive.write_local_file(&item.source, &item.path, Some(item))?;
        }
    }
    archive.finish()
}

fn create_encrypted_seven(
    stage: &Path,
    items: &[seven::CreateItem],
    password: &str,
    level: u8,
    encrypt_names: bool,
    (files, bytes): (usize, u64),
    report: &mut Report<'_, impl Write + Send>,
) -> Result<Outcome> {
    if !encrypt_names && bytes == 0 {
        return Err(Problem::new(
            "options",
            "所选文件没有数据可加密。请选择非空文件或启用文件名加密。",
        ));
    }
    let engine = seven::Engine::load()?
        .ok_or_else(|| Problem::new("engine", "7z 加密压缩需要 UniZip 附带的 7-Zip 引擎。"))?;
    seven::create(
        &engine,
        stage,
        items,
        password,
        level,
        encrypt_names,
        &mut |files, bytes, path| report.progress(files, bytes, path),
    )?;
    Ok(Outcome::Processed {
        files,
        bytes,
        skipped: 0,
        path: None,
        archive_bytes: None,
        source_mark_unavailable: false,
    })
}

fn archive_component(name: &str) -> Result<String> {
    if name.contains(['/', '\\']) {
        return Err(Problem::new("unsafe_path", "源文件名包含路径分隔符。"));
    }
    paths::archive_path(name)
}

fn save_entry(
    source: &Path,
    encoding: Encoding,
    passwords: &[String],
    entry: &Entry,
    embedded: Option<&EmbeddedTarget>,
    stage: &Path,
    max_bytes: Option<u64>,
    report: &mut Report<'_, impl Write + Send>,
) -> Result<Outcome> {
    if entry.kind != Kind::File {
        return Err(Problem::new("options", "请选择一个普通文件。"));
    }
    let member = paths::archive_path(&entry.path)?;
    let contents = stage.with_file_name("entry");
    fs::create_dir(&contents)?;
    let outcome = reading(
        source,
        encoding,
        passwords,
        embedded,
        ReadAction::Files {
            stage: Some(&contents),
            selection: Some(std::slice::from_ref(entry)),
            max_bytes,
        },
        report,
    )?;
    let Outcome::Processed {
        files: 1,
        bytes,
        skipped: 0,
        ..
    } = &outcome
    else {
        return Err(Problem::new("archive", "无法读取完整文件。"));
    };
    let saved = paths::join_archive(&contents, &member);
    if paths::open_regular(&saved)?.metadata()?.len() != *bytes {
        return Err(Problem::new("archive", "暂存文件大小与读取结果不符。"));
    }
    fs::rename(saved, stage)?;
    Ok(outcome)
}

fn execute(task: Task, report: &mut Report<'_, impl Write + Send>) -> Result<Outcome> {
    match task {
        Task::List {
            source,
            encoding,
            passwords,
            embedded,
        } => {
            let passwords = Zeroizing::new(passwords);
            reading(
                &source,
                encoding,
                &passwords,
                embedded.as_ref(),
                ReadAction::List,
                report,
            )
        }
        Task::Test {
            source,
            encoding,
            passwords,
            selection,
            embedded,
        } => {
            let passwords = Zeroizing::new(passwords);
            reading(
                &source,
                encoding,
                &passwords,
                embedded.as_ref(),
                ReadAction::Files {
                    stage: None,
                    selection: selection.as_deref(),
                    max_bytes: None,
                },
                report,
            )
        }
        Task::Extract {
            source,
            encoding,
            passwords,
            selection,
            stage,
            embedded,
        } => {
            let passwords = Zeroizing::new(passwords);
            reading(
                &source,
                encoding,
                &passwords,
                embedded.as_ref(),
                ReadAction::Files {
                    stage: Some(&stage),
                    selection: selection.as_deref(),
                    max_bytes: None,
                },
                report,
            )
        }
        Task::SaveEntry {
            source,
            encoding,
            entry,
            passwords,
            stage,
            embedded,
            max_bytes,
        } => {
            let passwords = Zeroizing::new(passwords);
            save_entry(
                &source,
                encoding,
                &passwords,
                &entry,
                embedded.as_ref(),
                &stage,
                max_bytes,
                report,
            )
        }
        Task::Preview {
            source,
            encoding,
            passwords,
            entry,
            embedded,
        } => {
            let passwords = Zeroizing::new(passwords);
            reading(
                &source,
                encoding,
                &passwords,
                embedded.as_ref(),
                ReadAction::Preview(&entry),
                report,
            )
        }
        Task::ScanEmbedded { source, embedded } => {
            scan_embedded(&source, embedded.as_ref(), report)
        }
        Task::Inspect {
            source,
            embedded,
            stamp,
            comment,
            digest,
        } => inspect::run(
            &source,
            embedded.as_ref(),
            stamp.as_ref(),
            comment,
            digest,
            report,
        ),
        Task::SaveEmbedded {
            source,
            embedded,
            stage,
        } => save_embedded(&source, &embedded, &stage, report),
        Task::CreateEmbedded {
            carrier,
            archive,
            name,
            stage,
        } => embedded_zip::create(&carrier, &archive, &name, &stage, report),
        Task::RewriteComment {
            source,
            stamp,
            comment,
            stage,
        } => zip_comment::copy(&source, &stamp, &comment, &stage, report),
        Task::Revise {
            source,
            encoding,
            stamp,
            edit,
            stage,
        } => revise::run(
            &Api::new()?,
            &source,
            encoding,
            &stamp,
            edit,
            &stage,
            report,
        ),
        Task::Convert {
            source,
            encoding,
            embedded,
            stage,
            conversion,
            passwords,
        } => {
            let passwords = Zeroizing::new(passwords);
            convert::run(
                &source,
                encoding,
                embedded.as_ref(),
                &stage,
                &conversion,
                &passwords,
                report,
            )
        }
        Task::Create {
            sources,
            stage,
            settings,
            passwords,
            split,
            zip_comment,
        } => {
            let passwords = Zeroizing::new(passwords);
            model::validate_passwords(&passwords)?;
            if let Some(comment) = &zip_comment {
                if !matches!(settings.format, Format::Zip) {
                    return Err(Problem::new("options", "此注释选项仅适用于 ZIP。"));
                }
                zip_comment::validate(comment)?;
            }
            let archive = match &split {
                Some(_) => stage.with_file_name("archive"),
                None => stage.clone(),
            };
            let outcome = create(&archive, sources, settings, &passwords, report)?;
            if let Some(comment) = zip_comment {
                zip_comment::apply_to_created(&archive, comment.as_bytes())?;
            }
            match split {
                Some(split) => {
                    report.total_bytes = None;
                    report.send_progress(0, 0, "正在写入分卷")?;
                    split::write_and_verify(&split, &archive, &stage, &passwords, outcome, report)
                }
                None => Ok(outcome),
            }
        }
    }
}

fn limit_worker() -> Result<()> {
    #[cfg(unix)]
    {
        fn set(resource: libc::c_int, bound: u64) -> Result<()> {
            let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();
            let result = unsafe { libc::getrlimit(resource as _, limit.as_mut_ptr()) };
            if result == 0 {
                let mut limit = unsafe { limit.assume_init() };
                limit.rlim_max = limit.rlim_max.min(bound as _);
                limit.rlim_cur = limit.rlim_cur.min(limit.rlim_max);
                if unsafe { libc::setrlimit(resource as _, &limit) } == 0 {
                    return Ok(());
                }
            }
            Err(Problem::new(
                "sandbox",
                format!("无法配置解码进程资源限制。{}", io::Error::last_os_error()),
            ))
        }
        #[cfg(target_os = "linux")]
        set(libc::RLIMIT_AS as _, WORKER_MEMORY)?;
        // macOS does not support lowering RLIMIT_AS on all supported systems.
        // The parent monitors resident memory there.
        set(libc::RLIMIT_CPU as _, MAX_DURATION.as_secs())?;
    }
    Ok(())
}

#[derive(serde::Deserialize, serde::Serialize)]
struct WorkerRequest {
    task: Task,
    data_limit: u64,
    inputs: Option<sources::ArchiveIdentity>,
    scratch: Option<PathBuf>,
}

#[cfg(target_os = "macos")]
fn check_worker_memory(id: u32) -> Result<()> {
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::uninit();
    let size = size_of::<libc::proc_taskinfo>() as i32;
    let count = unsafe {
        libc::proc_pidinfo(
            id as i32,
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if count != size {
        return Err(Problem::new("sandbox", "无法读取解码进程的内存用量。"));
    }
    if unsafe { info.assume_init() }.pti_resident_size > WORKER_MEMORY {
        return Err(Problem::new("limit", "解码进程的驻留内存超过 2 GiB。"));
    }
    Ok(())
}

pub fn worker() {
    paths::reset_locale();
    let mut buffer = Zeroizing::new(Vec::new());
    let writer = Mutex::new(io::BufWriter::new(io::stdout()));
    let result = (|| {
        limit_worker()?;
        io::stdin()
            .lock()
            .take(MAX_PROTOCOL + 1)
            .read_to_end(&mut buffer)?;
        if buffer.len() as u64 > MAX_PROTOCOL {
            return Err(Problem::new("limit", "任务参数超出限制。"));
        }
        let WorkerRequest {
            task,
            data_limit,
            inputs,
            scratch,
        } = serde_json::from_slice::<WorkerRequest>(&buffer)
            .map_err(|_| Problem::new("protocol", "任务参数无效。"))?;
        buffer.zeroize();
        budget::start_staging(data_limit, scratch);
        sources::begin(inputs);
        crate::confinement::apply(&task)?;
        let finished = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let finished_ref = &finished;
            let writer_ref = &writer;
            let heartbeat = scope.spawn(move || {
                let mut previous = 0;
                while !finished_ref.load(Ordering::Acquire) {
                    std::thread::park_timeout(Duration::from_secs(5));
                    let reads = NATIVE_READS.load(Ordering::Relaxed);
                    if reads != previous && !finished_ref.load(Ordering::Acquire) {
                        previous = reads;
                        if send(writer_ref, Event::Activity).is_err() {
                            break;
                        }
                    }
                }
            });
            let mut report = Report {
                out: &writer,
                last: Instant::now(),
                total_bytes: None,
                total_items: None,
                extracting: matches!(task, Task::Extract { .. }),
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                execute(task, &mut report)
            }));
            finished.store(true, Ordering::Release);
            heartbeat.thread().unpark();
            let _ = heartbeat.join();
            result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
    })();
    let event = match result {
        Ok(value) => Event::Finished(value),
        Err(mut error) => {
            error
                .message
                .truncate(error.message.floor_char_boundary(16_384));
            Event::Failed(error.into())
        }
    };
    let _ = send(&writer, event);
}

#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    #[cfg(any(feature = "desktop", test))]
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub(crate) fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Request {
    List {
        source: PathBuf,
        encoding: Encoding,
        embedded: Option<EmbeddedTarget>,
    },
    Test {
        source: PathBuf,
        encoding: Encoding,
        embedded: Option<EmbeddedTarget>,
        selection: Option<Vec<Entry>>,
    },
    Extract {
        source: PathBuf,
        encoding: Encoding,
        parent: PathBuf,
        name: String,
        selection: Option<Vec<Entry>>,
        embedded: Option<EmbeddedTarget>,
        #[serde(default)]
        keep_both: bool,
        #[serde(default)]
        layout: ExtractionLayout,
        #[serde(default)]
        placement: ExtractionPlacement,
        #[serde(default)]
        merge_conflict: MergeConflict,
    },
    BatchExtract {
        sources: Vec<PathBuf>,
        parent: Option<PathBuf>,
        #[serde(default)]
        encoding: Encoding,
        #[serde(default)]
        keep_both: bool,
        #[serde(default)]
        layout: ExtractionLayout,
        #[serde(default)]
        placement: ExtractionPlacement,
        #[serde(default)]
        merge_conflict: MergeConflict,
    },
    BatchConvert {
        sources: Vec<PathBuf>,
        parent: Option<PathBuf>,
        #[serde(default)]
        encoding: Encoding,
        #[serde(default)]
        keep_both: bool,
        conversion: Conversion,
    },
    BatchTest {
        sources: Vec<PathBuf>,
        #[serde(default)]
        encoding: Encoding,
    },
    SaveEntry {
        source: PathBuf,
        encoding: Encoding,
        entry: Entry,
        parent: PathBuf,
        name: String,
        embedded: Option<EmbeddedTarget>,
        #[serde(default)]
        max_bytes: Option<u64>,
    },
    #[cfg(feature = "desktop")]
    OpenEntry {
        source: PathBuf,
        encoding: Encoding,
        entry: Entry,
        embedded: Option<EmbeddedTarget>,
    },
    #[cfg(feature = "desktop")]
    OpenNested {
        source: PathBuf,
        encoding: Encoding,
        entry: Entry,
        embedded: Option<EmbeddedTarget>,
    },
    Preview {
        source: PathBuf,
        encoding: Encoding,
        entry: Entry,
        embedded: Option<EmbeddedTarget>,
    },
    ScanEmbedded {
        source: PathBuf,
        embedded: Option<EmbeddedTarget>,
    },
    Inspect {
        source: PathBuf,
        embedded: Option<EmbeddedTarget>,
        stamp: Option<model::EmbeddedSource>,
        #[serde(default)]
        comment: bool,
        #[serde(default)]
        digest: bool,
    },
    SaveEmbedded {
        source: PathBuf,
        embedded: EmbeddedTarget,
        parent: PathBuf,
        name: String,
    },
    CreateEmbedded {
        carrier: PathBuf,
        archive: PathBuf,
        parent: PathBuf,
        name: String,
    },
    RewriteComment {
        source: PathBuf,
        stamp: model::EmbeddedSource,
        comment: String,
        parent: PathBuf,
        name: String,
    },
    Revise {
        source: PathBuf,
        encoding: Encoding,
        parent: PathBuf,
        name: String,
        stamp: ArchiveStamp,
        edit: Edit,
    },
    Convert {
        source: PathBuf,
        encoding: Encoding,
        embedded: Option<EmbeddedTarget>,
        parent: PathBuf,
        name: String,
        conversion: Conversion,
        #[serde(default)]
        keep_both: bool,
    },
    Create {
        sources: Vec<PathBuf>,
        parent: PathBuf,
        name: String,
        #[serde(flatten)]
        settings: CreateSettings,
        volume_mib: Option<u32>,
        zip_comment: Option<String>,
    },
}

#[derive(serde::Serialize)]
pub enum Update {
    Archive(Progress),
    Batch(BatchUpdate),
}

#[derive(Clone, serde::Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum BatchUpdate {
    Started { index: usize },
    Progress { index: usize, progress: Progress },
    Finished { index: usize, result: BatchResult },
}

enum BatchWork {
    Extract {
        parent: Option<PathBuf>,
        keep_both: bool,
        layout: ExtractionLayout,
        placement: ExtractionPlacement,
        merge_conflict: MergeConflict,
    },
    Convert {
        parent: Option<PathBuf>,
        keep_both: bool,
        conversion: Conversion,
    },
    Test,
}

impl BatchWork {
    fn prepare(mut self) -> Result<Self> {
        if let Self::Convert { conversion, .. } = &self {
            conversion.validate()?;
        }
        if let Self::Extract { parent, .. } | Self::Convert { parent, .. } = &mut self
            && let Some(path) = parent
        {
            let directory = fs::canonicalize(path)?;
            if !directory.is_dir() {
                return Err(Problem::new("options", "请选择输出文件夹。"));
            }
            *parent = Some(directory);
        }
        Ok(self)
    }

    fn request(&self, source: &Path, encoding: Encoding) -> Result<Request> {
        match self {
            Self::Extract {
                parent,
                keep_both,
                layout,
                placement,
                merge_conflict,
            } => batch_extract_request(
                source,
                parent.as_deref(),
                encoding,
                *keep_both,
                *layout,
                *placement,
                *merge_conflict,
            ),
            Self::Convert {
                parent,
                keep_both,
                conversion,
            } => {
                let first = volumes::Resolver::default().first(source);
                let source = first.as_deref().unwrap_or(source);
                let (_, stem) = batch_stem(source)?;
                let stem = stem.filter(|stem| !stem.is_empty()).unwrap_or("归档");
                let extension = convert::extension(conversion.format);
                let suffix = format!("-转换{extension}");
                let end = stem.floor_char_boundary(paths::MAX_COMPONENT_BYTES - suffix.len());
                Ok(Request::Convert {
                    source: source.to_owned(),
                    parent: batch_parent(source, parent.as_deref()).to_owned(),
                    name: format!("{}{suffix}", &stem[..end]),
                    encoding,
                    embedded: None,
                    conversion: conversion.clone(),
                    keep_both: *keep_both,
                })
            }
            Self::Test => Ok(Request::Test {
                source: source.to_owned(),
                encoding,
                embedded: None,
                selection: None,
            }),
        }
    }
}

pub fn run(
    request: Request,
    passwords: Vec<String>,
    cancellation: Cancellation,
    resources: Option<&Path>,
    expected_input: Option<sources::ArchiveIdentity>,
    progress: impl Fn(Update) + Send + Sync,
) -> std::result::Result<Outcome, WorkerError> {
    let passwords = Zeroizing::new(passwords);
    let (sources, encoding, work) = match request {
        Request::BatchExtract {
            sources,
            parent,
            encoding,
            keep_both,
            layout,
            placement,
            merge_conflict,
        } => (
            sources,
            encoding,
            BatchWork::Extract {
                parent,
                keep_both,
                layout,
                placement,
                merge_conflict,
            },
        ),
        Request::BatchConvert {
            sources,
            parent,
            encoding,
            keep_both,
            conversion,
        } => (
            sources,
            encoding,
            BatchWork::Convert {
                parent,
                keep_both,
                conversion,
            },
        ),
        Request::BatchTest { sources, encoding } => (sources, encoding, BatchWork::Test),
        request => {
            return run_inner(
                request,
                passwords,
                cancellation,
                resources,
                &HashSet::new(),
                None,
                expected_input.as_ref(),
                |update| progress(Update::Archive(update)),
            );
        }
    };
    run_batch(
        sources,
        work,
        encoding,
        BatchPasswords {
            candidates: passwords,
            prompt: None,
        },
        &cancellation,
        resources,
        |update| progress(Update::Batch(update)),
    )
}

type PasswordPrompt<'a> = dyn FnMut(&Path, bool) -> Option<Zeroizing<Vec<String>>> + 'a;

struct BatchPasswords<'a> {
    candidates: Zeroizing<Vec<String>>,
    prompt: Option<&'a mut PasswordPrompt<'a>>,
}

impl BatchPasswords<'_> {
    fn run_item(
        &mut self,
        source: &Path,
        cancellation: &Cancellation,
        deadline: Instant,
        mut run: impl FnMut(
            &Zeroizing<Vec<String>>,
            Option<&sources::ArchiveIdentity>,
        ) -> std::result::Result<Outcome, WorkerError>,
    ) -> std::result::Result<Outcome, WorkerError> {
        let Some(prompt) = self.prompt.as_mut() else {
            return run(&self.candidates, None);
        };
        // Pin the input and its volumes across the time spent waiting for a password.
        let expected = sources::ArchiveIdentity::capture(source)?;
        let mut outcome = run(&self.candidates, Some(&expected));
        let mut retry = false;
        while !cancellation.is_cancelled()
            && outcome
                .as_ref()
                .is_err_and(|error| error.code == "password")
        {
            let Some(candidate) = prompt(source, retry) else {
                break;
            };
            if Instant::now() >= deadline {
                return Err(batch_limit().into());
            }
            retry = true;
            outcome = run(&candidate, Some(&expected));
            if outcome.is_ok() {
                self.candidates = candidate;
            }
        }
        if cancellation.is_cancelled() {
            Err(cancelled().into())
        } else {
            outcome
        }
    }
}

fn batch_limit() -> Problem {
    Problem::new("batch_limit", "批量任务达到总时长或数据限额。")
}

pub(crate) fn extract_here_batch(
    sources: Vec<PathBuf>,
    cancellation: &Cancellation,
    mut prompt: impl FnMut(&Path, bool) -> Option<Zeroizing<Vec<String>>>,
    update: impl Fn(BatchUpdate) + Sync,
) -> std::result::Result<Vec<BatchItem>, WorkerError> {
    let result = run_batch(
        sources,
        BatchWork::Extract {
            parent: None,
            keep_both: true,
            layout: ExtractionLayout::Preserve,
            placement: ExtractionPlacement::Folder,
            merge_conflict: MergeConflict::Skip,
        },
        Encoding::Auto,
        BatchPasswords {
            candidates: Zeroizing::default(),
            prompt: Some(&mut prompt),
        },
        cancellation,
        None,
        update,
    )?;
    match result {
        Outcome::Batch { items } => Ok(items),
        _ => Err(Problem::new("protocol", "解压进程没有返回结果。").into()),
    }
}

fn run_batch(
    sources: Vec<PathBuf>,
    work: BatchWork,
    encoding: Encoding,
    mut passwords: BatchPasswords<'_>,
    cancellation: &Cancellation,
    resources: Option<&Path>,
    update: impl Fn(BatchUpdate) + Sync,
) -> std::result::Result<Outcome, WorkerError> {
    if sources.is_empty() || sources.len() > model::MAX_BATCH {
        return Err(Problem::new("limit", "一次可批量处理 1–64 个归档。").into());
    }
    model::validate_passwords(&passwords.candidates)?;
    let work = work.prepare()?;
    let queued_inputs = if matches!(
        &work,
        BatchWork::Extract {
            placement: ExtractionPlacement::Merge,
            merge_conflict: MergeConflict::Overwrite,
            ..
        }
    ) {
        merge::queued_inputs(&sources)
    } else {
        HashSet::new()
    };

    let mut items = Vec::with_capacity(sources.len());
    let deadline = Instant::now() + MAX_BATCH_DURATION;
    let mut remaining = MAX_BATCH_OUTPUT;
    for (index, source) in sources.into_iter().enumerate() {
        let result = if cancellation.is_cancelled() {
            BatchResult::Cancelled
        } else if Instant::now() >= deadline || remaining == 0 {
            BatchResult::Skipped {
                error: batch_limit().into(),
            }
        } else {
            update(BatchUpdate::Started { index });
            let mut attempt = 0;
            let outcome =
                passwords.run_item(&source, cancellation, deadline, |candidate, expected| {
                    if attempt > 0 {
                        update(BatchUpdate::Started { index });
                    }
                    attempt += 1;
                    let request = work.request(&source, encoding)?;
                    run_inner(
                        request,
                        candidate.clone(),
                        cancellation.clone(),
                        resources,
                        &queued_inputs,
                        Some((deadline, remaining)),
                        expected,
                        |progress| update(BatchUpdate::Progress { index, progress }),
                    )
                });
            match (&work, outcome) {
                (BatchWork::Extract { .. }, Ok(Outcome::Merged { result })) => {
                    BatchResult::Merged { result }
                }
                (
                    BatchWork::Extract { .. } | BatchWork::Convert { .. },
                    Ok(Outcome::Processed {
                        files,
                        bytes,
                        skipped,
                        path: Some(path),
                        source_mark_unavailable,
                        ..
                    }),
                ) => BatchResult::Completed {
                    path,
                    files,
                    bytes,
                    skipped,
                    source_mark_unavailable,
                },
                (
                    BatchWork::Test,
                    Ok(Outcome::Processed {
                        files,
                        bytes,
                        skipped,
                        path: None,
                        ..
                    }),
                ) => BatchResult::Verified {
                    files,
                    bytes,
                    skipped,
                },
                (_, Ok(_)) => BatchResult::Failed {
                    error: Problem::new("protocol", "归档进程未返回预期结果。").into(),
                },
                (BatchWork::Extract { .. } | BatchWork::Convert { .. }, Err(error))
                    if error.code == "exists" =>
                {
                    BatchResult::Skipped { error }
                }
                (_, Err(error)) if error.code == "batch_limit" => BatchResult::Skipped { error },
                (_, Err(error)) if error.code == "cancelled" => BatchResult::Cancelled,
                (_, Err(error)) => BatchResult::Failed { error },
            }
        };
        match &result {
            BatchResult::Completed { bytes, .. } | BatchResult::Verified { bytes, .. } => {
                remaining = remaining.saturating_sub(*bytes);
            }
            BatchResult::Merged { result } => remaining = remaining.saturating_sub(result.bytes),
            _ => {}
        }
        update(BatchUpdate::Finished {
            index,
            result: result.clone(),
        });
        items.push(BatchItem { source, result });
    }
    Ok(Outcome::Batch { items })
}

fn batch_extract_request(
    source: &Path,
    parent: Option<&Path>,
    encoding: Encoding,
    keep_both: bool,
    layout: ExtractionLayout,
    placement: ExtractionPlacement,
    merge_conflict: MergeConflict,
) -> Result<Request> {
    let first = volumes::Resolver::default().first(source);
    let source = first.as_deref().unwrap_or(source);
    let name = batch_folder_name(source)?;
    Ok(Request::Extract {
        source: source.to_owned(),
        parent: batch_parent(source, parent).to_owned(),
        encoding,
        name,
        selection: None,
        embedded: None,
        keep_both,
        layout,
        placement,
        merge_conflict,
    })
}

pub(crate) fn batch_folder_name(source: &Path) -> Result<String> {
    let (name, stem) = batch_stem(source)?;
    Ok(match stem {
        Some("") | None => "已解压".into(),
        Some(stem) if stem == name => format!("{name}-解压"),
        Some(stem) => stem.into(),
    })
}

fn batch_stem(source: &Path) -> Result<(&str, Option<&str>)> {
    let name = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| Problem::new("options", "归档文件名无法读取。"))?;
    if let Some(stem) = volumes::rar_set_stem(source) {
        return Ok((name, Some(stem)));
    }
    let lower = name.to_ascii_lowercase();
    let suffix = [
        ".tar.gz",
        ".tar.bz2",
        ".tar.xz",
        ".tar.zst",
        ".tar.lz4",
        ".tar.lzma",
        ".tar.lz",
        ".7z.001",
        ".zip.001",
        ".zipx.001",
    ]
    .into_iter()
    .find(|suffix| lower.ends_with(suffix));
    let stem = suffix
        .map(|suffix| &name[..name.len() - suffix.len()])
        .or_else(|| source.file_stem().and_then(|stem| stem.to_str()));
    Ok((name, stem))
}

fn batch_parent<'a>(source: &'a Path, parent: Option<&'a Path>) -> &'a Path {
    parent
        .or_else(|| source.parent().filter(|path| !path.as_os_str().is_empty()))
        .unwrap_or_else(|| Path::new("."))
}

fn run_inner(
    mut request: Request,
    mut passwords: Zeroizing<Vec<String>>,
    cancellation: Cancellation,
    resources: Option<&Path>,
    queued_inputs: &HashSet<String>,
    batch_limit: Option<(Instant, u64)>,
    expected_input: Option<&sources::ArchiveIdentity>,
    progress: impl Fn(Progress) + Send,
) -> std::result::Result<Outcome, WorkerError> {
    if cancellation.is_cancelled() {
        return Err(cancelled().into());
    }
    model::validate_passwords(&passwords)?;
    let (first_volume, can_hint_missing_volume) = match &mut request {
        Request::List {
            source,
            embedded: None,
            ..
        }
        | Request::Test {
            source,
            embedded: None,
            ..
        }
        | Request::Extract {
            source,
            embedded: None,
            ..
        }
        | Request::Convert {
            source,
            embedded: None,
            ..
        }
        | Request::SaveEntry {
            source,
            embedded: None,
            ..
        }
        | Request::Preview {
            source,
            embedded: None,
            ..
        } => {
            let first = volumes::Resolver::default().first(source);
            if let Some(path) = &first {
                *source = path.clone();
            }
            (first, true)
        }
        _ => (None, false),
    };
    let writes_archive = matches!(
        &request,
        Request::Create { .. } | Request::Revise { .. } | Request::Convert { .. }
    );
    let mut target = None;
    let mut layout = None;
    let (extraction_layout, placement) = match &request {
        Request::Extract {
            layout, placement, ..
        } => (*layout, *placement),
        _ => (ExtractionLayout::Preserve, ExtractionPlacement::Folder),
    };
    let smart_placement = matches!(placement, ExtractionPlacement::Smart);
    let mut merge_destination = None;
    let mark_as_download = matches!(
        &request,
        Request::SaveEmbedded { .. }
            | Request::CreateEmbedded { .. }
            | Request::RewriteComment { .. }
            | Request::Convert { .. }
            | Request::SaveEntry { .. }
    );
    let (keep_both, extension) = match &request {
        Request::Extract { keep_both, .. } => (*keep_both, ""),
        Request::Convert {
            keep_both,
            conversion,
            ..
        } => (*keep_both, convert::extension(conversion.format)),
        _ => (false, ""),
    };
    let mut make_stage =
        |parent: &Path, name: &str, directory: bool, sources: &[PathBuf]| -> Result<PathBuf> {
            let output = if keep_both || !matches!(placement, ExtractionPlacement::Folder) {
                paths::output_path(parent, name)?
            } else {
                paths::destination(parent, name)?
            };
            let root = output.parent().unwrap();
            if sources.len() > model::MAX_ENTRIES {
                return Err(Problem::new("limit", "压缩来源数量超限。"));
            }
            for source in sources {
                let source = source.components().as_path();
                let meta = fs::symlink_metadata(source)?;
                if meta.is_dir()
                    && paths::is_local_archive_source(&meta)
                    && root.starts_with(fs::canonicalize(source)?)
                {
                    return Err(Problem::new(
                        "options",
                        "压缩包必须保存到源文件夹以外的位置。",
                    ));
                }
            }
            budget::check_disk(root)?;
            let temp = tempfile::Builder::new()
                .prefix(".unizip-")
                .tempdir_in(root)?;
            let stage = temp.path().join("result");
            if directory {
                fs::create_dir(&stage)?;
            }
            target = Some((temp, stage.clone(), output, directory));
            Ok(stage)
        };
    let mut task = match request {
        Request::List {
            source,
            encoding,
            embedded,
        } => Task::List {
            source,
            encoding,
            embedded,
            passwords: std::mem::take(&mut *passwords),
        },
        Request::Test {
            source,
            encoding,
            embedded,
            selection,
        } => {
            if selection.as_ref().is_some_and(|entries| {
                let mut ids = HashSet::new();
                entries.is_empty()
                    || entries.len() > model::MAX_ENTRIES
                    || entries
                        .iter()
                        .any(|entry| entry.kind != Kind::File || !ids.insert(entry.id))
            }) {
                return Err(Problem::new("options", "请选择要校验的普通文件。").into());
            }
            Task::Test {
                source,
                encoding,
                embedded,
                selection,
                passwords: std::mem::take(&mut *passwords),
            }
        }
        Request::SaveEntry {
            source,
            encoding,
            entry,
            parent,
            name,
            embedded,
            max_bytes,
        } => {
            if entry.kind != Kind::File {
                return Err(Problem::new("options", "请选择一个普通文件。").into());
            }
            Task::SaveEntry {
                source,
                encoding,
                entry,
                stage: make_stage(&parent, &name, false, &[])?,
                passwords: std::mem::take(&mut *passwords),
                embedded,
                max_bytes,
            }
        }
        #[cfg(feature = "desktop")]
        Request::OpenEntry { .. } => {
            return Err(Problem::new("options", "请在归档窗口中打开文件。").into());
        }
        #[cfg(feature = "desktop")]
        Request::OpenNested { .. } => {
            return Err(Problem::new("options", "请在归档窗口中打开内层归档。").into());
        }
        Request::Preview {
            source,
            encoding,
            entry,
            embedded,
        } => Task::Preview {
            source,
            encoding,
            entry,
            embedded,
            passwords: std::mem::take(&mut *passwords),
        },
        Request::Extract {
            source,
            encoding,
            parent,
            name,
            selection,
            embedded,
            merge_conflict,
            ..
        } => {
            if selection
                .as_ref()
                .is_some_and(|items| items.is_empty() || items.len() > model::MAX_ENTRIES)
            {
                return Err(Problem::new("options", "请选择有效的归档条目。").into());
            }
            let stage = if matches!(placement, ExtractionPlacement::Merge) {
                // The fallback name is unused. Only the chosen existing folder is eligible.
                let parent = fs::canonicalize(&parent).map_err(Problem::from)?;
                merge_destination = Some(merge::Destination::open(
                    &parent,
                    &source,
                    merge_conflict,
                    queued_inputs,
                )?);
                make_stage(&parent, ".unizip-merge-placeholder", true, &[])?
            } else {
                make_stage(&parent, &name, true, &[])?
            };
            Task::Extract {
                stage,
                source,
                encoding,
                passwords: std::mem::take(&mut *passwords),
                selection,
                embedded,
            }
        }
        Request::ScanEmbedded { source, embedded } => Task::ScanEmbedded { source, embedded },
        Request::Inspect {
            source,
            embedded,
            stamp,
            comment,
            digest,
        } => Task::Inspect {
            source,
            embedded,
            stamp,
            comment,
            digest,
        },
        Request::SaveEmbedded {
            source,
            embedded,
            parent,
            name,
        } => {
            if !name.to_ascii_lowercase().ends_with(".zip") {
                return Err(Problem::new("options", "请使用 .zip 文件名。").into());
            }
            Task::SaveEmbedded {
                source,
                embedded,
                stage: make_stage(&parent, &name, false, &[])?,
            }
        }
        Request::CreateEmbedded {
            carrier,
            archive,
            parent,
            name,
        } => Task::CreateEmbedded {
            carrier,
            archive,
            stage: make_stage(&parent, &name, false, &[])?,
            name,
        },
        Request::RewriteComment {
            source,
            stamp,
            comment,
            parent,
            name,
        } => {
            if !name.to_ascii_lowercase().ends_with(".zip") {
                return Err(Problem::new("options", "请使用 .zip 文件名。").into());
            }
            Task::RewriteComment {
                source,
                stamp,
                comment,
                stage: make_stage(&parent, &name, false, &[])?,
            }
        }
        Request::BatchExtract { .. } | Request::BatchTest { .. } | Request::BatchConvert { .. } => {
            unreachable!("batch work is scheduled by the parent")
        }
        Request::Convert {
            source,
            encoding,
            embedded,
            parent,
            name,
            conversion,
            ..
        } => {
            convert::validate(&name, &conversion)?;
            Task::Convert {
                source,
                encoding,
                embedded,
                conversion,
                stage: make_stage(&parent, &name, false, &[])?,
                passwords: std::mem::take(&mut *passwords),
            }
        }
        Request::Create {
            sources,
            parent,
            name,
            settings,
            volume_mib,
            zip_comment,
        } => {
            let split = volume_mib
                .map(|mib| Split::new(name.clone(), settings.format, mib))
                .transpose()?;
            let stage = if split.is_some() {
                layout = split.clone();
                make_stage(&parent, &format!("{name}.volumes"), true, &sources)?
            } else {
                make_stage(&parent, &name, false, &sources)?
            };
            Task::Create {
                stage,
                sources,
                settings,
                split,
                zip_comment,
                passwords: std::mem::take(&mut *passwords),
            }
        }
        Request::Revise {
            source,
            encoding,
            parent,
            name,
            stamp,
            edit,
        } => {
            if !name.to_ascii_lowercase().ends_with(".zip") || !passwords.is_empty() {
                return Err(Problem::new(
                    "options",
                    "请使用 .zip 输出名称。ZIP 副本编辑仅支持未加密的归档。",
                )
                .into());
            }
            Task::Revise {
                stage: make_stage(&parent, &name, false, edit.sources())?,
                source,
                encoding,
                stamp,
                edit,
            }
        }
    };
    let inputs = if let Some(source) = task.archive_source_mut() {
        let current = sources::ArchiveIdentity::capture(source).map_err(|error| {
            if expected_input.is_some() {
                sources::changed()
            } else {
                error
            }
        })?;
        if expected_input.is_some_and(|expected| expected != &current) {
            return Err(sources::changed().into());
        }
        *source = current.source.clone();
        Some(current)
    } else {
        None
    };
    let plan = ResponseKind::from(&task);
    let mut envelope = WorkerRequest {
        task,
        data_limit: batch_limit.map_or(model::MAX_OUTPUT, |(_, remaining)| remaining),
        inputs: inputs.clone(),
        scratch: target.as_ref().map(|(temp, ..)| temp.path().to_owned()),
    };
    let serialized = serde_json::to_vec(&envelope);
    match &mut envelope.task {
        Task::Extract { passwords, .. }
        | Task::Test { passwords, .. }
        | Task::Create { passwords, .. }
        | Task::Convert { passwords, .. }
        | Task::List { passwords, .. }
        | Task::Preview { passwords, .. }
        | Task::SaveEntry { passwords, .. } => passwords.zeroize(),
        Task::Revise { .. }
        | Task::ScanEmbedded { .. }
        | Task::SaveEmbedded { .. }
        | Task::CreateEmbedded { .. }
        | Task::RewriteComment { .. }
        | Task::Inspect { .. } => {}
    }
    drop(envelope);
    let request =
        Zeroizing::new(serialized.map_err(|_| Problem::new("protocol", "无法写入任务参数。"))?);
    if request.len() as u64 > MAX_PROTOCOL {
        return Err(Problem::new("limit", "任务参数超出限制。").into());
    }
    let scratch = target.as_ref().map(|(temp, ..)| temp.path());
    let mut outcome = supervise(
        request,
        WorkerPlan {
            scratch,
            resources,
            cancellation: &cancellation,
            response: plan,
            batch_deadline: batch_limit.map(|(deadline, _)| deadline),
        },
        progress,
    )
    .map_err(|mut error| {
        if can_hint_missing_volume
            && error.code == "archive"
            && let Some(name) = inputs
                .as_ref()
                .and_then(sources::ArchiveIdentity::missing_numbered_member)
        {
            error.message = format!(
                "未找到同目录的「{name}」。如果这是分卷归档，请补齐文件后重试。{}",
                error.message
            );
        }
        error
    })?;
    if let Some(inputs) = &inputs {
        inputs.verify()?;
    }
    if let Outcome::Listing { listing } = &mut outcome {
        if listing.embedded_zip.is_none() {
            listing.volume_stem = inputs
                .as_ref()
                .and_then(|input| volumes::rar_set_stem(&input.source))
                .map(str::to_owned);
        }
        listing.input_identity = inputs;
        listing.first_volume = first_volume;
    }
    if let Some((_temp, stage, target, directory)) = target {
        let Outcome::Processed {
            files,
            bytes,
            skipped,
            path: None,
            ..
        } = outcome
        else {
            return Err(Problem::new("protocol", "归档进程未返回完成结果。").into());
        };
        let volumes = layout
            .as_ref()
            .map(|split| split::verify_layout(&stage, split))
            .transpose()?;
        let mut marked = paths::verify_output(&stage, directory, || cancellation.is_cancelled())?;
        extract_layout::apply(&stage, extraction_layout, &cancellation)?;
        if let Some(destination) = merge_destination {
            let mut result = destination.merge(&stage, skipped, &cancellation)?;
            result.source_mark_unavailable = !marked;
            return Ok(Outcome::Merged { result });
        }
        if mark_as_download {
            marked &= paths::mark_download(&stage)?;
        }
        let archive_bytes = if writes_archive && !directory {
            Some(fs::metadata(&stage).map_err(Problem::from)?.len())
        } else {
            None
        };
        let target = if smart_placement {
            extract_layout::publish_smart(&stage, target, keep_both, &cancellation)?
        } else {
            paths::publish_output(&stage, target, keep_both, extension, || {
                cancellation.is_cancelled()
            })?
        };
        outcome = match (layout, volumes) {
            (Some(split), Some((volumes, archive_bytes))) => Outcome::SplitArchive {
                archive_bytes,
                files,
                bytes,
                volumes,
                first_volume: target.join(split.part(1)),
                path: target,
                source_mark_unavailable: !marked,
            },
            _ => Outcome::Processed {
                files,
                bytes,
                skipped,
                path: Some(target),
                archive_bytes,
                source_mark_unavailable: !marked,
            },
        };
    }
    Ok(outcome)
}

fn cancelled() -> Problem {
    Problem::new("cancelled", "操作已取消。")
}

#[cfg(test)]
mod batch_tests {
    use super::*;

    #[test]
    fn cancellation_keeps_remaining_items_and_removes_staging() {
        let folder = tempfile::tempdir().unwrap();
        let output = folder.path().join("out");
        fs::create_dir(&output).unwrap();
        let sources = vec![
            folder.path().join("first.zip"),
            folder.path().join("next.7z"),
        ];
        let cancellation = Cancellation::default();
        let result = run_batch(
            sources,
            BatchWork::Extract {
                parent: Some(output.clone()),
                keep_both: false,
                layout: ExtractionLayout::Preserve,
                placement: ExtractionPlacement::Folder,
                merge_conflict: MergeConflict::Stop,
            },
            Encoding::Auto,
            BatchPasswords {
                candidates: Zeroizing::default(),
                prompt: None,
            },
            &cancellation,
            None,
            |update| {
                if let BatchUpdate::Started { index } = update {
                    assert_eq!(index, 0);
                    cancellation.cancel();
                }
            },
        )
        .unwrap();
        let Outcome::Batch { items } = result else {
            panic!("missing batch outcome")
        };
        assert_eq!(items.len(), 2);
        assert!(
            items
                .iter()
                .all(|item| matches!(item.result, BatchResult::Cancelled))
        );
        assert!(fs::read_dir(output).unwrap().next().is_none());
    }
}

struct WorkerProcess(Child);

impl Drop for WorkerProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

enum ResponseKind {
    Listing,
    Preview,
    EmbeddedCandidates,
    ArchiveDetails,
    Processed,
}

impl From<&Task> for ResponseKind {
    fn from(task: &Task) -> Self {
        match task {
            Task::List { .. } => Self::Listing,
            Task::Preview { .. } => Self::Preview,
            Task::ScanEmbedded { .. } => Self::EmbeddedCandidates,
            Task::Inspect { .. } => Self::ArchiveDetails,
            _ => Self::Processed,
        }
    }
}

impl ResponseKind {
    fn matches(&self, outcome: &Outcome) -> bool {
        match (self, outcome) {
            (Self::Listing, Outcome::Listing { listing }) => {
                listing.entries.len() <= model::MAX_ENTRIES
                    && listing
                        .entries
                        .iter()
                        .map(|entry| entry.path.len())
                        .sum::<usize>()
                        <= MAX_LISTING_PATH_BYTES
            }
            (Self::Preview, Outcome::Preview { text, .. }) => text.len() <= model::MAX_PREVIEW * 4,
            (Self::EmbeddedCandidates, Outcome::EmbeddedCandidates { candidates, .. }) => {
                candidates.len() <= zip_scan::MAX_CANDIDATES
            }
            (Self::ArchiveDetails, Outcome::ArchiveDetails { zip_comment, .. }) => zip_comment
                .as_ref()
                .is_none_or(|comment| comment.len() <= zip_scan::MAX_COMMENT * 3),
            (
                Self::Processed,
                Outcome::Processed {
                    files,
                    bytes,
                    skipped,
                    path: None,
                    ..
                },
            ) => {
                files.saturating_add(*skipped) <= model::MAX_ENTRIES && *bytes <= model::MAX_OUTPUT
            }
            _ => false,
        }
    }
}

struct WorkerPlan<'a> {
    scratch: Option<&'a Path>,
    resources: Option<&'a Path>,
    cancellation: &'a Cancellation,
    response: ResponseKind,
    batch_deadline: Option<Instant>,
}

fn supervise(
    request: Zeroizing<Vec<u8>>,
    plan: WorkerPlan<'_>,
    progress: impl Fn(Progress) + Send,
) -> std::result::Result<Outcome, WorkerError> {
    let WorkerPlan {
        scratch,
        resources,
        cancellation,
        response,
        batch_deadline,
    } = plan;
    if cancellation.is_cancelled() {
        return Err(cancelled().into());
    }
    let mut command = Command::new(std::env::current_exe().map_err(Problem::from)?);
    if let Some(resources) = resources {
        command.env("UNIZIP_BUNDLED_RESOURCES", resources);
    }
    if let Some(scratch) = scratch {
        command
            .env("TMPDIR", scratch)
            .env("TMP", scratch)
            .env("TEMP", scratch);
    }
    command
        .arg("--worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = WorkerProcess(command.spawn().map_err(Problem::from)?);
    #[cfg(windows)]
    let _job = crate::confinement::WindowsJob::new(&child.0)?;
    let mut input = child.0.stdin.take().unwrap();
    let mut output = BufReader::new(child.0.stdout.take().unwrap());
    let start = Instant::now();
    let activity = AtomicU64::new(0);
    let protocol_failed = AtomicBool::new(false);
    let reader_done = AtomicBool::new(false);
    let monitor = std::thread::current();
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || input.write_all(&request));
        let activity = &activity;
        let protocol_failed = &protocol_failed;
        let reader_done = &reader_done;
        let reader = scope.spawn(move || {
            let result = (|| {
                let mut line = Vec::new();
                let mut result = None;
                let mut updates = 0;
                let mut traffic = 0;
                let mut last_forwarded = None::<Instant>;
                loop {
                    line.clear();
                    let count = (&mut output)
                        .take(MAX_PROTOCOL + 1)
                        .read_until(b'\n', &mut line)
                        .map_err(Problem::from)?;
                    if count == 0 {
                        break;
                    }
                    traffic += count as u64;
                    if traffic > MAX_WORKER_TRAFFIC
                        || count as u64 > MAX_PROTOCOL
                        || line.last() != Some(&b'\n')
                        || result.is_some()
                    {
                        return Err(Problem::new("protocol", "解压进程返回了无效的数据。"));
                    }
                    match serde_json::from_slice::<Event>(&line)
                        .map_err(|_| Problem::new("protocol", "无法读取解压进程的结果。"))?
                    {
                        Event::Activity => {
                            updates += 1;
                            if updates > MAX_PROGRESS_EVENTS {
                                return Err(Problem::new("protocol", "解压进程活动消息超出限制。"));
                            }
                            activity.store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
                        }
                        Event::Progress(update) => {
                            updates += 1;
                            if updates > MAX_PROGRESS_EVENTS
                                || update
                                    .volumes
                                    .is_some_and(|n| !(2..=model::MAX_VOLUMES).contains(&n))
                                || update.total_items.is_some_and(|n| n > model::MAX_ENTRIES)
                                || update.files > model::MAX_ENTRIES
                                || update.path.len() > MAX_PROGRESS_PATH
                                || update
                                    .total_bytes
                                    .is_some_and(|total| total > model::MAX_OUTPUT)
                            {
                                return Err(Problem::new("protocol", "解压进程进度消息超出限制。"));
                            }
                            activity.store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
                            if update.volumes.is_some()
                                || last_forwarded
                                    .is_none_or(|time| time.elapsed() >= Duration::from_millis(100))
                            {
                                last_forwarded = Some(Instant::now());
                                progress(update);
                            }
                        }
                        Event::Finished(outcome) if response.matches(&outcome) => {
                            result = Some(Ok(outcome));
                        }
                        Event::Finished(_) => {
                            return Err(Problem::new("protocol", "解压结果与请求类型或数量不符。"));
                        }
                        Event::Failed(error)
                            if error.code.len() <= 32 && error.message.len() <= 16_384 =>
                        {
                            result = Some(Err(error));
                        }
                        Event::Failed(_) => {
                            return Err(Problem::new("protocol", "解压进程错误消息超出限制。"));
                        }
                    }
                }
                result.ok_or_else(|| {
                    Problem::new("worker", "解压进程提前退出，可能遇到损坏文件或资源限制。")
                })
            })();
            if result.as_ref().is_err_and(|error| error.code == "protocol") {
                protocol_failed.store(true, Ordering::Relaxed);
            }
            reader_done.store(true, Ordering::Release);
            monitor.unpark();
            result
        });
        let mut next_check = start;
        let status = loop {
            if cancellation.is_cancelled() {
                let _ = child.0.kill();
                break Err(cancelled());
            }
            if start.elapsed() >= MAX_DURATION {
                let _ = child.0.kill();
                break Err(Problem::new("limit", "操作超过 30 分钟，已终止。"));
            }
            if batch_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                let _ = child.0.kill();
                break Err(Problem::new("batch_limit", "批量任务已达到两小时总时长。"));
            }
            if protocol_failed.load(Ordering::Relaxed) {
                let _ = child.0.kill();
                break Err(Problem::new("protocol", "解压进程返回了无效的数据。"));
            }
            if start
                .elapsed()
                .saturating_sub(Duration::from_millis(activity.load(Ordering::Relaxed)))
                >= MAX_IDLE
            {
                let _ = child.0.kill();
                break Err(Problem::new("stalled", "归档处理已连续 8 分钟没有进展。"));
            }
            match child.0.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => {
                    if Instant::now() >= next_check {
                        next_check = Instant::now() + Duration::from_millis(500);
                        let check = scratch.map_or(Ok(()), budget::check_disk);
                        #[cfg(target_os = "macos")]
                        let check = check.and_then(|()| check_worker_memory(child.0.id()));
                        if let Err(error) = check {
                            if let Ok(Some(status)) = child.0.try_wait() {
                                break Ok(status);
                            }
                            let _ = child.0.kill();
                            break Err(error);
                        }
                    }
                    let wait = if reader_done.load(Ordering::Acquire) {
                        2
                    } else {
                        50
                    };
                    std::thread::park_timeout(Duration::from_millis(wait));
                }
                Err(e) => {
                    let _ = child.0.kill();
                    break Err(e.into());
                }
            }
        };
        let write_result = writer
            .join()
            .map_err(|_| Problem::new("worker", "解压进程输入线程退出。"))?;
        let response = reader
            .join()
            .map_err(|_| Problem::new("worker", "解压进程输出线程退出。"))?;
        let status = status?;
        if !status.success() {
            return Err(
                Problem::new("worker", "解压进程提前退出，可能遇到损坏文件或资源限制。").into(),
            );
        }
        let outcome = response??;
        write_result.map_err(Problem::from)?;
        Ok(outcome)
    })
}

#[derive(serde::Deserialize)]
struct CliRequest {
    request: Request,
    #[serde(default)]
    passwords: Vec<String>,
    expected_input: Option<sources::ArchiveIdentity>,
}

fn cli_json() -> std::result::Result<Outcome, WorkerError> {
    let mut raw = Zeroizing::new(Vec::new());
    io::stdin()
        .take(MAX_PROTOCOL + 1)
        .read_to_end(&mut raw)
        .map_err(Problem::from)?;
    if raw.len() as u64 > MAX_PROTOCOL {
        return Err(Problem::new("limit", "任务参数超出限制。").into());
    }
    let CliRequest {
        request,
        passwords,
        expected_input,
    } = serde_json::from_slice(&raw)
        .map_err(|_| Problem::new("protocol", "任务 JSON 格式不正确。"))?;
    raw.zeroize();
    run(
        request,
        passwords,
        Cancellation::default(),
        None,
        expected_input,
        |_| {},
    )
}

pub fn cli() {
    let args: Vec<_> = std::env::args_os()
        .skip(1)
        .filter(|arg| arg != "--cli")
        .collect();
    if args.len() == 1 && args[0] == "request" {
        print_cli(cli_json());
        return;
    }
    let usage = "用法：unizip --cli list|test <archive> [encoding]\n      unizip --cli scan|hash <file>\n      unizip --cli extract <archive> <folder> <name> [encoding]\n      unizip --cli batch-extract <folder|-> <archives...>\n      unizip --cli batch-test <archives...>\n      unizip --cli create <zip|seven_zip|tar|tar_gz> <folder> <name> <inputs...>\n      unizip --cli create-split <zip|seven_zip> <folder> <name> <MiB> <inputs...>\n      unizip --cli embed <carrier> <zip> <folder> <name>\n加密操作可从标准输入传入一行密码。";
    let encoding = |index: usize| -> std::result::Result<Encoding, String> {
        args.get(index)
            .and_then(|a| a.to_str())
            .map_or(Ok(Encoding::Auto), |s| {
                serde_json::from_value(serde_json::Value::String(s.into()))
                    .map_err(|_| "编码选项无效。".into())
            })
    };
    let request = match args.first().and_then(|a| a.to_str()) {
        Some("list") if (2..=3).contains(&args.len()) => {
            encoding(2).map(|encoding| Request::List {
                source: (&args[1]).into(),
                encoding,
                embedded: None,
            })
        }
        Some("test") if (2..=3).contains(&args.len()) => {
            encoding(2).map(|encoding| Request::Test {
                source: (&args[1]).into(),
                encoding,
                embedded: None,
                selection: None,
            })
        }
        Some("scan") if args.len() == 2 => Ok(Request::ScanEmbedded {
            source: (&args[1]).into(),
            embedded: None,
        }),
        Some("hash") if args.len() == 2 => Ok(Request::Inspect {
            source: (&args[1]).into(),
            embedded: None,
            stamp: None,
            comment: false,
            digest: true,
        }),
        Some("embed") if args.len() == 5 => Ok(Request::CreateEmbedded {
            carrier: (&args[1]).into(),
            archive: (&args[2]).into(),
            parent: (&args[3]).into(),
            name: args[4].to_string_lossy().into(),
        }),
        Some("extract") if (4..=5).contains(&args.len()) => {
            encoding(4).map(|encoding| Request::Extract {
                source: (&args[1]).into(),
                parent: (&args[2]).into(),
                name: args[3].to_string_lossy().into(),
                encoding,
                selection: None,
                embedded: None,
                keep_both: false,
                layout: ExtractionLayout::Preserve,
                placement: ExtractionPlacement::Folder,
                merge_conflict: MergeConflict::Stop,
            })
        }
        Some("batch-extract") if args.len() >= 3 => Ok(Request::BatchExtract {
            sources: volumes::batch_inputs(args[2..].iter().map(PathBuf::from)),
            parent: (args[1] != "-").then(|| (&args[1]).into()),
            encoding: Encoding::Auto,
            keep_both: false,
            layout: ExtractionLayout::Preserve,
            placement: ExtractionPlacement::Folder,
            merge_conflict: MergeConflict::Stop,
        }),
        Some("batch-test") if args.len() >= 2 => Ok(Request::BatchTest {
            sources: volumes::batch_inputs(args[1..].iter().map(PathBuf::from)),
            encoding: Encoding::Auto,
        }),
        Some("create") if args.len() >= 5 => cli_create(&args, None),
        Some("create-split") if args.len() >= 6 => args[4]
            .to_string_lossy()
            .parse()
            .map_err(|_| "分卷大小必须是以 MiB 为单位的整数。".to_owned())
            .and_then(|mib| cli_create(&args, Some(mib))),
        _ => Err(usage.into()),
    };
    let result = request
        .map_err(|message| WorkerError {
            code: "options".into(),
            message,
        })
        .and_then(|request| {
            use std::io::IsTerminal;
            let mut pass = String::new();
            if !io::stdin().is_terminal() {
                BufReader::new(io::stdin().take(1026))
                    .read_line(&mut pass)
                    .map_err(Problem::from)?;
                if pass.ends_with('\n') {
                    pass.pop();
                    if pass.ends_with('\r') {
                        pass.pop();
                    }
                }
            }
            let passwords = if pass.is_empty() { vec![] } else { vec![pass] };
            run(
                request,
                passwords,
                Cancellation::default(),
                None,
                None,
                |_| {},
            )
        });
    print_cli(result);
}

fn cli_create(
    args: &[std::ffi::OsString],
    volume_mib: Option<u32>,
) -> std::result::Result<Request, String> {
    let format =
        serde_json::from_value(serde_json::Value::String(args[1].to_string_lossy().into()))
            .map_err(|_| "归档格式选项无效。".to_owned())?;
    let start = if volume_mib.is_some() { 5 } else { 4 };
    Ok(Request::Create {
        sources: args[start..].iter().map(PathBuf::from).collect(),
        parent: (&args[2]).into(),
        name: args[3].to_string_lossy().into(),
        settings: CreateSettings {
            format,
            level: 5,
            encrypt_names: false,
            source_delivery: false,
        },
        volume_mib,
        zip_comment: None,
    })
}

fn print_cli(result: std::result::Result<Outcome, WorkerError>) {
    match result {
        Ok(result) => {
            println!("{}", serde_json::to_string(&result).unwrap());
            if matches!(result, Outcome::Merged { result } if result.error.is_some()) {
                std::process::exit(2);
            }
        }
        Err(error) => {
            eprintln!("{}", serde_json::to_string(&error).unwrap());
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod batch_password_tests {
    use super::*;

    fn password_error() -> WorkerError {
        Problem::new("password", "fixture password").into()
    }

    fn complete(source: &Path) -> Outcome {
        Outcome::Processed {
            files: 1,
            bytes: 1,
            skipped: 0,
            path: Some(source.to_owned()),
            archive_bytes: None,
            source_mark_unavailable: false,
        }
    }

    #[test]
    fn remembers_successful_password_for_this_batch_after_retry() {
        let first = tempfile::NamedTempFile::new().unwrap();
        let second = tempfile::NamedTempFile::new().unwrap();
        let mut prompts = Vec::new();
        let mut prompt = |source: &Path, retry| {
            assert_eq!(source, first.path());
            prompts.push(retry);
            Some(Zeroizing::new(vec![
                if retry { "correct" } else { "wrong" }.to_owned(),
            ]))
        };
        let mut passwords = BatchPasswords {
            candidates: Zeroizing::default(),
            prompt: Some(&mut prompt),
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        for source in [first.path(), second.path()] {
            let result = passwords.run_item(
                source,
                &Cancellation::default(),
                deadline,
                |candidate, expected| {
                    assert!(expected.is_some());
                    if candidate.as_slice() == ["correct"] {
                        Ok(complete(source))
                    } else {
                        Err(password_error())
                    }
                },
            );
            assert!(result.is_ok());
        }
        assert_eq!(prompts, [false, true]);
    }

    #[test]
    fn retry_keeps_original_source_identity() {
        let archive = tempfile::NamedTempFile::new().unwrap();
        let source = archive.path();
        let mut prompt = |_: &Path, _| {
            fs::write(source, b"a replaced archive").unwrap();
            Some(Zeroizing::new(vec!["candidate".into()]))
        };
        let mut passwords = BatchPasswords {
            candidates: Zeroizing::default(),
            prompt: Some(&mut prompt),
        };
        let result = passwords.run_item(
            source,
            &Cancellation::default(),
            Instant::now() + Duration::from_secs(10),
            |candidate, expected| {
                if candidate.is_empty() {
                    return Err(password_error());
                }
                expected.unwrap().verify()?;
                Ok(complete(source))
            },
        );
        assert_eq!(result.unwrap_err().code, "changed");
    }

    #[test]
    fn waiting_for_password_does_not_reset_batch_deadline() {
        let archive = tempfile::NamedTempFile::new().unwrap();
        let mut prompt = |_: &Path, _| Some(Zeroizing::new(vec!["candidate".into()]));
        let mut passwords = BatchPasswords {
            candidates: Zeroizing::default(),
            prompt: Some(&mut prompt),
        };
        let mut attempts = 0;
        let result = passwords.run_item(
            archive.path(),
            &Cancellation::default(),
            Instant::now(),
            |_, _| {
                attempts += 1;
                Err(password_error())
            },
        );
        assert_eq!(result.unwrap_err().code, "batch_limit");
        assert_eq!(attempts, 1);
    }
}
