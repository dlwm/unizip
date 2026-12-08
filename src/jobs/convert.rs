use super::{ReadAction, Report, create, reading, verify_embedded_source};
use crate::{
    codec::{Api, Writer},
    model::{
        Conversion, CreateSettings, EmbeddedTarget, Encoding, Format, Outcome, Problem, Result,
    },
    paths, zip_scan,
};
use std::{fs, io::Write, path::Path};

pub(super) fn extension(format: Format) -> &'static str {
    match format {
        Format::Zip => ".zip",
        Format::SevenZip => ".7z",
        Format::Tar => ".tar",
        Format::TarGz => ".tar.gz",
    }
}

pub(super) fn validate(name: &str, conversion: &Conversion) -> Result<()> {
    let extension = extension(conversion.format);
    if !name.to_ascii_lowercase().ends_with(extension) {
        return Err(Problem::new(
            "options",
            format!("输出名称应以 {extension} 结尾。"),
        ));
    }
    conversion.validate()
}

pub(super) fn run(
    source: &Path,
    encoding: Encoding,
    embedded: Option<&EmbeddedTarget>,
    stage: &Path,
    conversion: &Conversion,
    passwords: &[String],
    report: &mut Report<'_, impl Write + Send>,
) -> Result<Outcome> {
    conversion.validate()?;
    let input = paths::open_regular(source)?;
    let stamp = zip_scan::source(&input, &input.metadata()?)?;
    let contents = stage.with_file_name("contents");
    fs::create_dir(&contents)?;
    let extracted = reading(
        source,
        encoding,
        passwords,
        embedded,
        ReadAction::Files {
            stage: Some(&contents),
            selection: None,
            max_bytes: None,
        },
        report,
    )?;
    let expected = completed(&extracted)?;
    verify_embedded_source(source, &stamp)
        .map_err(|_| Problem::new("changed", "源归档在转换期间发生变化。请重新打开后再试。"))?;

    let mut roots = fs::read_dir(&contents)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    roots.sort_unstable();

    let output_passwords = conversion.protection.passwords();
    let written = if roots.is_empty() && output_passwords.is_empty() {
        let api = Api::new()?;
        Writer::open(&api, stage, conversion.format, conversion.level, &[])?.finish()?;
        Outcome::Processed {
            files: 0,
            bytes: 0,
            skipped: 0,
            path: None,
            archive_bytes: None,
            source_mark_unavailable: false,
        }
    } else {
        if roots.is_empty() {
            return Err(Problem::new(
                "options",
                "空归档没有可加密的内容。可选择不加密后再试。",
            ));
        }
        create(
            stage,
            roots,
            CreateSettings {
                format: conversion.format,
                level: conversion.level,
                encrypt_names: conversion.protection.encrypt_names(),
                source_delivery: false,
            },
            output_passwords,
            report,
        )?
    };
    let verified = reading(
        stage,
        Encoding::Auto,
        output_passwords,
        None,
        ReadAction::Files {
            stage: None,
            selection: None,
            max_bytes: None,
        },
        report,
    )?;
    if completed(&written)? != expected || completed(&verified)? != expected {
        return Err(Problem::new(
            "archive",
            "转换结果的文件数或字节数与源归档不符。",
        ));
    }
    Ok(written)
}

fn completed(outcome: &Outcome) -> Result<(usize, u64)> {
    match outcome {
        Outcome::Processed {
            files,
            bytes,
            skipped: 0,
            ..
        } => Ok((*files, *bytes)),
        Outcome::Processed { .. } => Err(Problem::new(
            "unsafe_path",
            "归档包含无法安全转换的条目。请检查归档中的路径、链接和特殊文件。",
        )),
        _ => Err(Problem::new("protocol", "转换未返回完整的归档结果。")),
    }
}
