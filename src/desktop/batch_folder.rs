use crate::{
    model::{Problem, Result},
    paths::open_regular,
    seven, zip_scan,
};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_SCAN_ENTRIES: usize = 8192;

pub(super) fn candidates(directory: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for (index, entry) in fs::read_dir(directory)?.enumerate() {
        if index == MAX_SCAN_ENTRIES {
            return Err(Problem::new(
                "limit",
                "文件夹项目超过 8,192 项，请改用「添加归档」选择要处理的文件。",
            ));
        }
        let entry = entry?;
        if entry.file_type()?.is_file() {
            let path = entry.path();
            if path.to_str().is_some() && archive_candidate(&path) {
                paths.push(path);
            }
        }
    }
    paths.sort_unstable();
    Ok(paths)
}

fn archive_candidate(path: &Path) -> bool {
    let Ok(file) = open_regular(path) else {
        return false;
    };
    let mut header = Vec::with_capacity(512);
    if file.take(512).read_to_end(&mut header).is_err() {
        return has_archive_extension(path);
    }
    if rar5_continuation(&header) {
        return false;
    }
    let signatures: &[&[u8]] = &[
        b"\x1f\x8b\x08",
        b"\x1f\x9d",
        b"BZh",
        b"\xfd7zXZ\x00",
        b"\x28\xb5\x2f\xfd",
        b"\x04\x22\x4d\x18",
        b"LZIP",
        b"070701",
        b"070702",
        b"070707",
        b"!<arch>\n",
        b"MSCF",
        b"xar!",
        b"\x60\xea",
        b"\xed\xab\xee\xdb",
    ];
    has_archive_extension(path)
        || zip_scan::starts_zip(&header)
        || (seven::Spec::by_content(path, &header, true).is_some()
            && !header.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1"))
        || header.get(257..262) == Some(b"ustar")
        || signatures
            .iter()
            .any(|signature| header.starts_with(signature))
}

fn has_archive_extension(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    let extension = extension.to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "zip"
            | "zipx"
            | "7z"
            | "rar"
            | "tar"
            | "tgz"
            | "tbz"
            | "tbz2"
            | "txz"
            | "tzst"
            | "gz"
            | "bz2"
            | "xz"
            | "zstd"
            | "zst"
            | "lz4"
            | "lz"
            | "lzma"
            | "z"
            | "ar"
            | "cpio"
            | "cab"
            | "lha"
            | "lzh"
            | "arj"
            | "xar"
            | "deb"
            | "rpm"
            | "iso"
            | "udf"
            | "dmg"
            | "msi"
            | "wim"
            | "chm"
            | "warc"
            | "wacz"
            | "vhd"
            | "vhdx"
            | "vmdk"
            | "vdi"
            | "qcow"
            | "qcow2"
            | "squashfs"
    ) || (extension == "001"
        && path
            .file_stem()
            .and_then(|stem| Path::new(stem).extension())
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                ["zip", "zipx", "7z"]
                    .iter()
                    .any(|kind| ext.eq_ignore_ascii_case(kind))
            }))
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

// The unencrypted RAR5 main header identifies continuation volumes.
fn rar5_continuation(header: &[u8]) -> bool {
    fn volume_number(header: &[u8]) -> Option<u64> {
        let mut header = header.strip_prefix(b"Rar!\x1a\x07\x01\x00")?.get(4..)?;
        let size = usize::try_from(vint(&mut header)?).ok()?;
        let mut header = header.get(..size)?;
        if vint(&mut header)? != 1 {
            return None;
        }
        let common_flags = vint(&mut header)?;
        if common_flags & 1 != 0 {
            let _ = vint(&mut header)?;
        }
        if common_flags & 2 != 0 {
            let _ = vint(&mut header)?;
        }
        let archive_flags = vint(&mut header)?;
        if archive_flags & 3 != 3 {
            return None;
        }
        vint(&mut header)
    }
    volume_number(header).is_some_and(|number| number > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_names_and_signatures_in_only_the_selected_folder() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        // A genuine empty ZIP under a video extension.
        fs::write(
            root.join("01.mp4"),
            [b"PK\x05\x06".as_slice(), &[0; 18]].concat(),
        )
        .unwrap();
        fs::write(root.join("02.damaged.ZIP"), b"needs archive validation").unwrap();
        fs::write(root.join("notes.txt"), b"ordinary text").unwrap();
        fs::write(root.join("word.doc"), b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1").unwrap();
        fs::create_dir(root.join("child")).unwrap();
        fs::write(root.join("child/ignore.zip"), b"another archive").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("01.mp4"), root.join("linked.zip")).unwrap();
        assert_eq!(
            candidates(root).unwrap(),
            ["01.mp4", "02.damaged.ZIP"].map(|name| root.join(name))
        );
    }

    #[test]
    fn queues_only_the_first_volume_of_an_unencrypted_rar5_set() {
        let folder = tempfile::tempdir().unwrap();
        let first = folder.path().join("pack.part01.rar");
        // Main headers from libarchive's test_read_format_rar5_multiarchive fixture.
        fs::write(
            &first,
            b"Rar!\x1a\x07\x01\x00U\x00A\xcf\x0c\x01\x05\x08\x01\x07\x01\x01\xef\xf6\x80\x80\x00",
        )
        .unwrap();
        fs::write(
            folder.path().join("pack.part02.rar"),
            b"Rar!\x1a\x07\x01\x00\xba\xa2*\xd1\x0d\x01\x05\x08\x03\x01\x07\x01\x01\xef\xf6\x80\x80\x00",
        )
        .unwrap();
        assert_eq!(candidates(folder.path()).unwrap(), [first]);
    }
}
