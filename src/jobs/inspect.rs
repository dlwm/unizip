use super::Report;
use crate::{
    model::{EmbeddedSource, EmbeddedTarget, MAX_OUTPUT, Outcome, Problem, Result},
    paths, zip_scan,
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

fn changed() -> Problem {
    Problem::new("changed", "归档文件已变化，请重新打开后查看属性。")
}

pub(super) fn run(
    source: &Path,
    embedded: Option<&EmbeddedTarget>,
    expected: Option<&EmbeddedSource>,
    comment: bool,
    digest: bool,
    report: &mut Report<'_, impl Write>,
) -> Result<Outcome> {
    let mut file = paths::open_regular(source)?;
    let metadata = file.metadata()?;
    let length = metadata.len();
    let stamp = zip_scan::source(&file, &metadata)?;
    if expected.is_some_and(|expected| expected != &stamp)
        || embedded.is_some_and(|target| target.source != stamp)
    {
        return Err(changed());
    }
    let payload = embedded
        .map(|target| zip_scan::selected(&mut file, length, target))
        .transpose()?;
    let (offset, end) = payload
        .as_ref()
        .map_or((0, length), |zip| (zip.info.offset, zip.info.end));
    let bytes = end - offset;
    let standalone = if comment && payload.is_none() {
        zip_scan::standalone(&mut file, length)?
    } else {
        None
    };
    let comment_source = if comment {
        payload.as_ref().or(standalone.as_ref())
    } else {
        None
    };
    let zip_comment = comment_source
        .map(|zip| zip_scan::comment_bytes(&mut file, zip))
        .transpose()?
        .filter(|bytes| !bytes.is_empty())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let sha256 = if digest {
        Some(hash(&mut file, offset, bytes, report)?)
    } else {
        None
    };
    let reopened = paths::open_regular(source).map_err(|_| changed())?;
    if zip_scan::source(&file, &file.metadata()?)? != stamp
        || zip_scan::source(&reopened, &reopened.metadata()?)? != stamp
    {
        return Err(changed());
    }
    Ok(Outcome::ArchiveDetails {
        bytes,
        stamp,
        zip_comment,
        sha256,
        can_edit_comment: standalone.is_some(),
    })
}

fn hash(
    file: &mut File,
    offset: u64,
    length: u64,
    report: &mut Report<'_, impl Write>,
) -> Result<String> {
    if length > MAX_OUTPUT {
        return Err(Problem::new("limit", "计算 SHA-256 的数据超过 128 GiB。"));
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut hash = Sha256::new();
    let mut remaining = length;
    let mut buffer = vec![0; 1024 * 1024];
    while remaining > 0 {
        let count = remaining.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..count])?;
        hash.update(&buffer[..count]);
        remaining -= count as u64;
        report.progress(0, length - remaining, "正在计算 SHA-256")?;
    }
    Ok(format!("{:x}", hash.finalize()))
}
