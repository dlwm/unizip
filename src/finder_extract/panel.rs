use super::{Activity, Cancellation, Result, extract};
use crate::{localization, model::Problem};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::NSObject,
    sel,
};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSApplication, NSApplicationActivationPolicy,
    NSBackingStoreType, NSBezelStyle, NSButton, NSEventMask, NSFloatingWindowLevel,
    NSLineBreakMode, NSPanel, NSProgressIndicator, NSScreen, NSSecureTextField, NSTextField,
    NSView, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize, NSString};
use std::{
    cell::Cell,
    path::PathBuf,
    sync::mpsc::{self, SyncSender, TryRecvError},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const WIDTH: f64 = 352.0;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<bool>]
    struct CancelButton;

    impl CancelButton {
        #[unsafe(method(cancelExtraction:))]
        fn cancel_extraction(&self, _: &NSButton) {
            self.ivars().set(true);
        }
    }
);

fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}

struct Panel {
    window: Retained<NSPanel>,
    filename: Retained<NSTextField>,
    status: Retained<NSTextField>,
    bar: Retained<NSProgressIndicator>,
    button: Retained<NSButton>,
    cancel: Retained<CancelButton>,
}

impl Panel {
    fn new(main: MainThreadMarker) -> Self {
        let window = NSPanel::initWithContentRect_styleMask_backing_defer(
            main.alloc(),
            rect(0.0, 0.0, WIDTH, 119.0),
            NSWindowStyleMask::Titled | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setTitle(&NSString::from_str(localization::text(
            "UniZip · 解压到当前文件夹",
        )));
        window.setFloatingPanel(true);
        window.setLevel(NSFloatingWindowLevel);
        window.setHidesOnDeactivate(false);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        window.setBecomesKeyOnlyIfNeeded(true);
        if let Some(screen) = NSScreen::mainScreen(main) {
            let frame = screen.visibleFrame();
            window.setFrameTopLeftPoint(NSPoint::new(
                frame.origin.x + frame.size.width - WIDTH - 18.0,
                frame.origin.y + frame.size.height - 18.0,
            ));
        } else {
            window.center();
        }

        let filename = NSTextField::labelWithString(
            &NSString::from_str(localization::text("正在读取压缩包…")),
            main,
        );
        filename.setFrame(rect(16.0, 82.0, WIDTH - 32.0, 19.0));
        filename.setMaximumNumberOfLines(1);
        filename.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
        let status =
            NSTextField::labelWithString(&NSString::from_str(localization::text("正在准备")), main);
        status.setFrame(rect(16.0, 55.0, WIDTH - 32.0, 19.0));
        let bar =
            NSProgressIndicator::initWithFrame(main.alloc(), rect(16.0, 36.0, WIDTH - 32.0, 12.0));
        bar.setIndeterminate(true);
        let button = NSButton::initWithFrame(main.alloc(), rect(WIDTH - 90.0, 6.0, 74.0, 26.0));
        button.setTitle(&NSString::from_str(localization::text("取消")));
        button.setBezelStyle(NSBezelStyle::Push);
        let cancel = main.alloc::<CancelButton>().set_ivars(Cell::new(false));
        let cancel: Retained<CancelButton> = unsafe { msg_send![super(cancel), init] };
        // Retain the target alongside the button for the entire panel lifetime.
        unsafe {
            button.setTarget(Some(&cancel));
            button.setAction(Some(sel!(cancelExtraction:)));
        }

        let content = NSView::initWithFrame(main.alloc(), rect(0.0, 0.0, WIDTH, 119.0));
        content.addSubview(&filename);
        content.addSubview(&status);
        content.addSubview(&bar);
        content.addSubview(&button);
        window.setContentView(Some(&content));
        Self {
            window,
            filename,
            status,
            bar,
            button,
            cancel,
        }
    }

    fn show(&self) {
        self.window.orderFrontRegardless();
        unsafe { self.bar.startAnimation(None) };
    }

    fn update(&self, update: Activity) {
        match update {
            Activity::Started { title, .. } | Activity::Title(title) => {
                self.filename.setStringValue(&NSString::from_str(&title));
            }
            Activity::Progress(progress) => {
                self.status
                    .setStringValue(&NSString::from_str(&localization::format(
                        "已处理 {0} 个文件 · {1} MiB",
                        &[
                            ("0", &progress.files.to_string()),
                            ("1", &format!("{:.1}", progress.bytes as f64 / 1_048_576.0)),
                        ],
                    )));
            }
        }
    }
}

enum Event {
    Work(Activity),
    Password {
        name: String,
        retry: bool,
        reply: SyncSender<Option<Zeroizing<String>>>,
    },
    Completed(Result<()>),
}

pub(super) fn run(paths: Vec<PathBuf>) -> Result<()> {
    let main = MainThreadMarker::new().ok_or_else(|| Problem::new("ui", "无法打开解压进度。"))?;
    autoreleasepool(|_| {
        let app = NSApplication::sharedApplication(main);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
        let panel = Panel::new(main);
        let cancellation = Cancellation::default();
        let (send, receive) = mpsc::channel();

        std::thread::scope(|scope| {
            let task = cancellation.clone();
            scope.spawn(move || {
                let result = extract(
                    paths,
                    task,
                    |update| {
                        let _ = send.send(Event::Work(update));
                    },
                    |name, retry| {
                        let (reply, answer) = mpsc::sync_channel(0);
                        send.send(Event::Password {
                            name: name.to_owned(),
                            retry,
                            reply,
                        })
                        .ok()?;
                        answer.recv().ok().flatten()
                    },
                );
                let _ = send.send(Event::Completed(result));
            });
            let started = Instant::now();
            let mut shown = false;
            let result = loop {
                if panel.cancel.ivars().take() {
                    cancellation.cancel();
                    panel.button.setEnabled(false);
                    panel
                        .status
                        .setStringValue(&NSString::from_str(localization::text("正在取消…")));
                }
                let finished = autoreleasepool(|_| {
                    loop {
                        match receive.try_recv() {
                            Ok(Event::Work(update)) if !cancellation.is_cancelled() => {
                                panel.update(update)
                            }
                            Ok(Event::Work(_)) => {}
                            Ok(Event::Password { name, retry, reply }) => {
                                panel.window.orderOut(None);
                                shown = false;
                                let secret = if cancellation.is_cancelled() {
                                    None
                                } else {
                                    prompt(main, &name, retry)
                                };
                                if secret.is_none() {
                                    cancellation.cancel();
                                }
                                let _ = reply.send(secret);
                            }
                            Ok(Event::Completed(result)) => return Some(result),
                            Err(TryRecvError::Empty) => return None,
                            Err(TryRecvError::Disconnected) => {
                                return Some(Err(
                                    Problem::new("worker", "解压进程提前退出。").into()
                                ));
                            }
                        }
                    }
                });
                if let Some(result) = finished {
                    break result;
                }
                if !shown && started.elapsed() >= Duration::from_millis(150) {
                    panel.show();
                    shown = true;
                }
                autoreleasepool(|_| {
                    let until = NSDate::dateWithTimeIntervalSinceNow(0.05);
                    if let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
                        NSEventMask::Any,
                        Some(&until),
                        // AppKit defines this process-wide NSString constant.
                        unsafe { NSDefaultRunLoopMode },
                        true,
                    ) {
                        app.sendEvent(&event);
                    }
                    app.updateWindows();
                });
            };
            panel.window.orderOut(None);
            if let Err(error) = &result {
                let alert = NSAlert::new(main);
                alert.setAlertStyle(NSAlertStyle::Warning);
                alert.setMessageText(&NSString::from_str(localization::text(
                    "部分或全部归档需要检查",
                )));
                alert.setInformativeText(&NSString::from_str(localization::text(&error.message)));
                alert.addButtonWithTitle(&NSString::from_str(localization::text("关闭")));
                alert.window().setLevel(NSFloatingWindowLevel);
                alert.runModal();
            }
            result
        })
    })
}

fn prompt(main: MainThreadMarker, archive: &str, retry: bool) -> Option<Zeroizing<String>> {
    let alert = NSAlert::new(main);
    let heading = if retry {
        "密码有误，请重试"
    } else {
        "此压缩包需要密码"
    };
    alert.setMessageText(&NSString::from_str(localization::text(heading)));
    alert.setInformativeText(&NSString::from_str(archive));
    alert.addButtonWithTitle(&NSString::from_str(localization::text("解压")));
    alert.addButtonWithTitle(&NSString::from_str(localization::text("取消")));
    let field = NSSecureTextField::initWithFrame(main.alloc(), rect(0.0, 0.0, 260.0, 24.0));
    field.setPlaceholderString(Some(&NSString::from_str(localization::text("压缩包密码"))));
    alert.setAccessoryView(Some(&field));
    alert.layout();
    let window = alert.window();
    window.setLevel(NSFloatingWindowLevel);
    window.setInitialFirstResponder(Some(&field));
    let result = (alert.runModal() == NSAlertFirstButtonReturn)
        .then(|| Zeroizing::new(field.stringValue().to_string()));
    field.setStringValue(&NSString::from_str(""));
    result
}
