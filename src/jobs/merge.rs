mod directory;

use super::{Cancellation, cancelled, extract_layout::file_suffix};
use crate::{
    model::{MergeConflict, MergeResult, Problem, Result},
    paths, seven, zip_scan,
};
use directory::{Directory, Entry};
use std::{
    collections::HashSet,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

pub(super) struct Destination {
    directory: Directory,
    _ancestors: Vec<Directory>,
    path: PathBuf,
    inputs: HashSet<String>,
    policy: MergeConflict,
}

impl Destination {
    pub(super) fn open(
        path: &Path,
        source: &Path,
        policy: MergeConflict,
        queued_inputs: &HashSet<String>,
    ) -> Result<Self> {
        let (directory, ancestors) = Directory::root(path)?;
        let mut inputs = HashSet::new();
        if policy == MergeConflict::Overwrite {
            inputs.extend(queued_inputs.iter().cloned());
            for input in seven::input_paths(source)? {
                inputs.insert(identity(&input)?);
            }
        }
        Ok(Self {
            directory,
            _ancestors: ancestors,
            path: path.to_owned(),
            inputs,
            policy,
        })
    }

    pub(super) fn merge(
        self,
        stage: &Path,
        blocked: usize,
        cancellation: &Cancellation,
    ) -> Result<MergeResult> {
        let nodes = scan(stage, cancellation)?;
        let scratch = stage.parent().and_then(Path::file_name);
        if nodes
            .iter()
            .any(|node| Some(node.name.as_os_str()) == scratch)
        {
            return Err(Problem::new("collision", "归档条目与暂存目录同名。"));
        }
        let mut counts = Counts::default();
        // Static conflicts are found before any writes. Commit still checks
        // each destination and uses exclusive creation for new entries.
        self.walk(&self.directory, &nodes, &mut counts, cancellation, false)?;
        let mut counts = Counts::default();
        let error = match self.walk(&self.directory, &nodes, &mut counts, cancellation, true) {
            Ok(()) => None,
            Err(problem) if counts.entries != 0 => Some(problem.into()),
            Err(problem) => return Err(problem),
        };
        Ok(MergeResult {
            path: self.path,
            files: counts.files,
            bytes: counts.bytes,
            skipped: counts.skipped + blocked,
            overwritten: counts.overwritten,
            renamed: counts.renamed,
            source_mark_unavailable: false,
            error,
        })
    }

    fn walk(
        &self,
        dest: &Directory,
        nodes: &[Node],
        counts: &mut Counts,
        cancellation: &Cancellation,
        publish: bool,
    ) -> Result<()> {
        let reserved = std::cell::OnceCell::new();
        for node in nodes {
            if cancellation.is_cancelled() {
                return Err(cancelled());
            }
            let existing = dest.entry(&node.name, self.policy == MergeConflict::Skip)?;
            if let Some(Entry::Directory) = existing
                && node.directory
            {
                let child = dest.child(&node.name)?;
                self.walk(&child, &node.children, counts, cancellation, publish)?;
                continue;
            }
            let overwrite = match &existing {
                None => false,
                Some(_) if self.policy == MergeConflict::Skip => {
                    counts.skipped += node.entries;
                    continue;
                }
                Some(Entry::File(identity))
                    if !node.directory && self.policy == MergeConflict::Overwrite =>
                {
                    if self.inputs.contains(identity) {
                        return Err(Problem::new(
                            "collision",
                            "目标是源归档或其分卷，无法覆盖。",
                        ));
                    }
                    true
                }
                Some(Entry::File(_))
                    if !node.directory && self.policy == MergeConflict::KeepBoth =>
                {
                    false
                }
                Some(Entry::File(_)) if !node.directory => {
                    return Err(Problem::new(
                        "exists",
                        format!("同名文件已存在：{}", node.name.to_string_lossy()),
                    ));
                }
                _ => {
                    return Err(Problem::new(
                        "collision",
                        format!(
                            "目标存在链接、硬链接、特殊文件或类型冲突：{}",
                            node.name.to_string_lossy()
                        ),
                    ));
                }
            };
            if self.policy == MergeConflict::KeepBoth && !node.directory {
                let needs_copy = if existing.is_some() {
                    true
                } else if publish {
                    match dest.publish(&node.source, &node.name, false) {
                        Ok(()) => false,
                        Err(_)
                            if matches!(dest.entry(&node.name, false)?, Some(Entry::File(_))) =>
                        {
                            true
                        }
                        Err(err) => return Err(err.into()),
                    }
                } else {
                    false
                };
                if needs_copy {
                    // A numbered copy must not take a name already assigned to another entry in the archive.
                    let names = reserved.get_or_init(|| {
                        nodes
                            .iter()
                            .map(|item| paths::portable_key(&item.name.to_string_lossy()))
                            .collect()
                    });
                    publish_numbered(dest, node, names, cancellation, publish)?;
                    counts.renamed += 1;
                }
            } else if publish {
                dest.publish(&node.source, &node.name, overwrite)?;
            }
            if publish {
                counts.entries += node.entries;
                counts.files += node.files;
                counts.bytes += node.bytes;
                counts.overwritten += usize::from(overwrite);
            }
        }
        Ok(())
    }
}

fn publish_numbered(
    dest: &Directory,
    node: &Node,
    reserved: &HashSet<String>,
    cancellation: &Cancellation,
    publish: bool,
) -> Result<()> {
    let name = node
        .name
        .to_str()
        .ok_or_else(|| Problem::new("encoding", "无法读取暂存文件名。"))?;
    let extension = file_suffix(&node.source, true);
    for number in 2..=1000 {
        if cancellation.is_cancelled() {
            return Err(cancelled());
        }
        let candidate = paths::numbered_name(name, extension, number);
        if reserved.contains(&paths::portable_key(&candidate))
            || dest.entry(candidate.as_ref(), true)?.is_some()
        {
            continue;
        }
        if !publish {
            return Ok(());
        }
        match dest.publish(&node.source, candidate.as_ref(), false) {
            Ok(()) => return Ok(()),
            Err(_) if dest.entry(candidate.as_ref(), true)?.is_some() => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(Problem::new(
        "exists",
        format!("无法为“{name}”找到可用的编号。"),
    ))
}

// Missing or invalid queue items get their own batch result. Protect any
// accessible input, even if the archive engine cannot recognize its format.
pub(super) fn queued_inputs(sources: &[PathBuf]) -> HashSet<String> {
    let mut resolver = crate::volumes::Resolver::default();
    let mut protected = HashSet::new();
    for source in sources {
        let first = resolver.first(source);
        let source = first.as_ref().unwrap_or(source);
        let paths = seven::input_paths(source).unwrap_or_else(|_| vec![source.clone()]);
        protected.extend(paths.iter().filter_map(|path| identity(path).ok()));
    }
    protected
}

fn identity(path: &Path) -> Result<String> {
    let file = paths::open_regular(path)?;
    zip_scan::file_identity(&file, &file.metadata()?)
}

#[derive(Default)]
struct Counts {
    entries: usize,
    files: usize,
    bytes: u64,
    skipped: usize,
    overwritten: usize,
    renamed: usize,
}

struct Node {
    name: OsString,
    source: PathBuf,
    directory: bool,
    children: Vec<Node>,
    entries: usize,
    files: usize,
    bytes: u64,
}

fn scan(folder: &Path, cancellation: &Cancellation) -> Result<Vec<Node>> {
    let mut nodes = Vec::new();
    for item in fs::read_dir(folder)? {
        if cancellation.is_cancelled() {
            return Err(cancelled());
        }
        let item = item?;
        let source = item.path();
        let name = item.file_name();
        let meta = item.metadata()?;
        if paths::is_redirected(&meta) || (!meta.is_file() && !meta.is_dir()) {
            return Err(Problem::new("sandbox", "暂存目录中发现非预期文件。"));
        }
        let directory = meta.is_dir();
        let children = if directory {
            scan(&source, cancellation)?
        } else {
            Vec::new()
        };
        let entries = 1 + children.iter().map(|child| child.entries).sum::<usize>();
        let files =
            usize::from(!directory) + children.iter().map(|child| child.files).sum::<usize>();
        let bytes = if directory {
            children.iter().map(|child| child.bytes).sum()
        } else {
            meta.len()
        };
        nodes.push(Node {
            name,
            source,
            directory,
            children,
            entries,
            files,
            bytes,
        });
    }
    nodes.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    Ok(nodes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_commit_keeps_the_completed_writes() {
        let fixture = tempfile::tempdir().unwrap();
        let stage = fixture.path().join("stage");
        let output = fixture.path().join("output");
        fs::create_dir(&stage).unwrap();
        fs::create_dir(&output).unwrap();
        fs::write(stage.join("a.txt"), b"saved").unwrap();
        fs::write(stage.join("z.txt"), b"later").unwrap();

        let destination = Destination::open(
            &output,
            Path::new("unused"),
            MergeConflict::Stop,
            &HashSet::new(),
        )
        .unwrap();
        let cancellation = Cancellation::default();
        let nodes = scan(&stage, &cancellation).unwrap();
        let mut counts = Counts::default();
        destination
            .walk(
                &destination.directory,
                &nodes,
                &mut counts,
                &cancellation,
                false,
            )
            .unwrap();
        fs::remove_file(stage.join("z.txt")).unwrap();

        assert!(
            destination
                .walk(
                    &destination.directory,
                    &nodes,
                    &mut counts,
                    &cancellation,
                    true
                )
                .is_err()
        );
        assert_eq!((counts.entries, counts.files, counts.bytes), (1, 1, 5));
        assert_eq!(fs::read(output.join("a.txt")).unwrap(), b"saved");
        assert!(!output.join("z.txt").exists());
    }
}
