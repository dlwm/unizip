//! Find structurally valid ZIP payloads in files that have no recognized outer archive.
use crate::model::{
    ArchiveStamp, EmbeddedCandidate, EmbeddedSource, EmbeddedTarget, EmbeddedZip, MAX_ENTRIES,
    Problem, Result,
};
use memchr::memmem::FinderRev;
use std::{
    fs::{File, Metadata},
    io::{self, Read, Seek, SeekFrom},
};

const END: &[u8; 4] = b"PK\x05\x06";
const ZIP64_END: &[u8; 4] = b"PK\x06\x06";
const LOCATOR: &[u8; 4] = b"PK\x06\x07";
const SPANNING: &[u8; 4] = b"PK\x07\x08";
const TEMP_SPANNING: &[u8; 4] = b"PK00";
const BLOCK: usize = 1024 * 1024;
const MAX_DIRECTORY: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_CANDIDATES: usize = 16;

pub fn starts_zip(header: &[u8]) -> bool {
    [b"PK\x03\x04", END, ZIP64_END, SPANNING, TEMP_SPANNING]
        .iter()
        .any(|marker| header.starts_with(*marker))
}

pub struct Payload {
    pub info: EmbeddedZip,
    // Comments are not interpreted. Giving the decoder the fixed footer as
    // its end also keeps footer-like bytes in the comment out of detection.
    pub decode_end: u64,
    pub unpacked_bytes: Option<u64>,
    pub entries: u64,
}

impl Payload {
    pub fn target(&self, source: &EmbeddedSource) -> EmbeddedTarget {
        EmbeddedTarget {
            footer: (self.decode_end - 22).to_string(),
            source: source.clone(),
        }
    }

    fn into_candidate(self, source: &EmbeddedSource) -> EmbeddedCandidate {
        let target = self.target(source);
        EmbeddedCandidate {
            zip: self.info,
            entries: self.entries,
            target,
        }
    }
}

pub fn source(file: &File, metadata: &Metadata) -> Result<EmbeddedSource> {
    Ok(EmbeddedSource {
        stamp: ArchiveStamp::from_metadata(metadata)
            .ok_or_else(|| Problem::new("io", "无法确认来源文件的修改时间。"))?,
        identity: file_identity(file, metadata)?,
    })
}

#[cfg(unix)]
pub(crate) fn file_identity(_: &File, metadata: &Metadata) -> Result<String> {
    use std::os::unix::fs::MetadataExt;
    Ok(format!("{}:{}", metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
pub(crate) fn file_identity(file: &File, _: &Metadata) -> Result<String> {
    Ok(windows_identity(&crate::paths::file_information(file)?))
}

#[cfg(windows)]
pub(crate) fn windows_identity(
    info: &windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION,
) -> String {
    format!(
        "{}:{}:{}",
        info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
    )
}

pub fn changed() -> Problem {
    Problem::new("changed", "来源文件已变化，请重新打开后再选择内嵌归档。")
}

pub fn selected(file: &mut File, size: u64, target: &EmbeddedTarget) -> Result<Payload> {
    let size = search_end(file, size)?;
    let footer = target
        .footer
        .parse::<u64>()
        .ok()
        .filter(|&offset| size.checked_sub(offset).is_some_and(|left| left >= 22))
        .ok_or_else(changed)?;
    match candidate(file, size, footer, &mut Budget::default()) {
        Ok(payload) => Ok(payload),
        Err(CandidateError::Invalid) => Err(changed()),
        Err(CandidateError::Problem(problem)) => Err(problem),
    }
}

pub fn find(
    file: &mut File,
    size: u64,
    progress: impl FnMut(u64) -> Result<()>,
) -> Result<Option<Payload>> {
    Ok(scan(file, size, 1, progress)?.pop())
}

pub fn candidates(
    file: &mut File,
    size: u64,
    source: &EmbeddedSource,
    progress: impl FnMut(u64) -> Result<()>,
) -> Result<(Vec<EmbeddedCandidate>, bool)> {
    let mut payloads = scan(file, size, MAX_CANDIDATES + 1, progress)?;
    let more = payloads.len() > MAX_CANDIDATES;
    payloads.truncate(MAX_CANDIDATES);
    Ok((
        payloads
            .into_iter()
            .map(|item| item.into_candidate(source))
            .collect(),
        more,
    ))
}

pub const MAX_COMMENT: usize = u16::MAX as usize;

pub fn comment_bytes(file: &mut File, payload: &Payload) -> Result<Vec<u8>> {
    let length = (payload.info.end - payload.decode_end) as usize;
    let mut bytes = vec![0; length];
    read_at(file, payload.decode_end, &mut bytes)?;
    Ok(bytes)
}

pub fn standalone(file: &mut File, size: u64) -> Result<Option<Payload>> {
    leading_zip(file, size, false)
}

pub fn leading(file: &mut File, size: u64) -> Result<Option<Payload>> {
    leading_zip(file, size, true)
}

fn leading_zip(file: &mut File, size: u64, allow_trailer: bool) -> Result<Option<Payload>> {
    if size < 22 {
        return Ok(None);
    }
    let mut header = [0; 4];
    read_at(file, 0, &mut header)?;
    if !starts_zip(&header) {
        return Ok(None);
    }
    let offset = size.saturating_sub(22 + u64::from(u16::MAX));
    let mut tail = vec![0; (size - offset) as usize];
    read_at(file, offset, &mut tail)?;
    let mut budget = Budget::default();
    let mut verified = None;
    for index in FinderRev::new(END).rfind_iter(&tail).take(32) {
        let footer = &tail[index..];
        if footer.len() < 22 {
            continue;
        }
        let end = 22 + usize::from(word(footer, 20));
        if end > footer.len() || (!allow_trailer && end != footer.len()) {
            continue;
        }
        match candidate(file, size, offset + index as u64, &mut budget) {
            // Ordinary ZIPs start at offset zero. Use the separately validated
            // candidate supplied by the caller for embedded archives.
            Ok(zip) if zip.info.offset == 0 && zip.info.standalone => {
                if verified.replace(zip).is_some() {
                    return Err(Problem::new("archive", "ZIP 含有多个有效的结束目录。"));
                }
            }
            Ok(_) | Err(CandidateError::Invalid) => {}
            Err(CandidateError::Problem(problem)) => return Err(problem),
        }
    }
    Ok(verified)
}

fn scan(
    file: &mut File,
    size: u64,
    maximum: usize,
    mut progress: impl FnMut(u64) -> Result<()>,
) -> Result<Vec<Payload>> {
    let size = search_end(file, size)?;
    let mut bytes = vec![0; BLOCK + END.len() - 1];
    let mut upper = size;
    let mut boundary = size;
    let mut markers = 0;
    let mut payloads = Vec::new();
    let mut budget = Budget::default();
    let finder = FinderRev::new(END);
    while boundary >= 22 && upper >= END.len() as u64 {
        let lower = upper.saturating_sub(BLOCK as u64);
        let block = &mut bytes[..(upper - lower) as usize];
        read_at(file, lower, block)?;
        for index in finder.rfind_iter(block) {
            let offset = lower + index as u64;
            if !boundary.checked_sub(offset).is_some_and(|left| left >= 22) {
                continue;
            }
            markers += 1;
            if markers > 4096 {
                return Err(limit());
            }
            match candidate(file, boundary, offset, &mut budget) {
                Ok(archive) => {
                    // Earlier ZIPs must fit before this one. Its stored
                    // members and comment are not sibling candidates.
                    boundary = archive.info.offset;
                    payloads.push(archive);
                    if payloads.len() == maximum {
                        return Ok(payloads);
                    }
                }
                Err(CandidateError::Invalid) => continue,
                Err(CandidateError::Problem(problem)) => return Err(problem),
            }
        }
        progress(size - lower)?;
        if lower == 0 {
            break;
        }
        upper = boundary.min(lower + END.len() as u64 - 1);
    }
    Ok(payloads)
}

fn limit() -> Problem {
    Problem::new("limit", "内嵌 ZIP 候选过多或目录超出扫描限额。")
}

enum CandidateError {
    Invalid,
    Problem(Problem),
}

impl From<io::Error> for CandidateError {
    fn from(error: io::Error) -> Self {
        Self::Problem(error.into())
    }
}

impl From<Problem> for CandidateError {
    fn from(error: Problem) -> Self {
        Self::Problem(error)
    }
}

use CandidateError::Invalid;
type Checked<T> = std::result::Result<T, CandidateError>;

struct Budget {
    bytes: usize,
    entries: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            bytes: 128 * 1024 * 1024,
            entries: 2 * MAX_ENTRIES,
        }
    }
}

impl Budget {
    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self.bytes.checked_sub(bytes).ok_or_else(limit)?;
        Ok(())
    }

    fn entry(&mut self) -> Result<()> {
        self.entries = self.entries.checked_sub(1).ok_or_else(limit)?;
        Ok(())
    }
}

fn read_at(file: &mut File, offset: u64, bytes: &mut [u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(bytes)
}

fn search_end(file: &mut File, size: u64) -> Result<u64> {
    let mut dos = [0; 64];
    if size < dos.len() as u64 {
        return Ok(size);
    }
    read_at(file, 0, &mut dos)?;
    let pe = u64::from(dword(&dos, 60));
    if !dos.starts_with(b"MZ") || pe < dos.len() as u64 || pe > size - 24 {
        return Ok(size);
    }
    let mut coff = [0; 24];
    read_at(file, pe, &mut coff)?;
    let optional_size = u64::from(word(&coff, 20));
    let optional_at = pe + 24;
    if !coff.starts_with(b"PE\0\0") || !(2..=size - optional_at).contains(&optional_size) {
        return Ok(size);
    }
    let mut optional = [0; 152];
    let available = optional_size.min(optional.len() as u64) as usize;
    read_at(file, optional_at, &mut optional[..available])?;
    let count_at = match word(&optional, 0) {
        0x10b => 92,
        0x20b => 108,
        _ => return Ok(size),
    };
    // The PE certificate table is the fifth data directory and uses a file offset.
    let field = count_at + 4 + 4 * 8;
    if available < field + 8 || dword(&optional, count_at) <= 4 {
        return Ok(size);
    }
    let start = u64::from(dword(&optional, field));
    let length = u64::from(dword(&optional, field + 4));
    if start == 0 && length == 0 {
        return Ok(size);
    }
    if start < optional_at + optional_size || length < 8 || start + length > size {
        return Err(Problem::new("archive", "PE 证书表范围无效。"));
    }
    Ok(start)
}

fn word(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn dword(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn qword(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

// The entry point of a PKZIP split archive is the last disk, which owns the EOCD.
pub(crate) fn split_zip_disks(file: &mut File) -> io::Result<Option<u32>> {
    let length = file.metadata()?.len();
    if length < 22 {
        return Ok(None);
    }
    let mut fixed = [0u8; 22];
    read_at(file, length - 22, &mut fixed)?;
    if fixed.starts_with(END) && word(&fixed, 20) == 0 && word(&fixed, 4) != u16::MAX {
        let disk = word(&fixed, 4);
        return Ok((disk > 0 && word(&fixed, 6) <= disk).then_some(u32::from(disk) + 1));
    }
    let n = length.min(22 + u64::from(u16::MAX) + 20);
    let mut tail = vec![0; n as usize];
    read_at(file, length - n, &mut tail)?;
    for index in FinderRev::new(END).rfind_iter(&tail) {
        let footer = &tail[index..];
        if footer.len() < 22 || 22 + usize::from(word(footer, 20)) != footer.len() {
            continue;
        }
        let disk = word(footer, 4);
        if disk == u16::MAX {
            if let Some(locator) = index.checked_sub(20).map(|i| &tail[i..index])
                && locator.starts_with(LOCATOR)
            {
                let disks = dword(locator, 16);
                if disks > 1 && dword(locator, 4) < disks {
                    return Ok(Some(disks));
                }
            }
        } else if disk > 0 && word(footer, 6) <= disk {
            return Ok(Some(u32::from(disk) + 1));
        } else {
            return Ok(None);
        }
    }
    Ok(None)
}

// For a raw numbered set, directory offsets are relative to the joined
// stream. Check that this part ends at a footer for that stream.
pub fn ends_numbered_set(file: &mut File, part_len: u64, preceding: u64) -> io::Result<bool> {
    let tail_len = part_len.min(22 + u64::from(u16::MAX) + 20);
    let tail_start = part_len - tail_len;
    let mut tail = vec![0; tail_len as usize];
    read_at(file, tail_start, &mut tail)?;
    Ok(FinderRev::new(END).rfind_iter(&tail).any(|index| {
        let footer = &tail[index..];
        if footer.len() < 22
            || dword(footer, 4) != 0
            || word(footer, 8) != word(footer, 10)
            || footer.len() != 22 + usize::from(word(footer, 20))
        {
            return false;
        }
        let end = preceding + tail_start + index as u64;
        let directory_end = u64::from(dword(footer, 12)) + u64::from(dword(footer, 16));
        if let Some(locator) = index.checked_sub(20).map(|start| &tail[start..index])
            && locator.starts_with(LOCATOR)
        {
            return dword(locator, 4) == 0
                && dword(locator, 16) == 1
                && end
                    .checked_sub(76)
                    .is_some_and(|limit| qword(locator, 8) <= limit);
        }
        directory_end == end
    }))
}

struct Directory {
    count: u64,
    size: u64,
    relative: u64,
}

fn candidate(file: &mut File, size: u64, eocd: u64, budget: &mut Budget) -> Checked<Payload> {
    let mut footer = [0; 22];
    read_at(file, eocd, &mut footer)?;
    let decode_end = eocd + 22;
    let comment = u64::from(word(&footer, 20));
    if !footer.starts_with(END) || comment > size - decode_end || dword(&footer, 4) != 0 {
        return Err(Invalid);
    }

    let mut directory = Directory {
        count: word(&footer, 10).into(),
        size: dword(&footer, 12).into(),
        relative: dword(&footer, 16).into(),
    };
    let mut locator = [0; 20];
    if eocd >= 20 {
        read_at(file, eocd - 20, &mut locator)?;
    }
    let zip64 = locator.starts_with(LOCATOR);
    let boundary = if zip64 {
        let (record, values) = zip64_directory(file, eocd - 20, &locator, budget)?;
        directory = values;
        record
    } else {
        if directory.count != u64::from(word(&footer, 8))
            || directory.size == u64::from(u32::MAX)
            || directory.relative == u64::from(u32::MAX)
        {
            return Err(Invalid);
        }
        eocd
    };
    let dir_start = boundary.checked_sub(directory.size).ok_or(Invalid)?;
    let offset = dir_start.checked_sub(directory.relative).ok_or(Invalid)?;
    if zip64 && boundary - offset != qword(&locator, 8) {
        return Err(Invalid);
    }
    if directory.count > MAX_ENTRIES as u64
        || directory.size > MAX_DIRECTORY
        || directory.count * 46 > directory.size
    {
        return Err(Invalid);
    }

    budget.charge(directory.size as usize)?;
    let mut entries = vec![0; directory.size as usize];
    if !entries.is_empty() {
        read_at(file, dir_start, &mut entries)?;
    }
    let mut spans = Vec::new();
    let mut name = Vec::new();
    let mut remaining = entries.as_slice();
    let mut unpacked_bytes = Some(0u64);
    for _ in 0..directory.count {
        budget.entry()?;
        let (span, consumed, unpacked) =
            local_span(file, remaining, offset, dir_start, &mut name, budget)?;
        spans.push(span);
        unpacked_bytes = unpacked_bytes.and_then(|sum| sum.checked_add(unpacked));
        remaining = &remaining[consumed..];
    }
    if !remaining.is_empty() {
        return Err(Invalid);
    }
    spans.sort_unstable();
    if spans.windows(2).any(|pair| pair[0].1 > pair[1].0) {
        return Err(Invalid);
    }
    // A self-extracting ZIP can count its executable prefix in every offset.
    // The original range is portable only when it opens on a ZIP record.
    let first = spans.first().map_or(dir_start, |span| span.0);
    let standalone = if first == offset {
        true
    } else if first - offset == 4 && !spans.is_empty() {
        // Some single-disk archives retain the split marker before the first entry.
        // Disk numbers and all local/central entry bounds were validated above.
        let mut marker = [0; 4];
        read_at(file, offset, &mut marker)?;
        &marker == SPANNING || &marker == TEMP_SPANNING
    } else {
        false
    };
    Ok(Payload {
        info: EmbeddedZip {
            offset,
            end: decode_end + comment,
            zip64,
            standalone,
        },
        decode_end,
        unpacked_bytes,
        entries: directory.count,
    })
}

fn zip64_directory(
    file: &mut File,
    locator_at: u64,
    locator: &[u8; 20],
    budget: &mut Budget,
) -> Checked<(u64, Directory)> {
    if locator_at < 56 || dword(locator, 4) != 0 || dword(locator, 16) != 1 {
        return Err(Invalid);
    }

    // Most writers emit the 56-byte record with no extensible data.
    let mut header = [0; 56];
    let fixed_at = locator_at - 56;
    read_at(file, fixed_at, &mut header)?;
    let record = if header.starts_with(ZIP64_END) && qword(&header, 4) == 44 {
        fixed_at
    } else {
        let lower = locator_at.saturating_sub(BLOCK as u64);
        let mut bytes = vec![0; (locator_at - lower) as usize];
        budget.charge(bytes.len())?;
        read_at(file, lower, &mut bytes)?;
        let at = FinderRev::new(ZIP64_END)
            .rfind_iter(&bytes)
            .find(|&i| {
                bytes.len() - i >= 56 && qword(&bytes, i + 4) == (bytes.len() - i - 12) as u64
            })
            .ok_or(Invalid)?;
        header.copy_from_slice(&bytes[at..at + 56]);
        lower + at as u64
    };
    if qword(&header, 16) != 0 || qword(&header, 24) != qword(&header, 32) {
        return Err(Invalid);
    }
    Ok((
        record,
        Directory {
            count: qword(&header, 32),
            size: qword(&header, 40),
            relative: qword(&header, 48),
        },
    ))
}

fn local_span(
    file: &mut File,
    entry: &[u8],
    offset: u64,
    boundary: u64,
    name: &mut Vec<u8>,
    budget: &mut Budget,
) -> Checked<((u64, u64), usize, u64)> {
    if entry.len() < 46 || !entry.starts_with(b"PK\x01\x02") {
        return Err(Invalid);
    }
    let name_len = usize::from(word(entry, 28));
    let extra_at = 46 + name_len;
    let extra_end = extra_at + usize::from(word(entry, 30));
    let consumed = extra_end + usize::from(word(entry, 32));
    if name_len == 0 || consumed > entry.len() {
        return Err(Invalid);
    }

    let mut unpacked: u64 = dword(entry, 24).into();
    let mut compressed: u64 = dword(entry, 20).into();
    let mut local: u64 = dword(entry, 42).into();
    let mut disk: u64 = word(entry, 34).into();
    if dword(entry, 24) == u32::MAX
        || compressed == u64::from(u32::MAX)
        || local == u64::from(u32::MAX)
        || disk == u64::from(u16::MAX)
    {
        let mut extra = zip64_extra(&entry[extra_at..extra_end])?;
        for field in [&mut unpacked, &mut compressed, &mut local] {
            if *field == u64::from(u32::MAX) {
                if extra.len() < 8 {
                    return Err(Invalid);
                }
                *field = qword(extra, 0);
                extra = &extra[8..];
            }
        }
        if disk == u64::from(u16::MAX) {
            if extra.len() < 4 {
                return Err(Invalid);
            }
            disk = dword(extra, 0).into();
        }
    }
    if disk != 0 || local > boundary - offset || boundary - offset - local < 30 {
        return Err(Invalid);
    }
    let start = offset + local;
    let mut header = [0; 30];
    read_at(file, start, &mut header)?;
    if !header.starts_with(b"PK\x03\x04")
        || dword(&header, 6) != dword(entry, 8)
        || usize::from(word(&header, 26)) != name_len
    {
        return Err(Invalid);
    }
    let header_len = 30 + name_len as u64 + u64::from(word(&header, 28));
    if header_len > boundary - start || compressed > boundary - start - header_len {
        return Err(Invalid);
    }
    budget.charge(name_len)?;
    name.resize(name_len, 0);
    read_at(file, start + 30, name)?;
    if name.as_slice() != &entry[46..extra_at] {
        return Err(Invalid);
    }
    Ok(((start, start + header_len + compressed), consumed, unpacked))
}

fn zip64_extra(mut extras: &[u8]) -> Checked<&[u8]> {
    while extras.len() >= 4 {
        let end = 4 + usize::from(word(extras, 2));
        let data = extras.get(4..end).ok_or(Invalid)?;
        if word(extras, 0) == 1 {
            return Ok(data);
        }
        extras = &extras[end..];
    }
    Err(Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn bounds_scan_to_start_of_pe_certificate_table() {
        for (magic, count_at) in [(0x10bu16, 92), (0x20b, 108)] {
            let mut source = tempfile::tempfile().unwrap();
            let mut bytes = [0u8; 512];
            bytes[..2].copy_from_slice(b"MZ");
            bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
            bytes[64..68].copy_from_slice(b"PE\0\0");
            bytes[84..86].copy_from_slice(&160u16.to_le_bytes());
            let optional = &mut bytes[88..248];
            optional[..2].copy_from_slice(&magic.to_le_bytes());
            optional[count_at..count_at + 4].copy_from_slice(&5u32.to_le_bytes());
            let field = count_at + 4 + 4 * 8;
            optional[field..field + 4].copy_from_slice(&384u32.to_le_bytes());
            optional[field + 4..field + 8].copy_from_slice(&128u32.to_le_bytes());
            source.write_all(&bytes).unwrap();
            assert_eq!(search_end(&mut source, 512).unwrap(), 384);
        }
    }
}
