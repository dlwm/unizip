use super::{Report, WriteEntries, check_entry_count, process, timestamp};
use crate::{
    codec::{Api, Reader, Writer},
    model::{
        ArchiveStamp, Edit, EditTarget, Encoding, Entry, Format, Kind, MAX_ENTRIES, Outcome,
        Problem, Result,
    },
    paths, zip_scan,
};
use std::{collections::HashMap, io::Write, path::Path};

fn changed() -> Problem {
    Problem::new("changed", "ZIP 已变化，请重新打开后再编辑。")
}

fn within(path: &str, directory: &str) -> bool {
    path == directory
        || path
            .strip_prefix(directory)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn in_directory(directory: &str, name: &str) -> String {
    if directory.is_empty() {
        name.to_owned()
    } else {
        format!("{directory}/{name}")
    }
}

fn already_in_archive(path: &str) -> Problem {
    Problem::new("collision", format!("归档中已有同名文件或目录：{path}"))
}

struct Destination {
    path: String,
    found: bool,
}

impl Destination {
    fn new(path: String) -> Result<Self> {
        if path.is_empty() {
            return Ok(Self { path, found: true });
        }
        Ok(Self {
            path: paths::archive_path(&path)?,
            found: false,
        })
    }

    fn observe(&mut self, entry: &Entry) {
        self.found |= within(&entry.path, &self.path)
            && (entry.path != self.path || entry.kind == Kind::Directory);
    }
}

struct Relocation {
    entry: Option<Entry>,
    from: String,
    to: String,
    found: bool,
}

impl Relocation {
    fn target(target: EditTarget) -> Result<(String, Option<Entry>)> {
        match target {
            EditTarget::File { entry } if entry.kind == Kind::File => {
                Ok((paths::archive_path(&entry.path)?, Some(entry)))
            }
            EditTarget::Directory { path } => Ok((paths::archive_path(&path)?, None)),
            _ => Err(Problem::new("options", "请选择要修改的文件或目录。")),
        }
    }

    fn rename(target: EditTarget, name: &str) -> Result<Self> {
        let (from, entry) = Self::target(target)?;
        let parent = from.rsplit_once('/').map_or("", |(parent, _)| parent);
        let to = in_directory(parent, &super::archive_component(name)?);
        Self::new(entry, from, to)
    }

    fn move_to(target: EditTarget, directory: &str) -> Result<Self> {
        let (from, entry) = Self::target(target)?;
        if entry.is_none() && within(directory, &from) {
            return Err(Problem::new("options", "不能将目录移动到自身或其子目录。"));
        }
        let name = from.rsplit('/').next().unwrap_or(&from);
        let to = in_directory(directory, name);
        Self::new(entry, from, to)
    }

    fn new(entry: Option<Entry>, from: String, to: String) -> Result<Self> {
        if from == to {
            return Err(Problem::new("options", "请选择不同的名称或目标目录。"));
        }
        if entry.is_none() && within(&from, &to) {
            return Err(already_in_archive(&to));
        }
        Ok(Self {
            entry,
            from,
            to,
            found: false,
        })
    }

    fn map_entry(&mut self, entry: &Entry) -> Result<Option<String>> {
        if let Some(expected) = &self.entry {
            if expected.id != entry.id {
                return Ok(None);
            }
            if expected != entry {
                return Err(changed());
            }
            self.found = true;
            return Ok(Some(self.to.clone()));
        }

        if within(&entry.path, &self.from)
            && (entry.path != self.from || entry.kind == Kind::Directory)
        {
            self.found = true;
            return Ok(Some(format!(
                "{}{}",
                self.to,
                &entry.path[self.from.len()..]
            )));
        }
        if within(&entry.path, &self.to) {
            return Err(already_in_archive(&self.to));
        }
        Ok(None)
    }
}

pub(super) fn run(
    api: &Api,
    source: &Path,
    encoding: Encoding,
    stamp: &ArchiveStamp,
    edit: Edit,
    stage: &Path,
    report: &mut Report<'_, impl Write>,
) -> Result<Outcome> {
    let mut input = paths::open_regular(source)?;
    let metadata = input.metadata()?;
    let identity = zip_scan::source(&input, &metadata)?;
    if &identity.stamp != stamp {
        return Err(changed());
    }
    let comment = zip_scan::standalone(&mut input, metadata.len())?
        .map(|zip| zip_scan::comment_bytes(&mut input, &zip))
        .transpose()?;
    let mut reader = Reader::open_file(api, source, input.try_clone()?, encoding, &[], true, None)?;
    let mut current = reader.next(0)?;
    if reader.zip_stamp().as_ref() != Some(stamp) {
        return Err(changed());
    }

    let mut pending = HashMap::new();
    let mut relocation = None;
    let mut destination = None;
    let mut add = None;
    let mut create_folder = None;
    let mut replace = None;
    match edit {
        Edit::Remove { entries } => {
            if entries.is_empty() || entries.len() > MAX_ENTRIES {
                return Err(Problem::new("options", "请选择要从副本移除的条目。"));
            }
            for entry in entries {
                if pending.insert(entry.id, entry).is_some() {
                    return Err(Problem::new("options", "移除列表包含重复条目。"));
                }
            }
        }
        Edit::Rename { entry, name } => {
            relocation = Some(Relocation::rename(EditTarget::File { entry }, &name)?);
        }
        Edit::RenameFolder { directory, name } => {
            relocation = Some(Relocation::rename(
                EditTarget::Directory { path: directory },
                &name,
            )?);
        }
        Edit::Move { target, directory } => {
            let directory = Destination::new(directory)?;
            relocation = Some(Relocation::move_to(target, &directory.path)?);
            destination = Some(directory);
        }
        Edit::CreateFolder { directory, name } => {
            let directory = Destination::new(directory)?;
            create_folder = Some(in_directory(
                &directory.path,
                &super::archive_component(&name)?,
            ));
            destination = Some(directory);
        }
        Edit::Replace { entry, source } => {
            if entry.kind != Kind::File {
                return Err(Problem::new("options", "请选择要替换的普通文件。"));
            }
            replace = Some((entry, source));
        }
        Edit::Add { sources, directory } => {
            if sources.is_empty() || sources.len() > MAX_ENTRIES {
                return Err(Problem::new("options", "请选择要添加的文件或文件夹。"));
            }
            destination = Some(Destination::new(directory)?);
            add = Some(sources);
        }
    }

    let mut output = WriteEntries::new(Writer::open(api, stage, Format::Zip, 5, &[])?, report);
    let mut id = 0;
    while let Some(entry) = current {
        check_entry_count(id)?;
        if entry.kind == Kind::Blocked || entry.encrypted {
            return Err(Problem::new(
                "edit_zip",
                "ZIP 包含加密或不可重建的条目。请先检查原包。",
            ));
        }
        if let Some(destination) = &mut destination {
            destination.observe(&entry);
        }
        if let Some(path) = &create_folder
            && within(&entry.path, path)
        {
            return Err(already_in_archive(path));
        }
        let remove = pending.remove(&entry.id);
        if remove.as_ref().is_some_and(|expected| expected != &entry) {
            return Err(changed());
        }
        if remove.is_some() || super::root_entry(&entry) {
            reader.skip()?;
        } else if let Some((expected, source)) = &replace
            && expected.id == entry.id
        {
            if expected != &entry {
                return Err(changed());
            }
            reader.skip()?;
            output.write_local_file(source, &entry.path, None)?;
            replace = None;
        } else {
            let relocated = relocation
                .as_mut()
                .map(|operation| operation.map_entry(&entry))
                .transpose()?
                .flatten();
            let path = relocated.as_deref().unwrap_or(&entry.path);
            let size = if entry.kind == Kind::File {
                Some(
                    entry
                        .size
                        .ok_or_else(|| Problem::new("edit_zip", "ZIP 文件条目缺少大小记录。"))?,
                )
            } else {
                None
            };
            output.write(path, size, entry.modified.and_then(timestamp), |out| {
                reader.read(out)
            })?;
            if size.is_none() {
                reader.skip()?;
            }
        }
        id += 1;
        current = reader.next(id)?;
    }
    if !pending.is_empty()
        || replace.is_some()
        || relocation.is_some_and(|operation| !operation.found)
        || reader.zip_stamp().as_ref() != Some(stamp)
    {
        return Err(changed());
    }
    if let Some(destination) = destination {
        if !destination.found {
            return Err(if add.is_some() {
                changed()
            } else {
                Problem::new("options", "目标目录不存在。请选择归档内的现有目录。")
            });
        }
        if let Some(sources) = add {
            output.add_local(sources, &destination.path)?;
        }
        if let Some(path) = create_folder {
            output.write(&path, None, None, |_| Ok(0))?;
        }
    }
    let outcome = output.finish()?;

    // Read the new archive completely before the parent publishes it.
    let mut check = Reader::open(api, stage, Encoding::Auto, &[])?;
    let verified = process(&mut check, None, None, None, report)?;
    drop(check);
    if let (
        Outcome::Processed { files, bytes, .. },
        Outcome::Processed {
            files: read_files,
            bytes: read_bytes,
            skipped: 0,
            ..
        },
    ) = (&outcome, verified)
        && *files == read_files
        && *bytes == read_bytes
    {
        let reopened = paths::open_regular(source).map_err(|_| changed())?;
        if zip_scan::source(&input, &input.metadata()?)? != identity
            || zip_scan::source(&reopened, &reopened.metadata()?)? != identity
        {
            return Err(changed());
        }
        if let Some(comment) = comment {
            super::zip_comment::apply_to_created(stage, &comment)?;
        }
        return Ok(outcome);
    }
    Err(Problem::new("archive", "ZIP 副本校验未通过。"))
}
