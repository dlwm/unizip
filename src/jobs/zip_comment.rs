use super::Report;
use crate::{
    model::{EmbeddedSource, MAX_OUTPUT, Outcome, Problem, Result},
    paths, zip_scan,
};
use std::{
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

pub(super) fn validate(text: &str) -> Result<()> {
    if text.len() > zip_scan::MAX_COMMENT {
        return Err(Problem::new("options", "ZIP 注释最多 65,535 字节。"));
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return Err(Problem::new("options", "ZIP 注释含有不可写入的控制字符。"));
    }
    Ok(())
}

fn write(file: &mut (impl Write + Seek), zip: &zip_scan::Payload, bytes: &[u8]) -> Result<u64> {
    let length = u16::try_from(bytes.len())
        .map_err(|_| Problem::new("options", "ZIP 注释最多 65,535 字节。"))?;
    file.seek(SeekFrom::Start(zip.decode_end - 2))?;
    file.write_all(&length.to_le_bytes())?;
    file.write_all(bytes)?;
    Ok(zip.decode_end + u64::from(length))
}

pub(super) fn apply_to_created(stage: &Path, comment: &[u8]) -> Result<()> {
    if comment.is_empty() {
        return Ok(());
    }
    // Only newly generated files inside the private staging directory reach here.
    let mut file = paths::open_existing(stage, true)?;
    let size = file.metadata()?.len();
    let zip = zip_scan::standalone(&mut file, size)?
        .ok_or_else(|| Problem::new("archive", "无法定位新建 ZIP 的注释区。"))?;
    let end = write(&mut file, &zip, comment)?;
    file.set_len(end)?;
    file.flush()?;
    Ok(())
}

pub(super) fn copy(
    source: &Path,
    expected: &EmbeddedSource,
    comment: &str,
    stage: &Path,
    report: &mut Report<'_, impl Write>,
) -> Result<Outcome> {
    validate(comment)?;
    let changed = || Problem::new("changed", "ZIP 文件已变化，请重新打开后再修改注释。");
    let mut input = paths::open_regular(source).map_err(|_| changed())?;
    let metadata = input.metadata()?;
    if &zip_scan::source(&input, &metadata)? != expected {
        return Err(changed());
    }
    let zip = zip_scan::standalone(&mut input, metadata.len())?
        .ok_or_else(|| Problem::new("options", "此归档无法作为独立 ZIP 修改注释。"))?;
    if zip.decode_end + comment.len() as u64 > MAX_OUTPUT {
        return Err(Problem::new("limit", "ZIP 副本超过 128 GiB。"));
    }
    input.seek(SeekFrom::Start(0))?;
    let mut output = super::budget::Output::new(stage)?;
    let mut buffer = vec![0; 1024 * 1024];
    let mut remaining = zip.decode_end;
    while remaining > 0 {
        let count = remaining.min(buffer.len() as u64) as usize;
        input.read_exact(&mut buffer[..count])?;
        output.write_all(&buffer[..count])?;
        remaining -= count as u64;
        report.progress(0, zip.decode_end - remaining, "正在保存 ZIP 注释副本")?;
    }
    let end = write(&mut output, &zip, comment.as_bytes())?;
    output.set_len(end)?;
    output.flush()?;
    let reopened = paths::open_regular(source).map_err(|_| changed())?;
    if &zip_scan::source(&input, &input.metadata()?)? != expected
        || &zip_scan::source(&reopened, &reopened.metadata()?)? != expected
    {
        return Err(changed());
    }
    Ok(Outcome::Processed {
        files: zip.entries as usize,
        bytes: end,
        skipped: 0,
        path: None,
        archive_bytes: None,
        source_mark_unavailable: false,
    })
}
