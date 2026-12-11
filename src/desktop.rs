use crate::{
    jobs::{self, Cancellation, Request},
    localization,
    model::{self, EmbeddedTarget, Outcome, Problem, WorkerError},
    shell_integration,
    volumes::{MAX_INCOMING, batch_inputs},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs,
    io::{BufReader, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{
    AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};
use tauri_plugin_dialog::DialogExt;
use zeroize::{Zeroize, Zeroizing};

#[cfg(any(windows, target_os = "macos"))]
mod archive_drag;
mod batch_folder;
#[cfg(target_os = "macos")]
mod create_progress;
#[cfg(windows)]
mod explorer_drag;
#[cfg(target_os = "macos")]
mod finder_drag;
mod nested;
mod open_entry;

type Response<T> = std::result::Result<T, WorkerError>;

#[derive(Default)]
struct Desktop {
    active: Mutex<Option<ActiveJob>>,
    closing: AtomicBool,
    pending: Mutex<IncomingFiles>,
    quick_create_size: Mutex<Option<tauri::PhysicalSize<u32>>>,
    last_output: Mutex<HashMap<String, PathBuf>>,
    vault_lock: Mutex<()>,
    integration_lock: Mutex<()>,
    unlocked: Mutex<Option<Unlocked>>,
    nested: Mutex<nested::Chain>,
}

struct ActiveJob {
    window: String,
    cancellation: Cancellation,
    close_window: bool,
}

#[derive(Default, Serialize)]
struct IncomingFiles {
    paths: Vec<PathBuf>,
    queue: bool,
    folders: Vec<PathBuf>,
    open_archive: Option<PathBuf>,
    extractions: Vec<ExternalExtraction>,
}

const MAX_EXTERNAL_EXTRACTIONS: usize = 16;
const QUICK_CREATE: &str = "quick-create";
const CREATE_MIN_WIDTH: f64 = 520.0;
const CREATE_MIN_HEIGHT: f64 = 320.0;

#[derive(Serialize)]
struct ExternalExtraction {
    paths: Vec<PathBuf>,
}

struct Unlocked {
    path: PathBuf,
    embedded: Option<EmbeddedTarget>,
    passwords: Zeroizing<Vec<String>>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Credential {
    id: String,
    label: String,
}

fn issue(code: &'static str, message: impl Into<String>) -> WorkerError {
    Problem::new(code, message).into()
}

#[tauri::command]
async fn choose(
    app: AppHandle,
    window: WebviewWindow,
    kind: String,
    directory: Option<PathBuf>,
    file_name: Option<String>,
) -> Response<Vec<PathBuf>> {
    tauri::async_runtime::spawn_blocking(move || {
        let locale = localization::preference(app.path().app_config_dir().ok().as_deref());
        let tr = |source: &'static str| localization::text_for(&locale, source);
        let mut dialog = app.dialog().file();
        if window.label() == QUICK_CREATE {
            dialog = dialog.set_parent(&window);
        }
        if let Some(directory) = directory.filter(|p| p.is_dir()) {
            dialog = dialog.set_directory(directory);
        }
        let paths = match kind.as_str() {
            "archive" => dialog
                .set_title(tr("打开压缩包"))
                .blocking_pick_file()
                .into_iter()
                .collect(),
            "archive_batch" => dialog
                .set_title(tr("选择归档"))
                .blocking_pick_files()
                .unwrap_or_default(),
            "archive_folder" => dialog
                .set_title(tr("从文件夹添加归档"))
                .blocking_pick_folder()
                .into_iter()
                .collect(),
            "files" => dialog
                .set_title(tr("选择要压缩的文件"))
                .blocking_pick_files()
                .unwrap_or_default(),
            "replacement" => dialog
                .set_title(tr("选择替换文件"))
                .blocking_pick_file()
                .into_iter()
                .collect(),
            "embedded_carrier" | "embedded_archive" => dialog
                .set_title(tr(if kind == "embedded_carrier" {
                    "选择载体文件"
                } else {
                    "选择要嵌入的 ZIP"
                }))
                .blocking_pick_file()
                .into_iter()
                .collect(),
            "folders" => dialog
                .set_title(tr("选择文件夹"))
                .blocking_pick_folders()
                .unwrap_or_default(),
            #[cfg(windows)]
            "drag_staging" => dialog
                .set_title(tr("选择拖出暂存文件夹"))
                .blocking_pick_folder()
                .into_iter()
                .collect(),
            "destination" => dialog
                .set_title(tr("选择输出位置"))
                .blocking_pick_folder()
                .into_iter()
                .collect(),
            "save_zip" | "save_zip_comment" => {
                if let Some(window) = app.get_webview_window("main") {
                    dialog = dialog.set_parent(&window);
                }
                dialog
                    .set_title(tr(if kind == "save_zip_comment" {
                        "保存 ZIP 注释副本"
                    } else {
                        "另存内嵌 ZIP"
                    }))
                    .add_filter(tr("ZIP 归档"), &["zip"])
                    .set_file_name(file_name.as_deref().unwrap_or_else(|| tr("内嵌归档.zip")))
                    .blocking_save_file()
                    .into_iter()
                    .collect()
            }
            _ => return Err(issue("options", "无效的文件选择操作。")),
        };
        let paths = paths
            .into_iter()
            .map(|path| path.into_path().map_err(|e| issue("io", e.to_string())))
            .collect::<Response<Vec<_>>>()?;
        match kind.as_str() {
            #[cfg(windows)]
            "drag_staging" => {
                if let Some(path) = paths.first() {
                    explorer_drag::validate_directory(path)?;
                }
                Ok(paths)
            }
            "archive_batch" => Ok(batch_inputs(paths)),
            "archive_folder" => match paths.first() {
                Some(folder) => {
                    let found = batch_folder::candidates(folder)?;
                    if found.is_empty() {
                        return Err(issue("empty", "此文件夹没有识别到归档。"));
                    }
                    Ok(batch_inputs(found))
                }
                None => Ok(Vec::new()),
            },
            _ => Ok(paths),
        }
    })
    .await
    .map_err(|_| issue("ui", "文件选择窗口未能完成。"))?
}

fn export_report(
    app: &AppHandle,
    title: &str,
    name: &str,
    directory: Option<&Path>,
    report: &str,
) -> Response<Option<PathBuf>> {
    let language = localization::preference(app.path().app_config_dir().ok().as_deref());
    let mut dialog = app
        .dialog()
        .file()
        .set_title(localization::text_for(&language, title))
        .add_filter(localization::text_for(&language, "文本文档"), &["txt"])
        .set_file_name(name);
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.set_parent(&window);
    }
    if let Some(directory) = directory.filter(|path| path.is_dir()) {
        dialog = dialog.set_directory(directory);
    }
    let Some(path) = dialog.blocking_save_file() else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| issue("io", e.to_string()))?;
    crate::reports::save(&path, report)
        .map(Some)
        .map_err(Into::into)
}

#[tauri::command]
async fn export_batch_report(
    app: AppHandle,
    operation: model::BatchOperation,
    items: Vec<model::BatchItem>,
) -> Response<Option<PathBuf>> {
    tauri::async_runtime::spawn_blocking(move || {
        let report = crate::reports::format_batch(operation, &items)?;
        export_report(
            &app,
            "导出批量报告",
            &format!("UniZip-{}报告.txt", operation.label()),
            items.first().and_then(|item| item.source.parent()),
            &report,
        )
    })
    .await
    .map_err(|_| issue("ui", "导出报告未能完成。"))?
}

#[tauri::command]
async fn export_archive_report(
    app: AppHandle,
    archive: String,
    format: String,
    entries: Vec<model::Entry>,
    directory: Option<PathBuf>,
) -> Response<Option<PathBuf>> {
    tauri::async_runtime::spawn_blocking(move || {
        let report = crate::reports::format_inventory(&archive, &format, &entries)?;
        let output = export_report(
            &app,
            "导出归档目录",
            "UniZip-归档目录.txt",
            directory.as_deref(),
            &report,
        )?;
        if let Some(path) = &output {
            app.state::<Desktop>()
                .last_output
                .lock()
                .unwrap()
                .insert("main".into(), path.clone());
        }
        Ok(output)
    })
    .await
    .map_err(|_| issue("ui", "导出目录未能完成。"))?
}

#[tauri::command]
fn decoder_isolation() -> &'static str {
    crate::confinement::status()
}

#[tauri::command]
async fn perform(
    app: AppHandle,
    window: WebviewWindow,
    request: Request,
    password: Option<String>,
    credentials: Vec<String>,
    expected_input: Option<jobs::sources::ArchiveIdentity>,
) -> Response<Outcome> {
    perform_job(
        app,
        window,
        request,
        password,
        credentials,
        expected_input,
        true,
    )
    .await
}

async fn perform_job(
    app: AppHandle,
    window: WebviewWindow,
    request: Request,
    password: Option<String>,
    credentials: Vec<String>,
    expected_input: Option<jobs::sources::ArchiveIdentity>,
    remember_output: bool,
) -> Response<Outcome> {
    let password = Zeroizing::new(password);
    let cancellation = Cancellation::default();
    let label = window.label();
    {
        let state = app.state::<Desktop>();
        let mut active = state.active.lock().unwrap();
        if active.is_some() {
            return Err(issue("busy", "当前已有任务正在进行。"));
        }
        *active = Some(ActiveJob {
            window: label.into(),
            cancellation: cancellation.clone(),
            close_window: false,
        });
    }

    let worker_app = app.clone();
    let event_target = label.to_owned();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let state = worker_app.state::<Desktop>();
        let mut passwords = Zeroizing::new(Vec::new());
        let listing_source = match &request {
            Request::List { source, .. } => Some(source.clone()),
            _ => None,
        };
        if let Some(password) = password.as_ref().filter(|p| !p.is_empty()) {
            passwords.push(password.clone());
        }
        if credentials.len() > model::MAX_PASSWORDS {
            return Err(issue("vault", "所选密码太多。"));
        }
        if !credentials.is_empty() {
            let _guard = state.vault_lock.lock().unwrap();
            let (_, entries) = read_index(&worker_app)?;
            for id in credentials {
                if !entries.iter().any(|e| e.id == id) {
                    return Err(issue("vault", "密码条目已删除。请重新选择。"));
                }
                let mut secret = read_secret(&id)?;
                if passwords.contains(&secret) {
                    secret.zeroize();
                } else {
                    passwords.push(secret);
                }
            }
        }
        if passwords.is_empty()
            && let Request::List {
                source, embedded, ..
            }
            | Request::OpenNested {
                source, embedded, ..
            }
            | Request::OpenEntry {
                source, embedded, ..
            }
            | Request::Extract {
                source, embedded, ..
            }
            | Request::Test {
                source, embedded, ..
            }
            | Request::Preview {
                source, embedded, ..
            }
            | Request::SaveEntry {
                source, embedded, ..
            }
            | Request::Convert {
                source, embedded, ..
            } = &request
            && let Some(unlocked) = &*state.unlocked.lock().unwrap()
            && &unlocked.path == source
            && &unlocked.embedded == embedded
        {
            passwords = unlocked.passwords.clone();
        }
        let (request, staged_entry) = if matches!(request, Request::OpenEntry { .. }) {
            let cache = worker_app
                .path()
                .app_cache_dir()
                .map_err(|error| issue("io", error.to_string()))?;
            let (request, pending) = open_entry::prepare(request, &cache)?;
            (request, Some(pending))
        } else {
            (request, None)
        };
        let (request, staged_nested) = state.nested.lock().unwrap().prepare(request, &passwords)?;
        let retained = listing_source.map(|path| (path, passwords.clone()));
        let result = jobs::run(
            request,
            std::mem::take(&mut *passwords),
            cancellation.clone(),
            worker_app.path().resource_dir().ok().as_deref(),
            expected_input,
            |update| match update {
                jobs::Update::Archive(progress) => {
                    let _ = worker_app.emit_to(&event_target, "unizip-progress", progress);
                }
                jobs::Update::Batch(progress) => {
                    let _ = worker_app.emit_to(&event_target, "unizip-batch-progress", progress);
                }
            },
        );
        if let Some((path, passwords)) = retained
            && let Ok(Outcome::Listing { listing }) = &result
        {
            *state.unlocked.lock().unwrap() = Some(Unlocked {
                path: listing.first_volume.clone().unwrap_or(path),
                embedded: listing.embedded_target.clone(),
                passwords,
            });
        }
        if let Some(slot) = staged_nested {
            return state.nested.lock().unwrap().finish(slot, result?);
        }
        if let Some(entry) = staged_entry {
            let outcome = result?;
            if cancellation.is_cancelled() {
                return Err(issue("cancelled", "操作已取消。"));
            }
            return entry.finish(outcome, open_entry::open_with_system);
        }
        result
    })
    .await
    .unwrap_or_else(|_| Err(issue("worker", "后台任务异常退出。")));

    let state = app.state::<Desktop>();
    let close_window = state
        .active
        .lock()
        .unwrap()
        .take()
        .is_some_and(|job| job.close_window);
    let output = match &result {
        Ok(Outcome::Processed { path, .. }) => path.as_ref(),
        Ok(Outcome::Merged { result }) => Some(&result.path),
        Ok(Outcome::SplitArchive { path, .. }) => Some(path),
        Ok(Outcome::Batch { items }) => items.iter().rev().find_map(|item| match &item.result {
            model::BatchResult::Completed { path, .. } => Some(path),
            model::BatchResult::Merged { result } => Some(&result.path),
            _ => None,
        }),
        _ => None,
    };
    if let Some(path) = output.filter(|_| remember_output) {
        state
            .last_output
            .lock()
            .unwrap()
            .insert(label.into(), path.clone());
    }
    if state.closing.load(Ordering::Acquire) {
        app.exit(0);
    } else if close_window {
        let _ = window.destroy();
    }
    result
}

#[tauri::command]
fn close_nested(path: PathBuf, restore: bool, state: State<'_, Desktop>) -> Response<()> {
    let active = state.active.lock().unwrap();
    if active.is_some() {
        return Err(issue("busy", "请在当前任务完成后关闭内层归档。"));
    }
    let parent = state.nested.lock().unwrap().close(&path)?;
    if restore {
        *state.unlocked.lock().unwrap() = Some(parent);
    }
    Ok(())
}

#[tauri::command]
fn cancel(window: WebviewWindow, state: State<'_, Desktop>) {
    if let Some(job) = state
        .active
        .lock()
        .unwrap()
        .as_ref()
        .filter(|job| job.window == window.label())
    {
        job.cancellation.cancel();
    }
}

#[tauri::command]
async fn take_external(state: State<'_, Desktop>) -> Response<IncomingFiles> {
    let mut incoming = {
        let mut pending = state.pending.lock().unwrap();
        let folders = std::mem::take(&mut pending.folders);
        let incoming = std::mem::take(&mut *pending);
        pending.folders = folders;
        incoming
    };
    if incoming.extractions.is_empty() && !incoming.queue && incoming.paths.len() < 2 {
        return Ok(incoming);
    }
    tauri::async_runtime::spawn_blocking(move || {
        if incoming.queue || incoming.paths.len() > 1 {
            incoming.queue = true;
            incoming.paths = batch_inputs(incoming.paths);
        }
        for extraction in &mut incoming.extractions {
            extraction.paths = batch_inputs(std::mem::take(&mut extraction.paths));
        }
        incoming
    })
    .await
    .map_err(|_| issue("ui", "无法读取待打开的归档。"))
}

fn external_args(args: impl IntoIterator<Item = OsString>, directory: &Path) -> IncomingFiles {
    let mut args = args.into_iter().peekable();
    let flag = args.peek().and_then(|arg| arg.to_str());
    let queue = flag == Some("--enqueue-extract");
    let folders_only = cfg!(target_os = "macos") && flag == Some("--create-from-folders");
    let create = folders_only || flag == Some("--create-from-selection");
    let open = cfg!(target_os = "macos") && flag == Some("--open-archive");
    let extract_to = flag == Some("--extract-to") || (cfg!(target_os = "macos") && queue);
    if queue || create || open || extract_to {
        args.next();
    }
    let paths = args.map(|file| directory.join(file));
    if extract_to {
        let paths: Vec<_> = paths
            .filter(|path| path.is_file())
            .take(MAX_INCOMING)
            .collect();
        IncomingFiles {
            extractions: (!paths.is_empty())
                .then_some(ExternalExtraction { paths })
                .into_iter()
                .collect(),
            ..IncomingFiles::default()
        }
    } else if create {
        let mut seen = HashSet::new();
        let folders = paths
            .filter(|path| {
                path.file_name().is_some()
                    && (path.is_dir() || (!folders_only && path.is_file()))
                    && seen.insert(path.clone())
            })
            .take(MAX_INCOMING)
            .collect();
        IncomingFiles {
            folders,
            ..IncomingFiles::default()
        }
    } else if open {
        let mut files = paths.filter(|path| path.is_file());
        let first = files.next();
        if let Some(second) = files.next() {
            IncomingFiles {
                paths: first
                    .into_iter()
                    .chain([second])
                    .chain(files)
                    .take(MAX_INCOMING)
                    .collect(),
                queue: true,
                ..IncomingFiles::default()
            }
        } else {
            IncomingFiles {
                open_archive: first,
                ..IncomingFiles::default()
            }
        }
    } else {
        IncomingFiles {
            paths: paths.take(MAX_INCOMING).collect(),
            queue,
            ..IncomingFiles::default()
        }
    }
}

fn build_window(
    builder: WebviewWindowBuilder<'_, tauri::Wry, AppHandle>,
) -> tauri::Result<WebviewWindow> {
    #[cfg(windows)]
    {
        // Add both HWND icons before Explorer can create a taskbar button.
        let window = builder.visible(false).build()?;
        if let Ok(hwnd) = window.hwnd() {
            crate::windows_taskbar::set_window_icons(hwnd);
        }
        window.show()?;
        Ok(window)
    }
    #[cfg(not(windows))]
    builder.build()
}

fn main_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    if let Some(window) = app.get_webview_window("main") {
        return Ok(window);
    }
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|config| config.label == "main")
        .expect("UniZip main window config");
    let directory = app.path().app_config_dir().ok();
    build_window(
        WebviewWindowBuilder::from_config(app, config)?
            .initialization_script(localization::window_script(directory.as_deref())),
    )
}

fn receive_args(app: &AppHandle, incoming: IncomingFiles) -> tauri::Result<()> {
    if !incoming.folders.is_empty() {
        {
            let desktop = app.state::<Desktop>();
            let mut pending = desktop.pending.lock().unwrap();
            let remaining = MAX_INCOMING.saturating_sub(pending.folders.len());
            pending
                .folders
                .extend(incoming.folders.into_iter().take(remaining));
        }
        let window = if let Some(window) = app.get_webview_window(QUICK_CREATE) {
            window
        } else {
            let directory = app.path().app_config_dir().ok();
            let language = localization::preference(directory.as_deref());
            build_window(
                WebviewWindowBuilder::new(app, QUICK_CREATE, WebviewUrl::default())
                    .initialization_script("window.__UNIZIP_QUICK_CREATE__ = true;")
                    .initialization_script(localization::window_script(directory.as_deref()))
                    .title(localization::text_for(&language, "新建压缩包"))
                    .inner_size(620.0, 370.0)
                    .min_inner_size(CREATE_MIN_WIDTH, CREATE_MIN_HEIGHT)
                    .maximizable(false)
                    .center(),
            )?
        };
        let _ = window.unminimize();
        let _ = window.set_focus();
        return app.emit_to(QUICK_CREATE, "unizip-create", ());
    }

    let window = main_window(app)?;
    let _ = window.unminimize();
    let _ = window.set_focus();
    if incoming.open_archive.is_some() || !incoming.extractions.is_empty() {
        let desktop = app.state::<Desktop>();
        {
            let mut pending = desktop.pending.lock().unwrap();
            if let Some(path) = incoming.open_archive {
                pending.open_archive = Some(path);
            }
            let remaining = MAX_EXTERNAL_EXTRACTIONS.saturating_sub(pending.extractions.len());
            pending
                .extractions
                .extend(incoming.extractions.into_iter().take(remaining));
        }
        let _ = app.emit_to("main", "unizip-open", ());
    }
    receive_files(app, incoming.paths, incoming.queue);
    Ok(())
}

#[tauri::command]
fn take_create_sources(window: WebviewWindow, state: State<'_, Desktop>) -> Vec<PathBuf> {
    if window.label() == QUICK_CREATE {
        return std::mem::take(&mut state.pending.lock().unwrap().folders);
    }
    Vec::new()
}

#[tauri::command]
async fn set_create_window_compact(
    window: WebviewWindow,
    state: State<'_, Desktop>,
    compact: bool,
) -> Response<()> {
    if window.label() != QUICK_CREATE {
        return Err(issue("ui", "此操作只能在快捷压缩窗口中使用。"));
    }
    let mut form_size = state.quick_create_size.lock().unwrap();
    let ui_error = |error: tauri::Error| issue("ui", error.to_string());
    if compact {
        if form_size.is_none() {
            *form_size = Some(window.inner_size().map_err(ui_error)?);
        }
        window
            .set_min_size(Some(tauri::LogicalSize::new(400.0, 155.0)))
            .map_err(ui_error)?;
        window
            .set_size(tauri::LogicalSize::new(445.0, 160.0))
            .map_err(ui_error)?;
    } else if let Some(size) = *form_size {
        window
            .set_min_size(Some(tauri::LogicalSize::new(
                CREATE_MIN_WIDTH,
                CREATE_MIN_HEIGHT,
            )))
            .map_err(ui_error)?;
        window.set_size(size).map_err(ui_error)?;
        *form_size = None;
    }
    Ok(())
}

#[tauri::command]
fn close_create_window(window: WebviewWindow, state: State<'_, Desktop>) -> Response<()> {
    if window.label() != QUICK_CREATE {
        return Err(issue("ui", "此操作只能在快捷压缩窗口中使用。"));
    }
    if state
        .active
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|job| job.window == QUICK_CREATE)
    {
        return Err(issue("busy", "请先取消正在进行的压缩。"));
    }
    window
        .destroy()
        .map_err(|error| issue("ui", error.to_string()))?;
    *state.quick_create_size.lock().unwrap() = None;
    Ok(())
}

#[tauri::command]
async fn open_created_archive(window: WebviewWindow, path: PathBuf) -> Response<()> {
    let app = window.app_handle().clone();
    if window.label() != QUICK_CREATE || !path.is_file() {
        return Err(issue("io", "找不到刚创建的压缩包。"));
    }
    let (result, mut completed) = tauri::async_runtime::channel(1);
    app.clone()
        .run_on_main_thread(move || {
            let incoming = IncomingFiles {
                open_archive: Some(path),
                ..IncomingFiles::default()
            };
            let _ = result.try_send(receive_args(&app, incoming));
        })
        .map_err(|error| issue("ui", error.to_string()))?;
    completed
        .recv()
        .await
        .ok_or_else(|| issue("ui", "未能打开 UniZip 主窗口。"))?
        .map_err(|error| issue("ui", error.to_string()))
}

fn receive_files(app: &AppHandle, paths: impl IntoIterator<Item = PathBuf>, queue: bool) -> bool {
    let files: Vec<_> = paths
        .into_iter()
        .filter(|path| path.is_file())
        .take(MAX_INCOMING)
        .collect();
    if files.is_empty() {
        return false;
    }
    let desktop = app.state::<Desktop>();
    {
        let mut pending = desktop.pending.lock().unwrap();
        let remaining = MAX_INCOMING.saturating_sub(pending.paths.len());
        pending.paths.extend(files.into_iter().take(remaining));
        pending.queue |= queue;
    }
    let _ = app.emit_to("main", "unizip-open", ());
    true
}

#[tauri::command]
async fn queue_dropped_archives(app: AppHandle, paths: Vec<PathBuf>) -> Response<()> {
    tauri::async_runtime::spawn_blocking(move || {
        receive_files(&app, paths.into_iter().take(MAX_INCOMING), false);
    })
    .await
    .map_err(|_| issue("ui", "无法读取拖入的归档。"))
}

#[tauri::command]
fn reveal_output(window: WebviewWindow, state: State<'_, Desktop>) -> Response<()> {
    let path = state
        .last_output
        .lock()
        .unwrap()
        .get(window.label())
        .cloned()
        .ok_or_else(|| issue("io", "暂无已完成的输出。"))?;
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut cmd = std::process::Command::new("/usr/bin/open");
        cmd.arg("-R").arg(&path);
        cmd
    };
    #[cfg(windows)]
    let mut command = {
        let mut cmd = std::process::Command::new("explorer.exe");
        let mut arg = std::ffi::OsString::from("/select,");
        arg.push(&path);
        cmd.arg(arg);
        cmd
    };
    #[cfg(target_os = "linux")]
    let mut command = {
        let mut cmd = std::process::Command::new("/usr/bin/xdg-open");
        cmd.arg(path.parent().unwrap_or(&path));
        cmd
    };
    command.spawn().map_err(|e| issue("io", e.to_string()))?;
    Ok(())
}

fn read_index(app: &AppHandle) -> Response<(PathBuf, Vec<Credential>)> {
    let path = app
        .path()
        .app_data_dir()
        .map_err(|e| issue("vault", e.to_string()))?
        .join("vault-index.json");
    let entries = match fs::File::open(&path) {
        Ok(file) => serde_json::from_reader::<_, Vec<Credential>>(BufReader::new(file))
            .map_err(|_| issue("vault", "无法读取密码字典索引。"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(issue("vault", e.to_string())),
    };
    if entries.len() > model::MAX_PASSWORDS
        || entries
            .iter()
            .any(|e| uuid::Uuid::parse_str(&e.id).is_err())
    {
        return Err(issue("vault", "密码字典索引已损坏。"));
    }
    Ok((path, entries))
}

fn write_index(path: &Path, entries: &[Credential]) -> Response<()> {
    let parent = path
        .parent()
        .ok_or_else(|| issue("vault", "找不到应用数据目录。"))?;
    fs::create_dir_all(parent).map_err(|e| issue("vault", e.to_string()))?;
    let mut temp =
        tempfile::NamedTempFile::new_in(parent).map_err(|e| issue("vault", e.to_string()))?;
    serde_json::to_writer(&mut temp, entries).map_err(|e| issue("vault", e.to_string()))?;
    temp.flush().map_err(|e| issue("vault", e.to_string()))?;
    temp.persist(path)
        .map_err(|e| issue("vault", e.to_string()))?;
    Ok(())
}

#[cfg(any(windows, target_os = "macos"))]
fn system_entry(id: &str) -> Response<keyring::Entry> {
    keyring::Entry::new("app.unizip.desktop", id).map_err(|e| issue("vault", e.to_string()))
}

#[cfg(any(windows, target_os = "macos"))]
fn read_secret(id: &str) -> Response<String> {
    system_entry(id)?
        .get_password()
        .map_err(|e| issue("vault", e.to_string()))
}

#[cfg(any(windows, target_os = "macos"))]
fn save_secret(id: &str, password: &str) -> Response<()> {
    system_entry(id)?
        .set_password(password)
        .map_err(|e| issue("vault", e.to_string()))
}

#[cfg(any(windows, target_os = "macos"))]
fn delete_secret(id: &str) -> Response<()> {
    match system_entry(id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(issue("vault", e.to_string())),
    }
}

#[cfg(target_os = "linux")]
fn secret_tool(action: &str, id: &str) -> Response<std::process::Command> {
    let path = Path::new("/usr/bin/secret-tool");
    if !path.is_file() {
        return Err(issue(
            "vault",
            "请安装 libsecret 的 secret-tool 并启动桌面钥匙串。单次密码仍可直接输入。",
        ));
    }
    let mut cmd = std::process::Command::new(path);
    cmd.arg(action);
    if action == "store" {
        cmd.arg("--label=UniZip archive password");
    }
    cmd.args(["application", "app.unizip.desktop", "id", id]);
    Ok(cmd)
}

#[cfg(target_os = "linux")]
fn read_secret(id: &str) -> Response<String> {
    let response = secret_tool("lookup", id)?
        .output()
        .map_err(|e| issue("vault", e.to_string()))?;
    if !response.status.success() {
        return Err(issue("vault", "系统钥匙串中找不到此密码。"));
    }
    let mut value = String::from_utf8(response.stdout)
        .map_err(|_| issue("vault", "密码无法转换为 Unicode。"))?;
    if value.ends_with('\n') {
        value.pop();
    }
    Ok(value)
}

#[cfg(target_os = "linux")]
fn save_secret(id: &str, password: &str) -> Response<()> {
    use std::process::Stdio;
    if password.contains('\n') {
        return Err(issue("vault", "Linux 钥匙串密码条目仅支持单行文本。"));
    }
    let mut child = secret_tool("store", id)?
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| issue("vault", e.to_string()))?;
    let written = child.stdin.take().unwrap().write_all(password.as_bytes());
    let status = child.wait().map_err(|e| issue("vault", e.to_string()))?;
    written.map_err(|e| issue("vault", e.to_string()))?;
    if status.success() {
        Ok(())
    } else {
        Err(issue("vault", "系统钥匙串未能保存密码。"))
    }
}

#[cfg(target_os = "linux")]
fn delete_secret(id: &str) -> Response<()> {
    let status = secret_tool("clear", id)?
        .status()
        .map_err(|e| issue("vault", e.to_string()))?;
    if status.success() {
        Ok(())
    } else {
        Err(issue("vault", "系统钥匙串未能删除密码。"))
    }
}

#[tauri::command]
fn vault_list(app: AppHandle) -> Response<Vec<Credential>> {
    let state = app.state::<Desktop>();
    let _guard = state
        .vault_lock
        .try_lock()
        .map_err(|_| issue("vault", "系统钥匙串正在处理请求。"))?;
    read_index(&app).map(|(_, entries)| entries)
}

#[tauri::command]
async fn vault_add(app: AppHandle, label: String, password: String) -> Response<Vec<Credential>> {
    tauri::async_runtime::spawn_blocking(move || {
        let passwords = Zeroizing::new(vec![password]);
        model::validate_passwords(&passwords)?;
        let label = label.trim();
        if label.is_empty() || label.chars().count() > 80 || label.chars().any(char::is_control) {
            return Err(issue("vault", "请输入 1–80 字符的名称。"));
        }
        let state = app.state::<Desktop>();
        let _guard = state.vault_lock.lock().unwrap();
        let (path, mut entries) = read_index(&app)?;
        if entries.len() >= model::MAX_PASSWORDS {
            return Err(issue("vault", "密码字典已达 64 项。"));
        }
        let id = uuid::Uuid::new_v4().to_string();
        save_secret(&id, &passwords[0])?;
        entries.push(Credential {
            id: id.clone(),
            label: label.into(),
        });
        if let Err(error) = write_index(&path, &entries) {
            let _ = delete_secret(&id);
            return Err(error);
        }
        Ok(entries)
    })
    .await
    .map_err(|_| issue("vault", "系统钥匙串操作异常退出。"))?
}

#[tauri::command]
async fn vault_remove(app: AppHandle, id: String) -> Response<Vec<Credential>> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Desktop>();
        let _guard = state.vault_lock.lock().unwrap();
        let (path, mut entries) = read_index(&app)?;
        if let Some(index) = entries.iter().position(|e| e.id == id) {
            delete_secret(&id)?;
            entries.remove(index);
            write_index(&path, &entries)?;
        }
        Ok(entries)
    })
    .await
    .map_err(|_| issue("vault", "系统钥匙串操作异常退出。"))?
}

#[cfg(target_os = "macos")]
fn desktop_menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder};

    let language = localization::preference(app.path().app_config_dir().ok().as_deref());
    let tr = |source: &'static str| localization::text_for(&language, source);
    let application = SubmenuBuilder::new(app, "UniZip")
        .about_with_text(tr("关于 UniZip"), None)
        .separator()
        .hide_with_text(tr("隐藏 UniZip"))
        .hide_others_with_text(tr("隐藏其他应用"))
        .show_all_with_text(tr("显示全部"))
        .separator()
        .quit_with_text(tr("退出 UniZip"))
        .build()?;
    let file = SubmenuBuilder::new(app, tr("文件"))
        .items(&[
            &MenuItemBuilder::with_id("unizip:new", tr("新建压缩包…"))
                .accelerator("CmdOrCtrl+N")
                .build(app)?,
            &MenuItemBuilder::with_id("unizip:create-embedded", tr("创建内嵌 ZIP…")).build(app)?,
            &MenuItemBuilder::with_id("unizip:open", tr("打开压缩包…"))
                .accelerator("CmdOrCtrl+O")
                .build(app)?,
            &MenuItemBuilder::with_id("unizip:save-entry", tr("另存所选文件…"))
                .accelerator("CmdOrCtrl+Shift+S")
                .build(app)?,
            &MenuItemBuilder::with_id("unizip:batch", tr("批量解压…"))
                .accelerator("CmdOrCtrl+Shift+E")
                .build(app)?,
            &MenuItemBuilder::with_id("unizip:batch-test", tr("批量校验…")).build(app)?,
        ])
        .separator()
        .close_window_with_text(tr("关闭窗口"))
        .build()?;
    let edit = SubmenuBuilder::new(app, tr("编辑"))
        .undo_with_text(tr("撤销"))
        .redo_with_text(tr("重做"))
        .separator()
        .cut_with_text(tr("剪切"))
        .copy_with_text(tr("复制"))
        .paste_with_text(tr("粘贴"))
        .select_all_with_text(tr("全选"))
        .build()?;
    let view = SubmenuBuilder::new(app, tr("视图"))
        .text("unizip:work", tr("压缩包"))
        .text("unizip:vault", tr("密码字典"))
        .text("unizip:info", tr("格式与安全"))
        .separator()
        .item(
            &MenuItemBuilder::with_id("unizip:properties", tr("归档属性"))
                .accelerator("CmdOrCtrl+I")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id("unizip:search", tr("搜索归档内容"))
                .accelerator("CmdOrCtrl+F")
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id("unizip:select-entries", tr("按规则选择条目"))
                .accelerator("CmdOrCtrl+Shift+F")
                .build(app)?,
        )
        .fullscreen_with_text(tr("切换全屏"))
        .build()?;
    MenuBuilder::new(app)
        .items(&[&application, &file, &edit, &view])
        .build()
}

#[tauri::command]
fn set_interface_language(app: AppHandle, language: String) -> Response<()> {
    let error = || issue("ui", "无法保存语言设置。");
    let config = app.path().app_config_dir().map_err(|_| error())?;
    localization::save_preference(&config, &language).map_err(|_| error())?;
    #[cfg(target_os = "macos")]
    if let Ok(menu) = desktop_menu(&app) {
        let _ = app.set_menu(menu);
    }
    Ok(())
}

#[tauri::command]
fn set_appearance(window: tauri::WebviewWindow, mode: String) -> Response<()> {
    let theme = match mode.as_str() {
        "system" => None,
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => return Err(issue("options", "无效的外观选项。")),
    };
    window
        .set_theme(theme)
        .map_err(|error| issue("ui", error.to_string()))
}

#[cfg(unix)]
fn integration_dirs(app: &AppHandle) -> Response<(PathBuf, PathBuf)> {
    let config = app
        .path()
        .app_config_dir()
        .map_err(|error| issue("integration", error.to_string()))?;
    let home = app
        .path()
        .home_dir()
        .map_err(|error| issue("integration", error.to_string()))?;
    Ok((config, home))
}

#[tauri::command]
async fn integration_status(app: AppHandle) -> Response<shell_integration::Status> {
    tauri::async_runtime::spawn_blocking(move || {
        let desktop = app.state::<Desktop>();
        let _guard = desktop.integration_lock.lock().unwrap();
        #[cfg(unix)]
        let result = {
            let (config, home) = integration_dirs(&app)?;
            #[cfg(target_os = "macos")]
            if shell_integration::refresh(&config, &home)
                .map_err(|error| issue("integration", error.to_string()))?
            {
                let _ = refresh_macos_services(&app);
            }
            shell_integration::status(&config, &home)
        };
        #[cfg(windows)]
        let result = shell_integration::status();
        result.map_err(|error| issue("integration", error.to_string()))
    })
    .await
    .map_err(|error| issue("integration", error.to_string()))?
}

#[tauri::command]
async fn set_integration(
    app: AppHandle,
    enabled: Option<bool>,
) -> Response<shell_integration::Status> {
    tauri::async_runtime::spawn_blocking(move || {
        let desktop = app.state::<Desktop>();
        let _guard = desktop.integration_lock.lock().unwrap();
        #[cfg(unix)]
        let result = {
            let (config, home) = integration_dirs(&app)?;
            match enabled {
                Some(enabled) => shell_integration::set(&config, &home, enabled),
                #[cfg(target_os = "macos")]
                None => shell_integration::keep_existing(&config, &home),
                #[cfg(target_os = "linux")]
                None => shell_integration::status(&config, &home),
            }
        };
        #[cfg(windows)]
        let result = enabled.map_or_else(shell_integration::status, shell_integration::set);
        let result = result.map_err(|error| issue("integration", error.to_string()))?;
        #[cfg(target_os = "macos")]
        if enabled.is_some() {
            let _ = refresh_macos_services(&app);
        }
        Ok(result)
    })
    .await
    .map_err(|error| issue("integration", error.to_string()))?
}

#[cfg(target_os = "macos")]
fn refresh_macos_services(app: &AppHandle) -> Response<()> {
    let (done, refreshed) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || {
        #[link(name = "AppKit", kind = "framework")]
        unsafe extern "C" {
            fn NSUpdateDynamicServices();
        }
        unsafe { NSUpdateDynamicServices() };
        let _ = done.send(());
    })
    .map_err(|error| issue("integration", error.to_string()))?;
    refreshed
        .recv_timeout(std::time::Duration::from_secs(3))
        .map_err(|error| issue("integration", error.to_string()))
}

#[tauri::command]
async fn open_finder_service_settings(app: AppHandle, quick_actions: bool) -> Response<()> {
    #[cfg(target_os = "macos")]
    {
        tauri::async_runtime::spawn_blocking(move || {
            let desktop = app.state::<Desktop>();
            {
                let _guard = desktop.integration_lock.lock().unwrap();
                let (config, home) = integration_dirs(&app)?;
                shell_integration::refresh(&config, &home)
                    .map_err(|error| issue("integration", error.to_string()))?;
            }
            // Refresh the service catalogue before the settings pane queries it.
            let _ = refresh_macos_services(&app);
            let destination = if quick_actions {
                // Finder uses this destination for Quick Actions > Customize.
                "x-apple.systempreferences:com.apple.ExtensionsPreferences?extensionPointIdentifier=com.apple.finder-quick-actions"
            } else {
                "x-apple.systempreferences:com.apple.Keyboard-Settings.extension"
            };
            let open = |args: &[&str]| {
                std::process::Command::new("/usr/bin/open")
                    .args(args)
                    .output()
                    .is_ok_and(|output| output.status.success())
            };
            if open(&[destination]) || open(&["-b", "com.apple.systempreferences"]) {
                Ok(())
            } else {
                Err(issue("integration", "无法打开系统设置。可按上面的路径手动进入。"))
            }
        })
        .await
        .map_err(|error| issue("integration", error.to_string()))?
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, quick_actions);
        Err(issue("integration", "此操作仅适用于 macOS。"))
    }
}

#[tauri::command]
async fn open_menu_certificate() -> Response<()> {
    #[cfg(windows)]
    {
        tauri::async_runtime::spawn_blocking(shell_integration::open_menu_certificate)
            .await
            .map_err(|err| issue("integration", err.to_string()))?
            .map_err(|err| issue("integration", err.to_string()))
    }
    #[cfg(not(windows))]
    Err(issue("integration", "此操作仅适用于 Windows。"))
}

#[tauri::command]
fn open_archive_defaults() -> Response<()> {
    #[cfg(windows)]
    {
        use windows::{
            Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
            core::w,
        };
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                w!("ms-settings:defaultapps?registeredAppUser=UniZip"),
                None,
                None,
                SW_SHOWNORMAL,
            )
        };
        if result.0 as isize <= 32 {
            return Err(issue("integration", "无法打开 Windows 默认应用设置。"));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    Err(issue("integration", "此操作仅适用于 Windows。"))
}

#[tauri::command]
async fn show_menu_package_properties() -> Response<()> {
    #[cfg(windows)]
    {
        use windows::{
            Win32::{
                System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
                UI::Shell::{SHOP_FILEPATH, SHObjectProperties},
            },
            core::HSTRING,
        };
        // Shell property sheets need an STA. Runtime workers may already be MTA.
        tauri::async_runtime::spawn_blocking(|| {
            std::thread::spawn(|| {
                let file = std::env::current_exe()
                    .map_err(|err| issue("integration", err.to_string()))?
                    .with_file_name("UniZip.Explorer.msix");
                if !file.is_file() {
                    return Err(issue("integration", "安装目录中缺少菜单扩展文件。"));
                }
                unsafe {
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED)
                        .ok()
                        .map_err(|err| issue("integration", err.to_string()))?;
                    let shown = SHObjectProperties(
                        None,
                        SHOP_FILEPATH,
                        &HSTRING::from(file.as_os_str()),
                        None,
                    );
                    CoUninitialize();
                    if !shown.as_bool() {
                        return Err(issue("integration", "无法打开菜单扩展的文件属性。"));
                    }
                }
                Ok(())
            })
            .join()
            .map_err(|_| issue("integration", "文件属性窗口意外关闭。"))?
        })
        .await
        .map_err(|err| issue("integration", err.to_string()))?
    }
    #[cfg(not(windows))]
    Err(issue("integration", "此操作仅适用于 Windows。"))
}

pub fn run() {
    let app = tauri::Builder::default()
        .manage(Desktop::default())
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            let incoming = external_args(
                args.into_iter().skip(1).map(OsString::from),
                Path::new(&cwd),
            );
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                if let Err(error) = receive_args(&handle, incoming) {
                    eprintln!("无法打开 UniZip 窗口：{error}");
                }
            });
        }))
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            #[cfg(target_os = "macos")]
            finder_drag::begin_archive_drag,
            #[cfg(windows)]
            explorer_drag::begin_archive_drag,
            choose,
            decoder_isolation,
            export_batch_report,
            export_archive_report,
            perform,
            close_nested,
            cancel,
            take_external,
            take_create_sources,
            #[cfg(target_os = "macos")]
            create_progress::set_create_progress,
            close_create_window,
            set_create_window_compact,
            open_created_archive,
            queue_dropped_archives,
            reveal_output,
            vault_list,
            vault_add,
            vault_remove,
            set_appearance,
            set_interface_language,
            integration_status,
            set_integration,
            show_menu_package_properties,
            open_archive_defaults,
            open_menu_certificate,
            open_finder_service_settings,
        ])
        .setup(|app| {
            if let Ok(cache) = app.path().app_cache_dir() {
                tauri::async_runtime::spawn_blocking(move || open_entry::prune(&cache));
            }
            #[cfg(target_os = "macos")]
            {
                app.set_menu(desktop_menu(app.handle())?)?;
            }
            let incoming = external_args(std::env::args_os().skip(1), Path::new("."));
            receive_args(app.handle(), incoming)?;
            Ok(())
        })
        .on_menu_event(|app, event| {
            if let Some(command) = event.id().as_ref().strip_prefix("unizip:") {
                let _ = app.emit_to("main", "unizip-command", command);
            }
        })
        .on_window_event(|window, event| {
            #[cfg(target_os = "macos")]
            if window.label() == QUICK_CREATE && matches!(event, WindowEvent::Destroyed) {
                create_progress::clear();
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == QUICK_CREATE {
                    api.prevent_close();
                    let _ = window.emit_to(QUICK_CREATE, "unizip-close-create", ());
                } else if cancel_for_exit(window.app_handle(), Some(window.label())) {
                    api.prevent_close();
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("无法启动 UniZip");
    app.run(|app, event| {
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Opened { urls } = &event {
            let incoming = IncomingFiles {
                paths: urls
                    .iter()
                    .filter_map(|url| url.to_file_path().ok())
                    .collect(),
                ..IncomingFiles::default()
            };
            if !incoming.paths.is_empty() {
                let _ = receive_args(app, incoming);
            }
        }
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen {
            has_visible_windows: false,
            ..
        } = &event
        {
            let _ = receive_args(app, IncomingFiles::default());
        }
        if matches!(event, tauri::RunEvent::Exit) {
            app.state::<Desktop>().nested.lock().unwrap().clear();
        }
        if let tauri::RunEvent::ExitRequested { api, .. } = event
            && cancel_for_exit(app, None)
        {
            api.prevent_exit();
        }
    });
}

fn cancel_for_exit(app: &AppHandle, label: Option<&str>) -> bool {
    let state = app.state::<Desktop>();
    if let Some(job) = state
        .active
        .lock()
        .unwrap()
        .as_mut()
        .filter(|job| label.is_none_or(|label| job.window == label))
    {
        if label.is_some() {
            job.close_window = true;
        } else {
            state.closing.store(true, Ordering::Release);
        }
        job.cancellation.cancel();
        true
    } else {
        false
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    #[test]
    fn create_selection_preserves_mixed_sources_in_one_request() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("资料")).unwrap();
        for name in ["notes 1.txt", "demo.zip"] {
            std::fs::write(root.path().join(name), []).unwrap();
        }
        let incoming = external_args(
            [
                "--create-from-selection",
                "notes 1.txt",
                "资料",
                "demo.zip",
                "notes 1.txt",
                "missing",
            ]
            .map(OsString::from),
            root.path(),
        );
        assert_eq!(
            incoming.folders,
            ["notes 1.txt", "资料", "demo.zip"].map(|p| root.path().join(p))
        );
        assert!(incoming.paths.is_empty() && incoming.extractions.is_empty() && !incoming.queue);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod finder_tests {
    use super::*;

    #[test]
    fn finder_arguments_distinguish_creation_opening_and_extraction() {
        let root = tempfile::tempdir().unwrap();
        let folder = "资料 & work";
        let archive = "归档 .$zip";
        fs::create_dir(root.path().join(folder)).unwrap();
        fs::write(root.path().join(archive), b"archive").unwrap();

        let create = external_args(
            ["--create-from-folders", folder, archive, folder, "missing"].map(OsString::from),
            root.path(),
        );
        assert_eq!(create.folders, [root.path().join(folder)]);
        assert!(create.paths.is_empty());
        assert!(!create.queue);

        let open = external_args(["--open-archive", archive].map(OsString::from), root.path());
        assert_eq!(open.open_archive, Some(root.path().join(archive)));
        assert!(open.paths.is_empty() && open.folders.is_empty() && !open.queue);

        for flag in ["--extract-to", "--enqueue-extract"] {
            let extract = external_args(
                [flag, archive, folder, "missing"].map(OsString::from),
                root.path(),
            );
            assert!(extract.paths.is_empty() && !extract.queue);
            assert_eq!(extract.extractions.len(), 1);
            assert_eq!(extract.extractions[0].paths, [root.path().join(archive)]);
        }
    }
}
