use super::{Response, issue};
use crate::{
    jobs::{Request, sources::ArchiveIdentity},
    model::{EmbeddedTarget, Encoding, Entry, Kind, Outcome},
    paths,
};
use serde::Deserialize;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};
use tauri::{Manager, WebviewWindow};

#[derive(Deserialize)]
pub(super) struct DragSelection {
    source: PathBuf,
    encoding: Encoding,
    embedded: Option<EmbeddedTarget>,
    selection: Vec<Entry>,
    pub(super) roots: Vec<String>,
    identity: ArchiveIdentity,
}

impl DragSelection {
    #[cfg(windows)]
    pub(super) fn known_file_bytes(&self) -> u64 {
        self.selection
            .iter()
            .filter(|entry| entry.kind == Kind::File)
            .filter_map(|entry| entry.size)
            .fold(0, u64::saturating_add)
    }

    pub(super) fn root_kinds(&self, window: &WebviewWindow) -> Response<Vec<bool>> {
        if window.label() != "main"
            || self.selection.is_empty()
            || self.roots.is_empty()
            || self.selection.len() > crate::model::MAX_ENTRIES
            || self.roots.len() > crate::model::MAX_ENTRIES
        {
            return Err(issue("options", "请选择要拖出的文件。"));
        }
        let mut files = HashSet::new();
        let mut folders = HashSet::new();
        for entry in &self.selection {
            let path = Path::new(&entry.path);
            if entry.kind == Kind::Blocked || paths::archive_path(&entry.path)? != entry.path {
                return Err(issue("unsafe_path", "无法拖出不安全的条目。"));
            }
            if entry.kind == Kind::Directory {
                folders.insert(path);
            } else {
                files.insert(path);
            }
            folders.extend(path.ancestors().skip(1));
        }

        let mut kinds = Vec::with_capacity(self.roots.len());
        for root in &self.roots {
            let path = Path::new(root);
            let directory = folders.contains(path);
            if paths::archive_path(root)? != *root || !(directory || files.contains(path)) {
                return Err(issue("options", "所选条目已变化。"));
            }
            kinds.push(directory);
        }
        Ok(kinds)
    }

    pub(super) fn extract(&self, window: &WebviewWindow, stage: &Path) -> Response<()> {
        let request = Request::Extract {
            source: self.source.clone(),
            encoding: self.encoding,
            embedded: self.embedded.clone(),
            selection: Some(self.selection.clone()),
            parent: stage.to_owned(),
            name: "items".into(),
            layout: Default::default(),
            placement: Default::default(),
            merge_conflict: Default::default(),
            keep_both: false,
        };
        let result = tauri::async_runtime::block_on(super::perform_job(
            window.app_handle().clone(),
            window.clone(),
            request,
            None,
            Vec::new(),
            Some(self.identity.clone()),
            false,
        ))?;
        if !matches!(result, Outcome::Processed { .. }) {
            return Err(issue("worker", "拖出文件解压失败。"));
        }
        Ok(())
    }
}
