use super::{QUICK_CREATE, WebviewWindow};
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSProgressIndicator, NSProgressIndicatorStyle, NSView};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use serde::Deserialize;
use std::cell::RefCell;

thread_local! {
    static INDICATOR: RefCell<Option<Retained<NSProgressIndicator>>> = const { RefCell::new(None) };
}

#[derive(Deserialize)]
pub(super) struct ProgressFrame {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    viewport_height: f64,
}

pub(super) fn clear() {
    INDICATOR.with_borrow_mut(|slot| {
        if let Some(bar) = slot.take() {
            unsafe { bar.stopAnimation(None) };
            bar.removeFromSuperview();
        }
    });
}

#[tauri::command]
pub(super) async fn set_create_progress(
    window: WebviewWindow,
    frame: Option<ProgressFrame>,
    fraction: Option<f64>,
) -> bool {
    if window.label() != QUICK_CREATE {
        return false;
    }
    let (sender, mut result) = tauri::async_runtime::channel(1);
    if window
        .with_webview(move |webview| {
            let shown = if let Some(frame) = frame {
                // with_webview runs on the window thread and provides a live WKWebView (an NSView).
                let view = unsafe { &*webview.inner().cast::<NSView>() };
                show(view, frame, fraction)
            } else {
                clear();
                false
            };
            let _ = sender.try_send(shown);
        })
        .is_err()
    {
        return false;
    }
    result.recv().await.unwrap_or(false)
}

fn show(view: &NSView, frame: ProgressFrame, fraction: Option<f64>) -> bool {
    let bounds = view.bounds().size;
    if !(frame.x >= 0.0
        && frame.y >= 0.0
        && frame.width > 0.0
        && frame.height > 0.0
        && frame.x + frame.width <= bounds.width + 1.0
        && frame.viewport_height > 0.0
        && frame.y + frame.height <= frame.viewport_height + 1.0
        && frame.viewport_height <= bounds.height + 1.0)
    {
        clear();
        return false;
    }
    let top = frame.y + (bounds.height - frame.viewport_height).max(0.0);
    let origin_y = if view.isFlipped() {
        top
    } else {
        bounds.height - top - frame.height
    };
    let rectangle = NSRect::new(
        NSPoint::new(frame.x, origin_y),
        NSSize::new(frame.width, frame.height),
    );
    let Some(main) = MainThreadMarker::new() else {
        return false;
    };
    INDICATOR.with_borrow_mut(|slot| {
        let indeterminate = fraction.is_none();
        // AppKit can keep animating the old style when an existing view changes mode.
        if slot
            .as_ref()
            .is_some_and(|bar| bar.isIndeterminate() != indeterminate)
            && let Some(bar) = slot.take()
        {
            unsafe { bar.stopAnimation(None) };
            bar.removeFromSuperview();
        }
        let bar = slot.get_or_insert_with(|| {
            let bar = NSProgressIndicator::initWithFrame(main.alloc(), rectangle);
            bar.setStyle(NSProgressIndicatorStyle::Bar);
            bar.setIndeterminate(indeterminate);
            bar.setMinValue(0.0);
            bar.setMaxValue(100.0);
            bar.setDisplayedWhenStopped(true);
            view.addSubview(&bar);
            if indeterminate {
                unsafe { bar.startAnimation(None) };
            }
            bar
        });
        bar.setFrame(rectangle);
        if let Some(value) = fraction {
            bar.setDoubleValue(value.clamp(0.0, 1.0) * 100.0);
        }
    });
    true
}
