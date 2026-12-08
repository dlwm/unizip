use super::{Cancellation, cancelled};
use crate::{
    model::{ExtractionLayout, Problem, Result},
    paths::{self, PathTree},
};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

// Called after verification, inside the private staging directory. Its owner
// removes both trees on failure, and only the result root can be published.
pub(super) fn apply(
    stage: &Path,
    layout: ExtractionLayout,
    cancellation: &Cancellation,
) -> Result<()> {
    match layout {
        ExtractionLayout::Preserve => Ok(()),
        ExtractionLayout::StripOuter => strip_outer(stage),
        ExtractionLayout::Flat => {
            let source = stage.with_file_name("layout-source");
            fs::rename(stage, &source)?;
            fs::create_dir(stage)?;
            flatten(&source, stage, &mut PathTree::default(), cancellation)
        }
    }
}

fn sole_item(stage: &Path) -> Result<Option<fs::DirEntry>> {
    let mut items = fs::read_dir(stage)?;
    let first = items.next().transpose()?;
    if items.next().transpose()?.is_some() {
        return Ok(None);
    }
    Ok(first)
}

pub(super) fn publish_smart(
    stage: &Path,
    target: PathBuf,
    keep_both: bool,
    cancellation: &Cancellation,
) -> Result<PathBuf> {
    let is_cancelled = || cancellation.is_cancelled();
    let Some(item) = sole_item(stage)? else {
        return paths::publish_output(stage, target, keep_both, "", is_cancelled);
    };
    // Keep the existing same-volume, atomic, no-replacement publication.
    let output = target.with_file_name(item.file_name());
    let ext = file_suffix(&output, item.file_type()?.is_file());
    let result = paths::publish_output(&item.path(), output.clone(), keep_both, ext, is_cancelled);
    result.map_err(|error| {
        if error.code == "exists" {
            Problem::new(
                "exists",
                "同名输出已存在。可保留两份、更换保存位置，或改用新建文件夹。",
            )
        } else {
            error
        }
    })
}

pub(super) fn file_suffix(path: &Path, is_file: bool) -> &str {
    if !is_file {
        return "";
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    match name.rfind('.') {
        Some(dot) if dot > 0 && name.len() - dot <= 64 => &name[dot..],
        _ => "",
    }
}

fn strip_outer(stage: &Path) -> Result<()> {
    let Some(only) = sole_item(stage)? else {
        return Ok(());
    };
    if !only.file_type()?.is_dir() {
        return Ok(());
    }
    let unwrapped = stage.with_file_name("layout-source");
    fs::rename(only.path(), &unwrapped)?;
    fs::remove_dir(stage)?;
    fs::rename(unwrapped, stage)?;
    Ok(())
}

fn flatten(
    folder: &Path,
    stage: &Path,
    names: &mut PathTree,
    cancellation: &Cancellation,
) -> Result<()> {
    for item in fs::read_dir(folder)? {
        if cancellation.is_cancelled() {
            return Err(cancelled());
        }
        let item = item?;
        if item.file_type()?.is_dir() {
            flatten(&item.path(), stage, names, cancellation)?;
        } else {
            let name = item.file_name();
            let basename = name
                .to_str()
                .ok_or_else(|| Problem::new("unsafe_path", "无法读取暂存文件名。"))?;
            let conflict = || {
                Problem::new(
                    "collision",
                    format!("平铺后有多个文件使用相同名称：{basename}"),
                )
            };
            names.insert(basename, false).map_err(|error| {
                if error.code == "collision" {
                    conflict()
                } else {
                    error
                }
            })?;
            match paths::publish(&item.path(), &stage.join(basename)) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    return Err(conflict());
                }
                result => result?,
            }
        }
    }
    Ok(())
}
