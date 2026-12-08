use crate::{
    model::{
        BatchItem, BatchOperation, BatchResult, Entry, Kind, MAX_BATCH, MAX_ENTRIES, Problem,
        Result,
    },
    paths,
};
use std::{
    fmt::Write as _,
    io::{self, Write as _},
    path::{Path, PathBuf},
};

fn text(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for c in value.chars() {
        if c.is_control()
            || matches!(c, '\u{00a0}' | '\u{00ad}' | '\u{034f}' | '\u{061c}'
                | '\u{1680}' | '\u{180e}' | '\u{2000}'..='\u{200f}' | '\u{2028}'..='\u{202f}'
                | '\u{205f}'..='\u{206f}' | '\u{3000}' | '\u{feff}')
        {
            let _ = write!(escaped, "\\u{:04x}", u32::from(c));
        } else {
            escaped.push(c);
        }
    }
    escaped
}

pub fn format_batch(operation: BatchOperation, items: &[BatchItem]) -> Result<String> {
    if items.is_empty() || items.len() > MAX_BATCH {
        return Err(Problem::new("limit", "请选择 1 至 64 个归档的批量结果。"));
    }
    let mut report = format!(
        "UniZip 批量{}报告\n归档数量：{}\n",
        operation.label(),
        items.len()
    );
    for (index, item) in items.iter().enumerate() {
        let _ = writeln!(
            report,
            "\n{}. {}",
            index + 1,
            text(&item.source.to_string_lossy())
        );
        match &item.result {
            BatchResult::Completed {
                path,
                files,
                bytes,
                skipped,
                source_mark_unavailable,
            } => {
                let _ = writeln!(
                    report,
                    "   已{} {files} 个文件（{bytes} 字节），跳过 {skipped} 项",
                    operation.label()
                );
                let _ = writeln!(report, "   输出：{}", text(&path.to_string_lossy()));
                if *source_mark_unavailable {
                    let _ = writeln!(report, "   目标卷无法保存下载来源标记");
                }
            }
            BatchResult::Merged { result } => {
                let _ = writeln!(
                    report,
                    "   已合并 {} 个文件（{} 字节），覆盖 {} 个，自动改名 {} 个，跳过 {} 项",
                    result.files, result.bytes, result.overwritten, result.renamed, result.skipped
                );
                let _ = writeln!(report, "   输出：{}", text(&result.path.to_string_lossy()));
                if result.source_mark_unavailable {
                    let _ = writeln!(report, "   目标卷无法保存下载来源标记");
                }
                if let Some(error) = &result.error {
                    let _ = writeln!(
                        report,
                        "   合并中断 [{}] {}",
                        text(&error.code),
                        text(&error.message)
                    );
                }
            }
            BatchResult::Verified {
                files,
                bytes,
                skipped,
            } => {
                let label = if *skipped == 0 {
                    "校验通过"
                } else {
                    "部分校验"
                };
                let _ = writeln!(
                    report,
                    "   {label}，已读取 {files} 个文件（{bytes} 字节），跳过 {skipped} 项"
                );
            }
            BatchResult::Skipped { error } | BatchResult::Failed { error } => {
                let label = if matches!(&item.result, BatchResult::Skipped { .. }) {
                    "已跳过"
                } else {
                    "失败"
                };
                let _ = writeln!(
                    report,
                    "   {label} [{}] {}",
                    text(&error.code),
                    text(&error.message)
                );
            }
            BatchResult::Cancelled => report.push_str("   已取消\n"),
        }
    }
    Ok(report)
}

pub fn format_inventory(archive: &str, format: &str, entries: &[Entry]) -> Result<String> {
    if archive.len() > 8192 || format.len() > 1024 || entries.len() > MAX_ENTRIES {
        return Err(Problem::new("limit", "目录报告超出大小限制。"));
    }
    let mut report = format!(
        "UniZip 归档目录\n归档：{}\n格式：{}\n条目数：{}\n\n",
        text(archive),
        text(format),
        entries.len()
    );
    let mut payload_bytes = 0usize;
    for entry in entries {
        payload_bytes = payload_bytes
            .saturating_add(entry.path.len())
            .saturating_add(entry.blocked.as_deref().map_or(0, str::len));
        if payload_bytes > 32 * 1024 * 1024 {
            return Err(Problem::new("limit", "目录报告超出大小限制。"));
        }
        let kind = match entry.kind {
            Kind::Directory => "目录",
            Kind::Blocked => "拦截",
            Kind::File if entry.encrypted => "加密文件",
            Kind::File => "文件",
        };
        let _ = write!(report, "[{kind}] {}", text(&entry.path));
        if let Some(size) = entry.size.filter(|_| entry.kind == Kind::File) {
            let _ = write!(report, "  ({size} 字节)");
        }
        if let Some(note) = &entry.blocked {
            let _ = write!(report, "  {}", text(note));
        }
        report.push('\n');
    }
    Ok(report)
}

pub fn save(path: &Path, report: &str) -> Result<PathBuf> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| Problem::new("unsafe_path", "请输入有效的报告文件名。"))?;
    let name = match path.extension().and_then(|ext| ext.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("txt") => name.to_owned(),
        None => format!("{name}.txt"),
        Some(_) => return Err(Problem::new("options", "请选择以 .txt 结尾的报告文件名。")),
    };
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| Problem::new("io", "请选择报告的保存位置。"))?;
    let target = paths::destination(parent, &name)?;
    let mut file = tempfile::NamedTempFile::new_in(target.parent().unwrap())?;
    file.write_all(report.as_bytes())?;
    file.flush()?;
    file.persist_noclobber(&target).map_err(|error| {
        if error.error.kind() == io::ErrorKind::AlreadyExists {
            Problem::new("exists", "报告已存在，请换一个名称。")
        } else {
            error.error.into()
        }
    })?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_report_names_the_operation_and_reports_the_output() {
        let items = [BatchItem {
            source: "源.zip".into(),
            result: BatchResult::Completed {
                path: "源-转换.tar.gz".into(),
                files: 1,
                bytes: 42,
                skipped: 0,
                source_mark_unavailable: false,
            },
        }];
        let report = format_batch(BatchOperation::Convert, &items).unwrap();
        assert!(report.contains("UniZip 批量转换报告"));
        assert!(report.contains("已转换 1 个文件（42 字节）"));
        assert!(report.contains("输出：源-转换.tar.gz"));
    }

    #[test]
    fn inventory_lists_files_and_boundaries_in_plain_text() {
        let entry = Entry {
            id: 7,
            path: "项目/加密.txt".into(),
            kind: Kind::File,
            size: Some(42),
            modified: None,
            encrypted: true,
            blocked: None,
        };
        let blocked = Entry {
            id: 8,
            path: "控制\n字符".into(),
            kind: Kind::Blocked,
            size: None,
            encrypted: false,
            blocked: Some("不可写入".into()),
            ..entry.clone()
        };
        let report = format_inventory("测试.zip", "ZIP", &[entry, blocked]).unwrap();
        assert!(report.contains("条目数：2"));
        assert!(report.contains("[加密文件] 项目/加密.txt  (42 字节)"));
        assert!(report.contains("[拦截] 控制\\u000a字符  不可写入"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("归档目录.txt");
        assert_eq!(save(&path, &report).unwrap().file_name(), path.file_name());
        assert_eq!(std::fs::read(&path).unwrap(), report.as_bytes());
        assert_eq!(save(&path, "replacement").unwrap_err().code, "exists");
        assert!(
            format_inventory("空.zip", "ZIP", &[])
                .unwrap()
                .contains("条目数：0")
        );
    }

    #[test]
    fn report_preserves_results_and_does_not_replace_an_existing_file() {
        let items = [BatchItem {
            source: "归档\n.zip".into(),
            result: BatchResult::Verified {
                files: 1,
                bytes: 42,
                skipped: 2,
            },
        }];
        let report = format_batch(BatchOperation::Test, &items).unwrap();
        assert!(report.contains("归档\\u000a.zip"));
        assert!(report.contains("部分校验，已读取 1 个文件（42 字节），跳过 2 项"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report");
        let saved = save(&path, &report).unwrap();
        assert_eq!(saved.file_name().unwrap(), "report.txt");
        assert_eq!(save(&path, "replacement").unwrap_err().code, "exists");
        assert_eq!(std::fs::read_to_string(saved).unwrap(), report);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
