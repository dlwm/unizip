use serde::{Deserialize, Serialize};
use std::{fs::Metadata, path::PathBuf, time::UNIX_EPOCH};

pub type Result<T> = std::result::Result<T, Problem>;

#[derive(Clone, Debug)]
pub struct Problem {
    pub code: &'static str,
    pub message: String,
}

// Errors received from the decoder are data, including their code.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct WorkerError {
    pub code: String,
    pub message: String,
}

impl From<Problem> for WorkerError {
    fn from(error: Problem) -> Self {
        Self {
            code: error.code.into(),
            message: error.message,
        }
    }
}

impl Problem {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl From<std::io::Error> for Problem {
    fn from(value: std::io::Error) -> Self {
        if value.kind() == std::io::ErrorKind::StorageFull {
            return Self::new(
                "disk_space",
                "目标磁盘空间不足。请选择其他文件夹或释放空间。",
            );
        }
        if value
            .get_ref()
            .is_some_and(|cause| cause.is::<crate::jobs::budget::StagingLimit>())
        {
            return Self::new("limit", value.to_string());
        }
        Self::new("io", value.to_string())
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionPlacement {
    #[default]
    Folder,
    Smart,
    Merge,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeConflict {
    #[default]
    Stop,
    Skip,
    Overwrite,
    KeepBoth,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionLayout {
    #[default]
    Preserve,
    StripOuter,
    Flat,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Encoding {
    #[default]
    Auto,
    Utf8,
    Gb18030,
    Big5,
    Cp932,
    Cp949,
    Cp437,
    Cp850,
    Cp866,
    Windows1251,
    Windows1252,
    Koi8r,
}

impl Encoding {
    pub fn charset(self) -> Option<&'static str> {
        Some(match self {
            Self::Auto => return None,
            Self::Utf8 => "UTF-8",
            Self::Gb18030 => "GB18030",
            Self::Big5 => "BIG5",
            Self::Cp932 => "CP932",
            Self::Cp949 => "CP949",
            Self::Cp437 => "CP437",
            Self::Cp850 => "CP850",
            Self::Cp866 => "CP866",
            Self::Windows1251 => "CP1251",
            Self::Windows1252 => "CP1252",
            Self::Koi8r => "KOI8-R",
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    File,
    Directory,
    Blocked,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Entry {
    pub id: usize,
    pub path: String,
    pub kind: Kind,
    pub size: Option<u64>,
    pub modified: Option<i64>,
    pub encrypted: bool,
    pub blocked: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ArchiveStamp {
    size: u64,
    modified_seconds: i64,
    modified_nanos: u32,
}

impl ArchiveStamp {
    pub fn from_metadata(metadata: &Metadata) -> Option<Self> {
        let (seconds, nanos) = match metadata.modified().ok()?.duration_since(UNIX_EPOCH) {
            Ok(duration) => (
                i64::try_from(duration.as_secs()).ok()?,
                duration.subsec_nanos(),
            ),
            Err(error) => {
                let duration = error.duration();
                let seconds = -i64::try_from(duration.as_secs()).ok()?;
                match duration.subsec_nanos() {
                    0 => (seconds, 0),
                    nanos => (seconds.checked_sub(1)?, 1_000_000_000 - nanos),
                }
            }
        };
        Some(Self {
            size: metadata.len(),
            modified_seconds: seconds,
            modified_nanos: nanos,
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum Edit {
    Add {
        sources: Vec<PathBuf>,
        directory: String,
    },
    Remove {
        entries: Vec<Entry>,
    },
    Rename {
        entry: Entry,
        name: String,
    },
    RenameFolder {
        directory: String,
        name: String,
    },
    Move {
        target: EditTarget,
        directory: String,
    },
    CreateFolder {
        directory: String,
        name: String,
    },
    Replace {
        entry: Entry,
        source: PathBuf,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EditTarget {
    File { entry: Entry },
    Directory { path: String },
}

impl Edit {
    pub fn sources(&self) -> &[PathBuf] {
        match self {
            Self::Add { sources, .. } => sources,
            Self::Replace { source, .. } => std::slice::from_ref(source),
            _ => &[],
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct EmbeddedZip {
    pub offset: u64,
    pub end: u64,
    pub zip64: bool,
    #[serde(default)]
    pub standalone: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct EmbeddedTarget {
    pub footer: String,
    pub source: EmbeddedSource,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct EmbeddedSource {
    pub stamp: ArchiveStamp,
    pub identity: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct EmbeddedCandidate {
    pub zip: EmbeddedZip,
    pub entries: u64,
    pub target: EmbeddedTarget,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Listing {
    pub entries: Vec<Entry>,
    pub format: String,
    pub engine: String,
    pub bytes: u64,
    pub archive_bytes: u64,
    pub editable_zip: Option<ArchiveStamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_volume: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_stem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedded_zip: Option<EmbeddedZip>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedded_target: Option<EmbeddedTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_identity: Option<crate::jobs::sources::ArchiveIdentity>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Zip,
    SevenZip,
    Tar,
    TarGz,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CreateSettings {
    pub format: Format,
    pub level: u8,
    #[serde(default)]
    pub encrypt_names: bool,
    #[serde(default)]
    pub source_delivery: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Conversion {
    pub format: Format,
    pub level: u8,
    pub protection: OutputProtection,
}

impl Conversion {
    pub fn validate(&self) -> Result<()> {
        if self.level > 9 {
            return Err(Problem::new("options", "压缩级别无效。"));
        }
        match &self.protection {
            OutputProtection::Plain => Ok(()),
            OutputProtection::Password { encrypt_names, .. } => {
                validate_passwords(self.protection.passwords())?;
                if !matches!(self.format, Format::Zip | Format::SevenZip) {
                    return Err(Problem::new("options", "只有 ZIP 和 7z 支持设置输出密码。"));
                }
                if *encrypt_names && !matches!(self.format, Format::SevenZip) {
                    return Err(Problem::new("options", "只有 7z 支持加密文件名。"));
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum OutputProtection {
    Plain,
    Password {
        password: String,
        #[serde(default)]
        encrypt_names: bool,
    },
}

impl OutputProtection {
    pub fn passwords(&self) -> &[String] {
        match self {
            Self::Plain => &[],
            Self::Password { password, .. } => std::slice::from_ref(password),
        }
    }

    pub fn encrypt_names(&self) -> bool {
        matches!(
            self,
            Self::Password {
                encrypt_names: true,
                ..
            }
        )
    }
}

impl std::fmt::Debug for OutputProtection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Plain => formatter.write_str("Plain"),
            Self::Password { .. } => formatter.write_str("Password"),
        }
    }
}

impl Drop for OutputProtection {
    fn drop(&mut self) {
        if let Self::Password { password, .. } = self {
            zeroize::Zeroize::zeroize(password);
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Split {
    pub name: String,
    pub bytes: u64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Task {
    List {
        source: PathBuf,
        encoding: Encoding,
        passwords: Vec<String>,
        embedded: Option<EmbeddedTarget>,
    },
    Test {
        source: PathBuf,
        encoding: Encoding,
        passwords: Vec<String>,
        selection: Option<Vec<Entry>>,
        embedded: Option<EmbeddedTarget>,
    },
    Extract {
        source: PathBuf,
        encoding: Encoding,
        passwords: Vec<String>,
        selection: Option<Vec<Entry>>,
        stage: PathBuf,
        embedded: Option<EmbeddedTarget>,
    },
    SaveEntry {
        source: PathBuf,
        encoding: Encoding,
        entry: Entry,
        passwords: Vec<String>,
        stage: PathBuf,
        max_bytes: Option<u64>,
        embedded: Option<EmbeddedTarget>,
    },
    Preview {
        source: PathBuf,
        encoding: Encoding,
        passwords: Vec<String>,
        entry: Entry,
        embedded: Option<EmbeddedTarget>,
    },
    ScanEmbedded {
        source: PathBuf,
        embedded: Option<EmbeddedTarget>,
    },
    Inspect {
        source: PathBuf,
        embedded: Option<EmbeddedTarget>,
        stamp: Option<EmbeddedSource>,
        comment: bool,
        digest: bool,
    },
    SaveEmbedded {
        source: PathBuf,
        embedded: EmbeddedTarget,
        stage: PathBuf,
    },
    CreateEmbedded {
        carrier: PathBuf,
        archive: PathBuf,
        name: String,
        stage: PathBuf,
    },
    RewriteComment {
        source: PathBuf,
        stamp: EmbeddedSource,
        comment: String,
        stage: PathBuf,
    },
    Revise {
        source: PathBuf,
        encoding: Encoding,
        stamp: ArchiveStamp,
        edit: Edit,
        stage: PathBuf,
    },
    Convert {
        source: PathBuf,
        encoding: Encoding,
        embedded: Option<EmbeddedTarget>,
        stage: PathBuf,
        conversion: Conversion,
        passwords: Vec<String>,
    },
    Create {
        sources: Vec<PathBuf>,
        stage: PathBuf,
        #[serde(flatten)]
        settings: CreateSettings,
        passwords: Vec<String>,
        split: Option<Split>,
        zip_comment: Option<String>,
    },
}

impl Task {
    pub fn archive_source_mut(&mut self) -> Option<&mut PathBuf> {
        match self {
            Self::List { source, .. }
            | Self::Test { source, .. }
            | Self::Extract { source, .. }
            | Self::SaveEntry { source, .. }
            | Self::Preview { source, .. }
            | Self::ScanEmbedded { source, .. }
            | Self::Inspect { source, .. }
            | Self::SaveEmbedded { source, .. }
            | Self::RewriteComment { source, .. }
            | Self::Revise { source, .. }
            | Self::Convert { source, .. } => Some(source),
            Self::Create { .. } | Self::CreateEmbedded { .. } => None,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum Event {
    Activity,
    Progress(Progress),
    Finished(Outcome),
    Failed(WorkerError),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Progress {
    pub files: usize,
    pub bytes: u64,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volumes: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_items: Option<usize>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BatchItem {
    pub source: PathBuf,
    pub result: BatchResult,
}

#[cfg(any(feature = "desktop", test))]
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchOperation {
    Extract,
    Test,
    Convert,
}

#[cfg(any(feature = "desktop", test))]
impl BatchOperation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Extract => "解压",
            Self::Test => "校验",
            Self::Convert => "转换",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BatchResult {
    Completed {
        path: PathBuf,
        files: usize,
        bytes: u64,
        skipped: usize,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        source_mark_unavailable: bool,
    },
    Merged {
        #[serde(flatten)]
        result: MergeResult,
    },
    Verified {
        files: usize,
        bytes: u64,
        skipped: usize,
    },
    Skipped {
        error: WorkerError,
    },
    Failed {
        error: WorkerError,
    },
    Cancelled,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MergeResult {
    pub path: PathBuf,
    pub files: usize,
    pub bytes: u64,
    pub skipped: usize,
    pub overwritten: usize,
    #[serde(default)]
    pub renamed: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub source_mark_unavailable: bool,
    pub error: Option<WorkerError>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Outcome {
    Listing {
        listing: Listing,
    },
    EmbeddedCandidates {
        candidates: Vec<EmbeddedCandidate>,
        more: bool,
    },
    ArchiveDetails {
        bytes: u64,
        stamp: EmbeddedSource,
        zip_comment: Option<String>,
        sha256: Option<String>,
        #[serde(default)]
        can_edit_comment: bool,
    },
    Batch {
        items: Vec<BatchItem>,
    },
    NestedArchive {
        path: PathBuf,
    },
    Merged {
        #[serde(flatten)]
        result: MergeResult,
    },
    Preview {
        path: String,
        text: String,
        encoding: String,
    },
    Processed {
        files: usize,
        bytes: u64,
        skipped: usize,
        path: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        archive_bytes: Option<u64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        source_mark_unavailable: bool,
    },
    SplitArchive {
        files: usize,
        bytes: u64,
        path: PathBuf,
        first_volume: PathBuf,
        archive_bytes: u64,
        volumes: usize,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        source_mark_unavailable: bool,
    },
}

pub const MAX_PREVIEW: usize = 256 * 1024;
pub const MAX_BATCH: usize = 64;
pub const MAX_VOLUMES: usize = 128;
pub const MAX_ENTRIES: usize = 100_000;
pub const MAX_FILE: u64 = 32 * 1024 * 1024 * 1024;
pub const MAX_OUTPUT: u64 = 128 * 1024 * 1024 * 1024;
pub const MAX_PATH: usize = 1_024;
pub const MAX_PASSWORDS: usize = 64;

pub fn validate_passwords(passwords: &[String]) -> Result<()> {
    if passwords.len() > MAX_PASSWORDS
        || passwords
            .iter()
            .any(|p| p.is_empty() || p.len() > 1024 || p.contains('\0'))
    {
        return Err(Problem::new(
            "password",
            "密码列表无效。最多 64 项，每项最多 1024 字节。",
        ));
    }
    Ok(())
}
