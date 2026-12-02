use crate::{model::MAX_VOLUMES, paths::open_regular, seven, zip_scan};
use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
enum Family {
    Zip,
    SevenZip,
}

struct Numbered<'a> {
    stem: &'a str,
    index: usize,
    family: Family,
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
        let (_, extension) = stem.rsplit_once('.')?;
        let family = match extension.to_ascii_lowercase().as_str() {
            "zip" | "zipx" => Family::Zip,
            "7z" => Family::SevenZip,
            _ => return None,
        };
        Some(Self {
            stem,
            index,
            family,
        })
    }

    fn part(&self, source: &Path, number: usize) -> PathBuf {
        source.with_file_name(format!("{}.{number:03}", self.stem))
    }

    fn last_part(&self, first: &Path) -> Option<usize> {
        let mut volume = open_regular(first).ok()?;
        let mut header = [0; 32];
        let count = volume.metadata().ok()?.len().min(header.len() as u64) as usize;
        volume.read_exact(&mut header[..count]).ok()?;
        let expected = match self.family {
            Family::Zip if zip_scan::starts_zip(&header[..count]) => None,
            Family::SevenZip if count == 32 && header.starts_with(b"7z\xbc\xaf\x27\x1c") => {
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

#[derive(Default)]
pub struct Resolver {
    sets: HashMap<PathBuf, Option<usize>>,
}

impl Resolver {
    pub fn first(&mut self, source: &Path) -> Option<PathBuf> {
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

#[cfg(any(feature = "desktop", target_os = "macos"))]
pub(crate) const MAX_INCOMING: usize = crate::model::MAX_BATCH * MAX_VOLUMES + 1;

#[cfg(any(feature = "desktop", target_os = "macos"))]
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
