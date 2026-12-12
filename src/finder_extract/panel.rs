use super::{Activity, Cancellation, PanelEvent, Result, interactive_extract, password};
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
    NSLineBreakMode, NSPanel, NSPopUpButton, NSProgressIndicator, NSScreen, NSSecureTextField,
    NSTextField, NSView, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize, NSString};
use std::{
    cell::Cell,
    path::PathBuf,
    sync::mpsc::{self, TryRecvError},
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
                let result = interactive_extract(paths, task, &send);
                let _ = send.send(PanelEvent::Completed(result));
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
                            Ok(PanelEvent::Work(update)) if !cancellation.is_cancelled() => {
                                panel.update(update)
                            }
                            Ok(PanelEvent::Work(_)) => {}
                            Ok(PanelEvent::Password { name, retry, reply }) => {
                                panel.window.orderOut(None);
                                shown = false;
                                password::answer(&cancellation, reply, || {
                                    password::prompt(&name, retry, |heading, detail, choices| {
                                        prompt(main, heading, detail, choices)
                                    })
                                });
                            }
                            Ok(PanelEvent::Completed(result)) => return Some(result),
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

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Retained<NSSecureTextField>]
    struct PasswordSource;

    impl PasswordSource {
        #[unsafe(method(changePasswordSource:))]
        fn change_password_source(&self, source: &NSPopUpButton) {
            let manual = source.indexOfSelectedItem() == 0;
            self.ivars().setEnabled(manual);
            if !manual {
                self.ivars().setStringValue(&NSString::from_str(""));
            }
        }
    }
);

fn prompt(
    main: MainThreadMarker,
    heading: &str,
    detail: &str,
    choices: &[String],
) -> Option<(usize, Zeroizing<String>)> {
    let alert = NSAlert::new(main);
    alert.setMessageText(&NSString::from_str(heading));
    alert.setInformativeText(&NSString::from_str(detail));
    alert.addButtonWithTitle(&NSString::from_str(localization::text("解压")));
    alert.addButtonWithTitle(&NSString::from_str(localization::text("取消")));
    let field = NSSecureTextField::initWithFrame(main.alloc(), rect(0.0, 0.0, 320.0, 24.0));
    field.setPlaceholderString(Some(&NSString::from_str(localization::text("压缩包密码"))));

    let content = NSView::initWithFrame(main.alloc(), rect(0.0, 0.0, 320.0, 60.0));
    let popup =
        NSPopUpButton::initWithFrame_pullsDown(main.alloc(), rect(0.0, 30.0, 320.0, 26.0), false);
    for choice in choices {
        popup.addItemWithTitle(&NSString::from_str(choice));
    }
    popup.selectItemAtIndex(0);
    popup.setEnabled(choices.len() > 1);
    let target = main.alloc::<PasswordSource>().set_ivars(field.clone());
    let target: Retained<PasswordSource> = unsafe { msg_send![super(target), init] };
    unsafe {
        popup.setTarget(Some(&target));
        popup.setAction(Some(sel!(changePasswordSource:)));
    }
    content.addSubview(&popup);
    content.addSubview(&field);
    alert.setAccessoryView(Some(&content));
    alert.layout();
    let window = alert.window();
    window.setLevel(NSFloatingWindowLevel);
    window.setInitialFirstResponder(Some(&field));
    let result = if alert.runModal() == NSAlertFirstButtonReturn {
        usize::try_from(popup.indexOfSelectedItem())
            .ok()
            .map(|index| (index, Zeroizing::new(field.stringValue().to_string())))
    } else {
        None
    };
    field.setStringValue(&NSString::from_str(""));
    result
}
