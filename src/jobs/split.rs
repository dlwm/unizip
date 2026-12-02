use super::{ReadAction, Report, reading};
use crate::{
    model::{Encoding, Format, MAX_FILE, MAX_VOLUMES, Outcome, Problem, Result, Split},
    paths,
};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
};

impl Split {
    pub fn new(name: String, format: Format, mib: u32) -> Result<Self> {
        let suffix = match format {
            Format::Zip => ".zip",
            Format::SevenZip => ".7z",
            _ => return Err(Problem::new("options", "目前可创建 ZIP 和 7z 分卷。")),
        };
        let bytes = u64::from(mib) * 1024 * 1024;
        if bytes == 0 || bytes > MAX_FILE {
            return Err(Problem::new(
                "options",
                "分卷大小必须为 1 至 32,768 MiB 的整数。",
            ));
        }
        if !name.to_ascii_lowercase().ends_with(suffix) {
            return Err(Problem::new(
                "options",
                format!("输出名称必须以 {suffix} 结尾。"),
            ));
        }
        // Validate the complete published name and each part name before creating an archive.
        if name.len() + ".volumes".len() > 255 {
            return Err(Problem::new("options", "分卷归档名称过长。"));
        }
        Ok(Self { name, bytes })
    }

    pub fn part(&self, number: usize) -> String {
        format!("{}.{number:03}", self.name)
    }
}

pub fn write_and_verify(
    split: &Split,
    archive: &Path,
    stage: &Path,
    passwords: &[String],
    outcome: Outcome,
    report: &mut Report<'_, impl Write + Send>,
) -> Result<Outcome> {
    let Outcome::Processed { files, bytes, .. } = outcome else {
        return Err(Problem::new("protocol", "无法读取压缩结果。"));
    };
    let mut source = paths::open_regular(archive)?;
    let length = source.metadata()?.len();
    let count = length.div_ceil(split.bytes);
    if count == 0 || count > MAX_VOLUMES as u64 {
        return Err(Problem::new(
            "options",
            "分卷数量超出 128 卷，请增大分卷大小。",
        ));
    }
    let mut copied = 0;
    for number in 1..=count as usize {
        let part = split.part(number);
        let mut target = super::budget::Output::new(&stage.join(&part))?;
        let size = (length - copied).min(split.bytes);
        if io::copy(&mut (&mut source).take(size), &mut target)? != size {
            return Err(Problem::new("io", "读取压缩暂存文件时遇到意外结束。"));
        }
        copied += size;
        report.progress(number, copied, &format!("正在写入 {part}"))?;
    }
    report.progress(0, 0, "正在校验分卷")?;
    let verified = reading(
        &stage.join(split.part(1)),
        Encoding::Auto,
        passwords,
        None,
        ReadAction::Files {
            stage: None,
            selection: None,
            max_bytes: None,
        },
        report,
    )?;
    if !matches!(verified, Outcome::Processed {
        files: actual_files, bytes: actual_bytes, skipped: 0, path: None, ..
    } if actual_files == files && actual_bytes == bytes)
    {
        return Err(Problem::new("archive", "分卷校验结果与压缩结果不一致。"));
    }
    Ok(Outcome::Processed {
        files,
        bytes,
        skipped: 0,
        path: None,
        archive_bytes: None,
        source_mark_unavailable: false,
    })
}

pub fn verify_layout(stage: &Path, split: &Split) -> Result<(usize, u64)> {
    let count = fs::read_dir(stage)?.take(MAX_VOLUMES + 1).count();
    if (1..=MAX_VOLUMES).contains(&count) {
        let mut total_bytes = 0;
        for number in 1..=count {
            let size = paths::open_regular(&stage.join(split.part(number)))?
                .metadata()?
                .len();
            if size == 0 || size > split.bytes || (number < count && size != split.bytes) {
                return Err(Problem::new("archive", "分卷大小与预期不符。"));
            }
            total_bytes += size;
        }
        return Ok((count, total_bytes));
    }
    Err(Problem::new("archive", "分卷数量与预期不符。"))
}
