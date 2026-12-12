use super::{
    Activity, Cancellation, PanelEvent, PathBuf, Result, interactive_extract, password, visible,
};

#[path = "password_dialog.rs"]
mod password_dialog;
use crate::{
    localization,
    model::{Problem, Progress},
    windows_taskbar,
};
use std::{
    cell::{Cell, RefCell},
    sync::mpsc,
    time::Instant,
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, S_FALSE, S_OK, WPARAM},
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::{Controls::*, WindowsAndMessaging::*},
    },
    core::{HRESULT, HSTRING, PCWSTR, w},
};

fn size(bytes: u64) -> String {
    for (unit, scale) in [("GiB", 1u64 << 30), ("MiB", 1 << 20), ("KiB", 1 << 10)] {
        if bytes >= scale {
            return format!("{:.1} {unit}", bytes as f64 / scale as f64);
        }
    }
    format!("{bytes} B")
}

fn duration(seconds: u64) -> String {
    match seconds {
        0..=59 => localization::format("约 {0} 秒", &[("0", &seconds.max(1).to_string())]),
        60..=3599 => {
            localization::format("约 {0} 分钟", &[("0", &seconds.div_ceil(60).to_string())])
        }
        _ => localization::format(
            "约 {0} 小时 {1} 分钟",
            &[
                ("0", &(seconds / 3600).to_string()),
                ("1", &(seconds % 3600 / 60).to_string()),
            ],
        ),
    }
}

fn compact_label(text: &str, limit: usize) -> String {
    let safe = visible(text, 32768);
    let count = safe.chars().count();
    if count <= limit {
        return safe;
    }
    let tail = (limit - 1) / 2;
    let head = safe.chars().take(limit - tail - 1).collect::<String>();
    let end = safe.chars().skip(count - tail).collect::<String>();
    format!("{head}…{end}")
}

struct Display {
    archive: String,
    source: String,
    destination: String,
    progress: Option<Progress>,
    sample: Instant,
    sample_bytes: u64,
    speed: Option<f64>,
    marquee: Option<bool>,
    last_content: String,
    last_details: String,
    last_title: String,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            archive: localization::text("正在读取压缩包…").into(),
            source: String::new(),
            destination: String::new(),
            progress: None,
            sample: Instant::now(),
            sample_bytes: 0,
            speed: None,
            marquee: None,
            last_content: String::new(),
            last_details: String::new(),
            last_title: String::new(),
        }
    }
}

impl Display {
    fn update(&mut self, event: Activity) {
        match event {
            Activity::Started {
                source,
                title,
                destination,
            } => {
                *self = Self::default();
                self.archive = title;
                self.source = visible(&source.to_string_lossy(), 32768);
                self.destination = visible(&destination.to_string_lossy(), 32768);
            }
            Activity::Title(title) => self.archive = title,
            Activity::Progress(progress) => self.progress = Some(progress),
        }
    }

    fn draw(&mut self, window: HWND) {
        let mut percent = None;
        let mut summary = localization::text("正在读取归档目录…").to_owned();
        let mut current = String::new();
        let mut eta = None;
        let mut finalizing = false;
        if let Some(progress) = &self.progress {
            let elapsed = self.sample.elapsed().as_secs_f64();
            if elapsed >= 1.0 {
                let rate = progress.bytes.saturating_sub(self.sample_bytes) as f64 / elapsed;
                self.speed = Some(self.speed.map_or(rate, |previous| (previous + rate) / 2.0));
                self.sample = Instant::now();
                self.sample_bytes = progress.bytes;
            }
            let remaining_items = progress.total_items.map(|total| {
                localization::format(
                    "剩余 {0} 项",
                    &[("0", &total.saturating_sub(progress.files).to_string())],
                )
            });
            if let Some(total) = progress.total_bytes {
                let left = total.saturating_sub(progress.bytes);
                let remaining = remaining_items.map_or_else(
                    || localization::format("剩余 {0}", &[("0", &size(left))]),
                    |items| format!("{items} ({})", size(left)),
                );
                let overall = progress.total_items.map_or_else(
                    || size(total),
                    |items| {
                        localization::format(
                            "{items} 项（{0}）",
                            &[("items", &items.to_string()), ("0", &size(total))],
                        )
                    },
                );
                summary = localization::format(
                    "{remaining}   ·   共 {overall}",
                    &[("remaining", &remaining), ("overall", &overall)],
                );
                percent = if total > 0 {
                    Some((progress.bytes.min(total) * 100 / total) as usize)
                } else {
                    progress
                        .total_items
                        .filter(|n| *n > 0)
                        .map(|n| 100 * progress.files.min(n) / n)
                };
                if left == 0
                    && progress
                        .total_items
                        .is_none_or(|total| progress.files >= total)
                {
                    finalizing = true;
                    current = localization::text("正在整理文件…").into();
                } else if let Some(rate) = self.speed.filter(|r| *r >= 1.0) {
                    eta = Some(duration((left as f64 / rate).ceil() as u64));
                }
            } else {
                summary = localization::format(
                    "已解压 {0}  ·  已完成 {1} 个文件",
                    &[
                        ("0", &size(progress.bytes)),
                        ("1", &progress.files.to_string()),
                    ],
                );
                if let Some(remaining) = remaining_items {
                    summary.push_str(&format!("  ·  {remaining}"));
                }
            }
            if !progress.path.is_empty() && current.is_empty() {
                let filename = progress
                    .path
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(&progress.path);
                current =
                    localization::format("当前文件　{0}", &[("0", &compact_label(filename, 36))]);
            }
        }
        let title = percent.map_or_else(
            || localization::text("正在解压").to_owned(),
            |percent| {
                localization::format(
                    "正在解压   {percent}%",
                    &[("percent", &percent.to_string())],
                )
            },
        );
        let speed = self.speed.map_or_else(
            || localization::text("正在测量速度").to_owned(),
            |rate| localization::format("{0}/秒", &[("0", &size(rate as u64))]),
        );
        let time = match (&self.progress, eta) {
            (_, Some(time)) => localization::format("还需{time}", &[("time", &time)]),
            (Some(progress), _) if progress.total_bytes.is_some() => {
                localization::text("正在估算剩余时间").into()
            }
            (Some(_), _) => localization::text("剩余时间未知").into(),
            _ => String::new(),
        };
        let mut content = format!("{}\n\n{summary}", compact_label(&self.archive, 44));
        if self.progress.is_some() && !finalizing {
            content.push_str(&format!("\n{speed}  ·  {time}"));
        }
        if !current.is_empty() {
            content.push_str(&format!("\n\n{current}"));
        }
        let details = if self.source.is_empty() {
            localization::text("正在读取路径…").to_owned()
        } else {
            localization::format(
                "来源\n{0}\n\n目标文件夹（同名时自动编号）\n{1}",
                &[("0", &self.source), ("1", &self.destination)],
            )
        };
        update_text(window, TDE_MAIN_INSTRUCTION, &mut self.last_title, title);
        update_text(window, TDE_CONTENT, &mut self.last_content, content);
        update_text(
            window,
            TDE_EXPANDED_INFORMATION,
            &mut self.last_details,
            details,
        );
        let marquee = percent.is_none();
        if self.marquee != Some(marquee) {
            message(
                window,
                TDM_SET_MARQUEE_PROGRESS_BAR,
                usize::from(marquee),
                0,
            );
            message(
                window,
                TDM_SET_PROGRESS_BAR_MARQUEE,
                usize::from(marquee),
                0,
            );
            self.marquee = Some(marquee);
        }
        if let Some(n) = percent {
            message(window, TDM_SET_PROGRESS_BAR_POS, n, 0);
        }
    }
}

fn message(window: HWND, msg: TASKDIALOG_MESSAGES, value: usize, data: isize) {
    unsafe {
        SendMessageW(
            window,
            msg.0 as u32,
            Some(WPARAM(value)),
            Some(LPARAM(data)),
        )
    };
}

fn update_text(window: HWND, element: TASKDIALOG_ELEMENTS, last: &mut String, value: String) {
    if value != *last {
        let wide = HSTRING::from(&value);
        message(
            window,
            TDM_SET_ELEMENT_TEXT,
            element.0 as usize,
            wide.as_ptr() as isize,
        );
        *last = value;
    }
}

struct Dialog {
    events: mpsc::Receiver<PanelEvent>,
    cancellation: Cancellation,
    display: RefCell<Display>,
    finished: Cell<bool>,
    prompting: Cell<bool>,
}

unsafe extern "system" fn callback(
    window: HWND,
    notice: TASKDIALOG_NOTIFICATIONS,
    button: WPARAM,
    _: LPARAM,
    context: isize,
) -> HRESULT {
    // TaskDialogIndirect delivers callbacks on its calling thread while Dialog is alive.
    let dialog = unsafe { &*(context as *const Dialog) };
    if notice == TDN_DIALOG_CONSTRUCTED {
        windows_taskbar::set_window_icons(window);
    }
    if notice == TDN_BUTTON_CLICKED && button.0 == IDCANCEL.0 as usize && !dialog.finished.get() {
        dialog.cancellation.cancel();
        message(
            window,
            TDM_SET_ELEMENT_TEXT,
            TDE_MAIN_INSTRUCTION.0 as usize,
            HSTRING::from(localization::text("正在取消…")).as_ptr() as isize,
        );
        return S_FALSE;
    }
    if notice == TDN_TIMER
        && !dialog.finished.get()
        && !dialog.prompting.get()
        && let Ok(mut view) = dialog.display.try_borrow_mut()
    {
        loop {
            match dialog.events.try_recv() {
                Ok(PanelEvent::Work(event)) => view.update(event),
                Ok(PanelEvent::Password { name, retry, reply }) => {
                    dialog.prompting.set(true);
                    password::answer(&dialog.cancellation, reply, || {
                        password::prompt(&name, retry, |heading, detail, choices| {
                            password_dialog::prompt(window, heading, detail, choices)
                        })
                    });
                    dialog.prompting.set(false);
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    dialog.finished.set(true);
                    unsafe {
                        let _ = PostMessageW(
                            Some(window),
                            TDM_CLICK_BUTTON.0 as u32,
                            WPARAM(IDCANCEL.0 as usize),
                            LPARAM(0),
                        );
                    }
                    return S_OK;
                }
            }
        }
        if !dialog.cancellation.is_cancelled() {
            view.draw(window);
        }
    }
    S_OK
}

pub(super) fn run(paths: Vec<PathBuf>) -> Result<()> {
    let cancellation = Cancellation::default();
    let worker_cancel = cancellation.clone();
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || interactive_extract(paths, worker_cancel, &tx));
    let dialog = Dialog {
        events: rx,
        cancellation,
        display: RefCell::default(),
        finished: Cell::new(false),
        prompting: Cell::new(false),
    };
    let window_title = HSTRING::from(localization::text("UniZip · 解压到当前文件夹"));
    let instruction = HSTRING::from(localization::text("正在解压"));
    let initial_content = HSTRING::from(localization::text("正在准备文件…"));
    let details = HSTRING::from(localization::text("正在读取归档信息…"));
    let hide_paths = HSTRING::from(localization::text("隐藏路径"));
    let show_paths = HSTRING::from(localization::text("查看路径"));
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_SHOW_PROGRESS_BAR
            | TDF_CALLBACK_TIMER
            | TDF_ALLOW_DIALOG_CANCELLATION
            | TDF_CAN_BE_MINIMIZED
            | TDF_EXPAND_FOOTER_AREA
            | if localization::shell_language() == "ar" {
                TDF_RTL_LAYOUT
            } else {
                TASKDIALOG_FLAGS::default()
            },
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        pszWindowTitle: PCWSTR(window_title.as_ptr()),
        pszMainInstruction: PCWSTR(instruction.as_ptr()),
        pszContent: PCWSTR(initial_content.as_ptr()),
        pszExpandedInformation: PCWSTR(details.as_ptr()),
        pszExpandedControlText: PCWSTR(hide_paths.as_ptr()),
        pszCollapsedControlText: PCWSTR(show_paths.as_ptr()),
        pfCallback: Some(callback),
        lpCallbackData: (&raw const dialog) as isize,
        cxWidth: 260,
        ..Default::default()
    };
    let shown = unsafe {
        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = TaskDialogIndirect(&config, None, None, None);
        if initialized {
            CoUninitialize();
        }
        result
    };
    if shown.is_err() {
        dialog.cancellation.cancel();
    }
    drop(dialog.events);
    let result = worker
        .join()
        .unwrap_or_else(|_| Err(Problem::new("worker", "解压进程提前退出。").into()))
        .and_then(|()| shown.map_err(|_| Problem::new("ui", "无法打开解压进度窗口。").into()));
    if let Err(error) = &result {
        let text = localization::text(&error.message);
        unsafe {
            MessageBoxW(
                None,
                &HSTRING::from(text),
                w!("UniZip"),
                MB_OK | MB_ICONWARNING,
            );
        }
    }
    result
}
