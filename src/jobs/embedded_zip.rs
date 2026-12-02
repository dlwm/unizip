use super::{ReadAction, Report, reading, verify_embedded_source};
use crate::{
    model::{EmbeddedSource, Encoding, MAX_OUTPUT, Outcome, Problem, Result},
    paths, zip_scan,
};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::Path,
};

struct Input<'a> {
    path: &'a Path,
    file: File,
    source: EmbeddedSource,
    size: u64,
}

impl<'a> Input<'a> {
    fn open(path: &'a Path) -> Result<Self> {
        let file = paths::open_regular(path)?;
        let metadata = file.metadata()?;
        let source = zip_scan::source(&file, &metadata)?;
        Ok(Self {
            path,
            file,
            source,
            size: metadata.len(),
        })
    }

    fn verify(&self) -> Result<()> {
        if zip_scan::source(&self.file, &self.file.metadata()?)? != self.source {
            return Err(zip_scan::changed());
        }
        verify_embedded_source(self.path, &self.source)
    }
}

pub(super) fn copy_bytes(
    input: &mut File,
    output: &mut impl Write,
    length: u64,
    mut progress: impl FnMut(u64) -> Result<()>,
) -> Result<()> {
    let mut buffer = vec![0; 1024 * 1024];
    let mut copied = 0;
    while copied < length {
        let size = (length - copied).min(buffer.len() as u64) as usize;
        let chunk = &mut buffer[..size];
        input.read_exact(chunk).map_err(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                zip_scan::changed()
            } else {
                error.into()
            }
        })?;
        output.write_all(chunk)?;
        copied += chunk.len() as u64;
        progress(copied)?;
    }
    Ok(())
}

pub(super) fn create(
    carrier: &Path,
    archive: &Path,
    name: &str,
    stage: &Path,
    report: &mut Report<'_, impl Write + Send>,
) -> Result<Outcome> {
    let mut carrier = Input::open(carrier)?;
    let mut archive = Input::open(archive)?;
    if carrier.size == 0 || carrier.source.identity == archive.source.identity {
        return Err(Problem::new(
            "options",
            "请选择一个与 ZIP 不同的非空载体文件。",
        ));
    }
    let bytes = carrier.size.saturating_add(archive.size);
    if bytes > MAX_OUTPUT {
        return Err(Problem::new("limit", "载体与 ZIP 的合计大小超过 128 GiB。"));
    }
    let zip = zip_scan::standalone(&mut archive.file, archive.size)?
        .ok_or_else(|| Problem::new("options", "请选择完整、可独立打开的 ZIP 或 ZIP64。"))?;
    archive.file.rewind()?;

    // Use the final name when probing since some outer-format readers consult its suffix.
    let verification_dir = stage.with_file_name("embedded-output");
    fs::create_dir(&verification_dir)?;
    let staged_file = paths::output_path(&verification_dir, name)?;
    let mut output = super::budget::Output::new(&staged_file)?;
    copy_bytes(&mut carrier.file, &mut output, carrier.size, |copied| {
        report.progress(0, copied, "正在复制载体文件")
    })?;
    copy_bytes(&mut archive.file, &mut output, archive.size, |copied| {
        report.progress(0, carrier.size + copied, "正在追加 ZIP")
    })?;
    output.flush()?;
    drop(output);

    let listing = reading(
        &staged_file,
        Encoding::Auto,
        &[],
        None,
        ReadAction::List,
        report,
    );
    match listing {
        Ok(Outcome::Listing { listing })
            if listing.embedded_zip.as_ref().is_some_and(|payload| {
                payload.standalone && payload.offset == carrier.size && payload.end == bytes
            }) => {}
        Err(error) if !matches!(error.code, "archive" | "password") => return Err(error),
        _ => {
            return Err(Problem::new(
                "options",
                "此载体的外层格式会影响内嵌 ZIP 识别，请换一个载体文件。",
            ));
        }
    }
    carrier.verify()?;
    archive.verify()?;
    fs::rename(staged_file, stage)?;
    Ok(Outcome::Processed {
        files: zip.entries as usize,
        bytes,
        skipped: 0,
        path: None,
        archive_bytes: None,
        source_mark_unavailable: false,
    })
}
