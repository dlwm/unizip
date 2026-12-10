use crate::{
    jobs::{self, BatchUpdate, Cancellation, Request, Update},
    model::{
        self, BatchItem, BatchResult, Encoding, ExtractionLayout, ExtractionPlacement, MAX_BATCH,
        MergeConflict, Outcome, Problem, Progress, WorkerError,
    },
    volumes,
};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

#[cfg(all(feature = "desktop", target_os = "macos"))]
mod panel;
#[cfg(all(feature = "desktop", windows))]
#[path = "finder_extract/windows.rs"]
mod panel;

pub fn run(args: impl Iterator<Item = OsString>) {
    let mut args = args.peekable();
    let show_panel = args.next_if(|arg| arg == "--finder-panel").is_some();
    let result = execute(args.map(PathBuf::from), show_panel);
    if let Err(error) = result {
        eprintln!("{}", error.message);
        std::process::exit(1);
    }
}

type Result<T> = std::result::Result<T, WorkerError>;

fn execute(paths: impl Iterator<Item = PathBuf>, show_panel: bool) -> Result<()> {
    // Resolve split volumes in the background along with the rest of the task.
    let paths: Vec<_> = paths.take(volumes::MAX_INCOMING).collect();
    #[cfg(feature = "desktop")]
    if show_panel || cfg!(windows) {
        return panel::run(paths);
    }
    let _ = show_panel;
    extract(paths, Cancellation::default(), |_| {}, |_, _| None)
}

#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
enum Activity {
    Started {
        #[cfg(windows)]
        source: PathBuf,
        #[cfg(windows)]
        destination: PathBuf,
        title: String,
    },
    Title(String),
    Progress(Progress),
}

fn extract(
    paths: Vec<PathBuf>,
    cancellation: Cancellation,
    activity: impl Fn(Activity) + Send + Sync,
    mut password: impl FnMut(&str, bool) -> Option<Zeroizing<String>>,
) -> Result<()> {
    let sources = volumes::batch_inputs(paths);
    if sources.is_empty() || sources.len() > MAX_BATCH {
        return Err(Problem::new("options", "请选择 1 至 64 个压缩包。").into());
    }
    let total = sources.len();
    let run = |sources: &[PathBuf], passwords, offset| -> Result<Vec<BatchItem>> {
        let request = Request::BatchExtract {
            sources: sources.to_vec(),
            parent: None,
            encoding: Encoding::Auto,
            keep_both: true,
            layout: ExtractionLayout::Preserve,
            placement: ExtractionPlacement::Folder,
            merge_conflict: MergeConflict::Skip,
        };
        match jobs::run(
            request,
            passwords,
            cancellation.clone(),
            None,
            None,
            |update| match update {
                Update::Batch(BatchUpdate::Started { index }) => activity(Activity::Started {
                    #[cfg(windows)]
                    source: sources[index].clone(),
                    #[cfg(windows)]
                    destination: jobs::batch_folder_name(&sources[index])
                        .map(|name| sources[index].with_file_name(name))
                        .unwrap_or_else(|_| {
                            sources[index].parent().unwrap_or(Path::new(".")).to_owned()
                        }),
                    title: extraction_title(&sources[index], offset + index + 1, total, None),
                }),
                Update::Batch(BatchUpdate::Progress { index, progress }) => {
                    if progress.volumes.is_some() {
                        activity(Activity::Title(extraction_title(
                            &sources[index],
                            offset + index + 1,
                            total,
                            progress.volumes,
                        )));
                    }
                    activity(Activity::Progress(progress))
                }
                _ => {}
            },
        )? {
            Outcome::Batch { items } => Ok(items),
            _ => Err(Problem::new("protocol", "解压进程没有返回结果。").into()),
        }
    };
    let mut items = run(&sources, vec![], 0)?;
    for (index, item) in items.iter_mut().enumerate() {
        for retry in 0..3 {
            if cancellation.is_cancelled()
                || !item_error(&item.result).is_some_and(|err| err.code == "password")
            {
                break;
            }
            let Some(secret) = password(&label(&item.source), retry > 0) else {
                break;
            };
            if model::validate_passwords(std::slice::from_ref(&*secret)).is_err() {
                continue;
            }
            // Leave entries completed by other archives alone when a password is needed.
            let mut retried = run(
                std::slice::from_ref(&item.source),
                vec![secret.to_string()],
                index,
            )?;
            *item = retried
                .pop()
                .ok_or_else(|| Problem::new("protocol", "解压进程没有返回结果。"))?;
        }
    }
    if cancellation.is_cancelled() {
        return Ok(());
    }
    let mut issues = items.iter().filter_map(|item| {
        let warning = match &item.result {
            BatchResult::Completed {
                source_mark_unavailable: true,
                ..
            } => Some("目标卷无法保存下载来源标记。"),
            BatchResult::Merged { result } if result.source_mark_unavailable => {
                Some("目标卷无法保存下载来源标记。")
            }
            _ => None,
        };
        let detail = item_error(&item.result)
            .map(|error| error.message.as_str())
            .or(warning)?;
        #[cfg(feature = "desktop")]
        let detail = crate::localization::text(detail);
        Some(format!(
            "{} · {}",
            label(&item.source),
            visible(detail, 240)
        ))
    });
    let mut summary: Vec<_> = issues.by_ref().take(3).collect();
    if summary.is_empty() {
        return Ok(());
    }
    let extra = issues.count();
    if extra > 0 {
        #[cfg(feature = "desktop")]
        summary.push(crate::localization::format(
            "另有 {extra} 个压缩包需要检查。",
            &[("extra", &extra.to_string())],
        ));
        #[cfg(not(feature = "desktop"))]
        summary.push(format!("另有 {extra} 个压缩包需要检查。"));
    }
    Err(Problem::new("extract", summary.join("\n")).into())
}

fn item_error(result: &BatchResult) -> Option<&WorkerError> {
    match result {
        BatchResult::Failed { error } | BatchResult::Skipped { error } => Some(error),
        BatchResult::Merged { result } => result.error.as_ref(),
        _ => None,
    }
}

fn extraction_title(path: &Path, position: usize, total: usize, volumes: Option<usize>) -> String {
    let mut title = if total > 1 {
        format!("第 {position}/{total} 个压缩包 · ")
    } else {
        String::new()
    };
    title.push_str(&label(path));
    if let Some(count) = volumes {
        title.push_str(&format!("（共 {count} 卷）"));
    }
    title
}

fn label(path: &Path) -> String {
    visible(
        &path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy(),
        110,
    )
}

fn visible(text: &str, max: usize) -> String {
    // Render archive-controlled text in native labels and alerts.
    text.chars()
        .take(max)
        .map(|c| if c.is_control() || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}') { '�' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_archives_from_volumes() {
        let set = Path::new("BAW2.part1.rar");
        assert_eq!(extraction_title(set, 1, 1, None), "BAW2.part1.rar");
        assert_eq!(
            extraction_title(set, 1, 1, Some(3)),
            "BAW2.part1.rar（共 3 卷）"
        );
        assert_eq!(
            extraction_title(set, 2, 4, Some(3)),
            "第 2/4 个压缩包 · BAW2.part1.rar（共 3 卷）"
        );
    }
}
