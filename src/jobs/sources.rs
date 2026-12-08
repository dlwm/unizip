use crate::{
    model::{EmbeddedSource, Problem, Result},
    paths, seven, zip_scan,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::OnceLock,
};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct ArchiveIdentity {
    pub(crate) source: PathBuf,
    files: Vec<(PathBuf, EmbeddedSource)>,
}

static INPUTS: OnceLock<ArchiveIdentity> = OnceLock::new();

impl ArchiveIdentity {
    pub(super) fn capture(source: &Path) -> Result<Self> {
        let mut paths = seven::input_paths(source)?;
        let source = paths.first().expect("archive source").clone();
        paths.sort_unstable();
        paths.dedup();
        let mut files = Vec::with_capacity(paths.len());
        for path in paths {
            let file = paths::open_regular(&path)?;
            files.push((path, zip_scan::source(&file, &file.metadata()?)?));
        }
        Ok(Self { source, files })
    }

    pub(super) fn missing_numbered_member(&self) -> Option<String> {
        crate::volumes::missing_numbered_member(
            &self.source,
            self.files.iter().map(|(path, _)| path.as_path()),
        )
    }

    pub(super) fn verify(&self) -> Result<()> {
        for (path, expected) in &self.files {
            let actual = paths::open_regular(path)
                .and_then(|file| zip_scan::source(&file, &file.metadata()?))
                .map_err(|_| changed())?;
            if expected != &actual {
                return Err(changed());
            }
        }
        Ok(())
    }
}

pub(super) fn begin(inputs: Option<ArchiveIdentity>) {
    if let Some(inputs) = inputs {
        let _ = INPUTS.set(inputs);
    }
}

#[cfg(unix)]
pub(crate) fn worker_paths(source: &Path) -> Option<impl Iterator<Item = &Path>> {
    let inputs = INPUTS.get().filter(|inputs| inputs.source == source)?;
    Some(inputs.files.iter().map(|(path, _)| path.as_path()))
}

pub(crate) fn volume_path(source: &Path, volume: PathBuf) -> Option<PathBuf> {
    let Some(inputs) = INPUTS.get().filter(|inputs| inputs.source == source) else {
        return Some(volume);
    };
    if inputs
        .files
        .binary_search_by(|(path, _)| path.cmp(&volume))
        .is_ok()
    {
        return Some(volume);
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        // Honor case aliases on case-insensitive volumes, while rejecting an
        // ambiguous alias if the volume can contain both names.
        let name = volume.file_name()?.to_str()?.to_lowercase();
        let mut matches = inputs.files.iter().filter(|(path, _)| {
            path.file_name()
                .and_then(|leaf| leaf.to_str())
                .is_some_and(|leaf| leaf.to_lowercase() == name)
        });
        let (path, _) = matches.next()?;
        return matches.next().is_none().then(|| path.clone());
    }
    #[cfg(target_os = "linux")]
    None
}

pub(crate) fn verify_open(path: &Path, file: &File) -> Result<()> {
    let Some(inputs) = INPUTS.get() else {
        return Ok(());
    };
    if let Ok(index) = inputs
        .files
        .binary_search_by(|(key, _)| key.as_path().cmp(path))
        && zip_scan::source(file, &file.metadata()?)? != inputs.files[index].1
    {
        return Err(changed());
    }
    Ok(())
}

pub(super) fn changed() -> Problem {
    Problem::new("changed", "归档或分卷已变化，请重新打开后再试。")
}
