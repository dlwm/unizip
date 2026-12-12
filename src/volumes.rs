use crate::{model::MAX_VOLUMES, paths::open_regular, seven, zip_scan};
use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
};

struct Numbered<'a> {
    stem: &'a str,
    index: usize,
}

impl<'a> Numbered<'a> {
    fn from_path(path: &'a Path) -> Option<Self> {
        let (stem, digits) = path.file_name()?.to_str()?.rsplit_once('.')?;
        if digits.len() != 3 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let index: usize = digits.parse().ok()?;
        if !(1..=MAX_VOLUMES).contains(&index) {
            return None;
        }
        Some(Self { stem, index })
    }

    fn part(&self, source: &Path, number: usize) -> PathBuf {
        source.with_file_name(format!("{}.{number:03}", self.stem))
    }

    fn last_part(&self, first: &Path) -> Option<usize> {
        let mut volume = open_regular(first).ok()?;
        let mut header = [0; 32];
        let count = volume.metadata().ok()?.len().min(header.len() as u64) as usize;
        volume.read_exact(&mut header[..count]).ok()?;
        let expected = match &header[..count] {
            h if zip_scan::starts_zip(h) => None,
            h if count == 32 && h.starts_with(b"7z\xbc\xaf\x27\x1c") => {
                let offset = u64::from_le_bytes(header[12..20].try_into().ok()?);
                let size = u64::from_le_bytes(header[20..28].try_into().ok()?);
                Some(32u64.checked_add(offset)?.checked_add(size)?)
            }
            _ => return None,
        };
        let mut preceding = 0u64;
        for index in 1..=MAX_VOLUMES {
            if index > 1 {
                volume = open_regular(&self.part(first, index)).ok()?;
            }
            let length = volume.metadata().ok()?.len();
            if length == 0 {
                return None;
            }
            let total = preceding.checked_add(length)?;
            if let Some(expected) = expected {
                if total >= expected {
                    return (total == expected).then_some(index);
                }
            } else if zip_scan::ends_numbered_set(&mut volume, length, preceding).ok()? {
                return Some(index);
            }
            preceding = total;
        }
        None
    }
}

struct RarPart<'a> {
    prefix: &'a str,
    marker: &'a str,
    digits: &'a str,
    extension: &'a str,
    index: usize,
}

impl<'a> RarPart<'a> {
    fn parse(path: &'a Path) -> Option<Self> {
        let (stem, extension) = path.file_name()?.to_str()?.rsplit_once('.')?;
        let (prefix, part) = stem.rsplit_once('.')?;
        let marker = part.get(..4)?;
        let digits = part.get(4..)?;
        if !extension.eq_ignore_ascii_case("rar")
            || !marker.eq_ignore_ascii_case("part")
            || !digits.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        let index = digits.parse::<usize>().ok()?;
        (1..=MAX_VOLUMES).contains(&index).then_some(Self {
            prefix,
            marker,
            digits,
            extension,
            index,
        })
    }

    fn name(&self, index: usize, width: usize) -> String {
        format!(
            "{}.{}{index:0width$}.{}",
            self.prefix, self.marker, self.extension
        )
    }

    fn first(&self, source: &Path) -> Option<PathBuf> {
        if self.index == 1 {
            return None;
        }
        let header = rar_volume_header(source)?;
        let first_header = match header {
            RarHeader::Four { first: false } => RarHeader::Four { first: true },
            RarHeader::Five(number) if number == (self.index - 1) as u64 => RarHeader::Five(0),
            _ => return None,
        };

        // part10 can follow either part1 or part01. Only redirect to an unambiguous first volume.
        let width = self.digits.len();
        let min_width = if self.digits.starts_with('0') {
            width
        } else {
            1
        };
        let mut candidates = (min_width..=width)
            .map(|w| source.with_file_name(self.name(1, w)))
            .filter(|path| rar_volume_header(path) == Some(first_header));
        let first = candidates.next()?;
        candidates.next().is_none().then_some(first)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RarHeader {
    Four { first: bool },
    Five(u64),
}

fn rar_volume_header(source: &Path) -> Option<RarHeader> {
    let mut file = open_regular(source).ok()?;
    let mut bytes = [0; 512];
    let n = file.metadata().ok()?.len().min(bytes.len() as u64) as usize;
    file.read_exact(&mut bytes[..n]).ok()?;
    let header = &bytes[..n];
    if header.starts_with(b"Rar!\x1a\x07\x00") {
        if header.len() < 20 || header[9] != 0x73 {
            return None;
        }
        let flags = u16::from_le_bytes([header[10], header[11]]);
        let size = u16::from_le_bytes([header[12], header[13]]);
        return (flags & 1 != 0 && size >= 13).then_some(RarHeader::Four {
            first: flags & 0x100 != 0,
        });
    }
    let mut data = header.strip_prefix(b"Rar!\x1a\x07\x01\x00")?.get(4..)?;
    let size = usize::try_from(vint(&mut data)?).ok()?;
    let mut data = data.get(..size.min(data.len()))?;
    if vint(&mut data)? != 1 {
        return None;
    }
    let flags = vint(&mut data)?;
    if flags & 1 != 0 {
        vint(&mut data)?;
    }
    if flags & 2 != 0 {
        vint(&mut data)?;
    }
    let archive_flags = vint(&mut data)?;
    if archive_flags & 1 == 0 {
        return None;
    }
    let number = if archive_flags & 2 != 0 {
        vint(&mut data)?
    } else {
        0
    };
    Some(RarHeader::Five(number))
}

/// Only a confirmed first volume may contribute a set name. A standalone
/// archive can legitimately have a name such as "lecture.part1.rar".
pub(crate) fn rar_set_stem(source: &Path) -> Option<&str> {
    let part = RarPart::parse(source)?;
    if part.index != 1
        || crate::paths::archive_path(part.prefix).as_deref().ok() != Some(part.prefix)
    {
        return None;
    }
    matches!(
        rar_volume_header(source)?,
        RarHeader::Four { first: true } | RarHeader::Five(0)
    )
    .then_some(part.prefix)
}

fn vint(input: &mut &[u8]) -> Option<u64> {
    let mut number = 0;
    for shift in (0..=63).step_by(7) {
        let (&byte, remainder) = input.split_first()?;
        *input = remainder;
        if shift == 63 && byte > 1 {
            return None;
        }
        number |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(number);
        }
    }
    None
}

// Look only between observed numbers. A decoder asking for the next part
// after the last one is normal and does not establish that a file is missing.
pub(super) fn missing_numbered_member<'a>(
    source: &Path,
    members: impl Iterator<Item = &'a Path>,
) -> Option<String> {
    if let Some(terminal) = missing_zip_terminal(source) {
        return Some(terminal);
    }
    if let Some(numbered) = Numbered::from_path(source) {
        if !["zip", "zipx", "7z"].iter().any(|ext| {
            Path::new(numbered.stem)
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case(ext))
        }) {
            let mut file = open_regular(&numbered.part(source, 1)).ok()?;
            let mut bytes = [0; 8];
            let n = file.read(&mut bytes).ok()?;
            if !zip_scan::starts_zip(&bytes[..n]) && !bytes[..n].starts_with(b"7z\xbc\xaf\x27\x1c")
            {
                return None;
            }
        }
        let last = members
            .filter_map(Numbered::from_path)
            .filter(|other| numbered.stem.eq_ignore_ascii_case(other.stem))
            .map(|other| other.index)
            .max()
            .unwrap_or(numbered.index);
        return first_gap(last, |index| numbered.part(source, index));
    }

    // Use the spelling and padding from the first RAR volume. A solitary
    // part10.rar does not tell us whether its first volume was part1 or part01.
    let first = RarPart::parse(source)?;
    if first.index != 1 {
        return None;
    }
    let last = members
        .filter_map(|path| {
            let other = RarPart::parse(path)?;
            let expected = first.name(other.index, first.digits.len());
            path.file_name()?
                .to_str()?
                .eq_ignore_ascii_case(&expected)
                .then_some(other.index)
        })
        .max()?;
    first_gap(last, |index| {
        source.with_file_name(first.name(index, first.digits.len()))
    })
}

fn missing_zip_terminal(source: &Path) -> Option<String> {
    let disk = zip_disk_index(source.extension()?.to_str()?)?;
    if disk == 1 {
        // The reader already handles the leading ZIP records in the first disk.
        return None;
    }
    let mut first = open_regular(&source.with_extension("z01"))
        .or_else(|_| open_regular(&source.with_extension("Z01")))
        .ok()?;
    let mut header = [0; 8];
    first.read_exact(&mut header).ok()?;
    let length = first.metadata().ok()?.len();
    if &header != b"PK\x07\x08PK\x03\x04"
        || zip_scan::ends_numbered_set(&mut first, length, 0).ok()?
    {
        return None;
    }
    let terminal = source.with_extension("zip");
    let name = terminal.file_name()?.to_str()?;
    let directory = source
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    for entry in std::fs::read_dir(directory).ok()? {
        if entry
            .ok()?
            .file_name()
            .to_str()
            .is_some_and(|leaf| leaf.eq_ignore_ascii_case(name))
        {
            return None;
        }
    }
    crate::paths::archive_path(name)
        .ok()
        .filter(|safe| safe == name)
}

fn first_gap(last: usize, part: impl Fn(usize) -> PathBuf) -> Option<String> {
    for index in 1..last {
        let candidate = part(index);
        match std::fs::symlink_metadata(&candidate) {
            Ok(meta) if meta.is_file() && !crate::paths::is_redirected(&meta) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let name = candidate.file_name()?.to_str()?;
                return crate::paths::archive_path(name)
                    .ok()
                    .filter(|safe| safe == name);
            }
            // An inaccessible or redirected entry is not evidence of a missing part.
            _ => return None,
        }
    }
    None
}

pub(crate) fn zip_disk_index(ext: &str) -> Option<u32> {
    let digits = ext.strip_prefix(['z', 'Z'])?;
    if !(2..=3).contains(&digits.len())
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || (digits.len() == 3 && digits.starts_with('0'))
    {
        return None;
    }
    let n = digits.parse().ok()?;
    (n > 0 && n < MAX_VOLUMES as u32).then_some(n)
}

pub(crate) fn zip_disk_count(path: &Path) -> Option<u32> {
    if !path.extension()?.eq_ignore_ascii_case("zip") {
        return None;
    }
    zip_scan::split_zip_disks(&mut open_regular(path).ok()?).ok()?
}

#[derive(Default)]
pub struct Resolver {
    sets: HashMap<PathBuf, Option<usize>>,
    split_zip: HashMap<PathBuf, Option<(PathBuf, u32)>>,
}

impl Resolver {
    pub fn first(&mut self, source: &Path) -> Option<PathBuf> {
        if let Some(ext) = source.extension().and_then(|ext| ext.to_str())
            && let Some(disk) = zip_disk_index(ext)
        {
            let mut f = open_regular(source).ok()?;
            let mut header = [0; 8];
            let n = f.read(&mut header).ok()?;
            if seven::Spec::by_content(source, &header[..n], true).is_some()
                || (zip_scan::starts_zip(&header[..n]) && {
                    let length = f.metadata().ok()?.len();
                    zip_scan::ends_numbered_set(&mut f, length, 0).ok()?
                })
            {
                return None;
            }
            let key = source.with_extension("zip");
            let entry = self.split_zip.entry(key.clone()).or_insert_with(|| {
                // Explorer supplies the real spelling when the terminal disk is selected.
                // Use that same spelling for a continuation, including on case-insensitive disks.
                let directory = key
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(Path::new("."));
                let name = key.file_name()?.to_str()?;
                let mut matches = std::fs::read_dir(directory).ok()?.filter_map(|item| {
                    let leaf = item.ok()?.file_name();
                    if !leaf.to_str()?.eq_ignore_ascii_case(name) {
                        return None;
                    }
                    let path = key.with_file_name(leaf);
                    Some((path.clone(), zip_disk_count(&path)?))
                });
                let found = matches.next()?;
                matches.next().is_none().then_some(found)
            });
            return entry
                .as_ref()
                .filter(|(_, count)| disk < *count)
                .map(|(path, _)| path.clone());
        }
        if let Some(rar) = RarPart::parse(source) {
            return rar.first(source);
        }
        let numbered = Numbered::from_path(source)?;
        if numbered.index == 1 {
            return None;
        }
        let mut file = open_regular(source).ok()?;
        let part_len = file.metadata().ok()?.len();
        let mut header = [0; 8];
        let count = file.read(&mut header).ok()?;
        let header = &header[..count];
        // A ZIP can start a later part exactly on a local file header.
        // Prefer it as an independent archive only if its footer agrees.
        if zip_scan::starts_zip(header)
            && zip_scan::ends_numbered_set(&mut file, part_len, 0).ok()?
        {
            return None;
        }
        if seven::Spec::by_content(source, header, true).is_some()
            || [
                b"\x1f\x8b\x08".as_slice(),
                b"BZh",
                b"\xfd7zXZ\x00",
                b"\x28\xb5\x2f\xfd",
                b"\x04\x22\x4d\x18",
            ]
            .iter()
            .any(|marker| header.starts_with(marker))
        {
            return None;
        }
        let first = numbered.part(source, 1);
        let last = self
            .sets
            .entry(first.clone())
            .or_insert_with(|| numbered.last_part(&first));
        last.filter(|last| numbered.index <= *last).map(|_| first)
    }
}

pub(crate) const MAX_INCOMING: usize = crate::model::MAX_BATCH * MAX_VOLUMES + 1;

pub(crate) fn batch_inputs(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut volumes = Resolver::default();
    let mut seen = std::collections::HashSet::new();
    paths
        .into_iter()
        .take(MAX_INCOMING)
        .map(|path| volumes.first(&path).unwrap_or(path))
        .filter(|path| seen.insert(path.clone()))
        .take(crate::model::MAX_BATCH + 1)
        .collect()
}

#[cfg(all(test, any(feature = "desktop", target_os = "macos")))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn rar4_batch_groups_only_confirmed_volumes_with_an_unambiguous_first() {
        let directory = tempfile::tempdir().unwrap();
        let path = |name| directory.path().join(name);
        let first = path("BAW2.part1.rar");
        let second = path("BAW2.part2.rar");
        let tenth = path("BAW2.part10.rar");
        let independent = path("BAW2.part3.rar");
        let other = path("Other.part2.rar");
        // RAR4 main header flags differ between the first volume and a continuation.
        let mut header = *b"Rar!\x1a\x07\0\xd4\x8e\x73\x1d\x01\x0d\0\0\0\0\0\0\0";
        fs::write(&first, header).unwrap();
        header[7..9].copy_from_slice(&[0x97, 0x9a]);
        header[11] = 0;
        for continuation in [&second, &tenth, &other] {
            fs::write(continuation, header).unwrap();
        }
        fs::write(&independent, b"independent archive").unwrap();
        assert_eq!(
            batch_inputs([&second, &independent, &first, &tenth, &other].map(PathBuf::clone)),
            [first.clone(), independent, other]
        );
        assert_eq!(rar_set_stem(&first), Some("BAW2"));
        assert_eq!(rar_set_stem(&second), None);
        let single = path("Lecture.part1.rar");
        header[10] &= !1;
        fs::write(&single, header).unwrap();
        assert_eq!(rar_set_stem(&single), None);
        fs::copy(&first, path("BAW2.part01.rar")).unwrap();
        assert_eq!(rar_set_stem(&path("BAW2.part01.rar")), Some("BAW2"));
        assert_eq!(Resolver::default().first(&tenth), None);
    }
}
