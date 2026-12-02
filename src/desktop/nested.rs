use super::{Response, Unlocked, issue};
use crate::{
    jobs::Request,
    model::{Kind, Outcome},
    paths,
};
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use zeroize::Zeroizing;

const MAX_DEPTH: usize = 4;
const MAX_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Chain(Vec<NestedArchive>);

pub(super) struct NestedArchive {
    path: PathBuf,
    _folder: TempDir,
    parent: Unlocked,
}

impl Chain {
    pub(super) fn prepare(
        &self,
        request: Request,
        passwords: &[String],
    ) -> Response<(Request, Option<NestedArchive>)> {
        let Request::OpenNested {
            source,
            encoding,
            entry,
            embedded,
        } = request
        else {
            return Ok((request, None));
        };
        if self.0.len() >= MAX_DEPTH {
            return Err(issue("limit", "最多打开四层内层归档。"));
        }
        if self.0.last().is_some_and(|archive| archive.path != source) {
            return Err(issue("changed", "请从当前归档打开内层文件。"));
        }
        if entry.kind != Kind::File {
            return Err(issue("options", "请选择一个普通文件。"));
        }
        if entry.size.is_some_and(|size| size > MAX_BYTES) {
            return Err(issue("limit", "内层归档最多为 256 MiB。"));
        }

        let member = paths::archive_path(&entry.path)?;
        let name = member.rsplit('/').next().unwrap_or(&member).to_owned();
        let folder = tempfile::Builder::new()
            .prefix("unizip-nested-")
            .tempdir()
            .map_err(crate::model::Problem::from)?;
        let parent = folder.path().to_owned();
        let slot = NestedArchive {
            path: parent.join(&name),
            _folder: folder,
            parent: Unlocked {
                path: source.clone(),
                embedded: embedded.clone(),
                passwords: Zeroizing::new(passwords.to_vec()),
            },
        };
        Ok((
            Request::SaveEntry {
                source,
                encoding,
                entry,
                parent,
                name,
                embedded,
                max_bytes: Some(MAX_BYTES),
            },
            Some(slot),
        ))
    }

    pub(super) fn finish(&mut self, slot: NestedArchive, result: Outcome) -> Response<Outcome> {
        let Outcome::Processed {
            path: Some(path), ..
        } = result
        else {
            return Err(issue("protocol", "内层文件未写入暂存区。"));
        };
        // Output publication canonicalizes the temporary directory.
        let expected = slot
            .path
            .parent()
            .and_then(|parent| parent.canonicalize().ok())
            .map(|parent| parent.join(slot.path.file_name().unwrap()));
        if expected.as_ref() != Some(&path) {
            return Err(issue("protocol", "内层文件的暂存位置无效。"));
        }
        self.0.push(NestedArchive {
            path: path.clone(),
            ..slot
        });
        Ok(Outcome::NestedArchive { path })
    }

    pub(super) fn close(&mut self, path: &Path) -> Response<Unlocked> {
        let index = self
            .0
            .iter()
            .position(|archive| archive.path == path)
            .ok_or_else(|| issue("changed", "该内层归档已经关闭。"))?;
        let mut removed = self.0.drain(index..);
        // The first removed item belongs to the parent we return to.
        let NestedArchive { parent, .. } = removed.next().unwrap();
        Ok(parent)
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Encoding, Entry};
    use std::fs;

    fn request(source: &Path, size: u64) -> Request {
        Request::OpenNested {
            source: source.to_owned(),
            encoding: Encoding::Auto,
            entry: Entry {
                id: 0,
                path: "folder/child.zip".into(),
                kind: Kind::File,
                size: Some(size),
                modified: None,
                encrypted: false,
                blocked: None,
            },
            embedded: None,
        }
    }

    #[test]
    fn closes_descendants_and_restores_parent_access() {
        let mut chain = Chain::default();
        let root = PathBuf::from("outside.zip");
        let mut paths = vec![root.clone()];
        for depth in 0..MAX_DEPTH {
            let password = format!("level-{depth}");
            let (_, slot) = chain
                .prepare(request(paths.last().unwrap(), 3), &[password])
                .unwrap();
            let slot = slot.unwrap();
            let path = slot
                .path
                .parent()
                .unwrap()
                .canonicalize()
                .unwrap()
                .join("child.zip");
            fs::write(&path, b"abc").unwrap();
            chain
                .finish(
                    slot,
                    Outcome::Processed {
                        files: 1,
                        bytes: 3,
                        skipped: 0,
                        path: Some(path.clone()),
                        archive_bytes: None,
                        source_mark_unavailable: false,
                    },
                )
                .unwrap();
            paths.push(path);
        }

        assert!(
            matches!(chain.prepare(request(paths.last().unwrap(), 3), &[]),
            Err(error) if error.code == "limit")
        );
        let parent = chain.close(&paths[2]).unwrap();
        assert_eq!(parent.path, paths[1]);
        assert_eq!(parent.passwords.as_slice(), ["level-1"]);
        assert!(paths[1].exists());
        assert!(paths[2..].iter().all(|path| !path.exists()));
        assert!(
            matches!(chain.prepare(request(&paths[1], MAX_BYTES + 1), &[]),
            Err(error) if error.code == "limit")
        );
        chain.clear();
        assert!(!paths[1].exists());
    }
}
