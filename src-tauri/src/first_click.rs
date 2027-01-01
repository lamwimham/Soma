//! macOS 首击修复：AppKit 不会在窗口仍在成为 key window 时派发按下事件，先在本地监视器里激活应用并把指针所在窗口设为 key window。
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::runtime::NSObjectProtocol;
use objc2::{sel, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSEvent, NSEventMask, NSWindow};

pub fn install() {
    let handler = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
        let press = unsafe { event.as_ref() };
        if let Some(mtm) = MainThreadMarker::new() {
            if let Some(window) = press.window(mtm) {
                let app = NSApplication::sharedApplication(mtm);
                // 应用可能已被 AppKit 标记为 active，但指针窗口仍在成为 key；两种情况都要先接管。
                if needs_key(app.isActive(), window.isKeyWindow()) {
                    take_key(&window, mtm);
                }
            }
        }
        event.as_ptr()
    });
    let monitor = unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(
            NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown,
            &handler,
        )
    };
    // 监视器与 block 必须存活到进程结束，否则首击修复失效。
    std::mem::forget(handler);
    std::mem::forget(monitor);
}

fn take_key(window: &NSWindow, mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    if !app.isActive() {
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        if app.respondsToSelector(sel!(activate)) {
            app.activate();
        }
    }
    window.makeKeyAndOrderFront(None);
}

/// 首击前需要激活/提升 key window 的判定：应用未激活或窗口尚未成为 key window。
fn needs_key(application_active: bool, window_key: bool) -> bool {
    !application_active || !window_key
}

#[cfg(test)]
mod tests {
    use super::needs_key;

    #[test]
    fn requires_key_when_inactive_or_window_not_key() {
        assert!(needs_key(false, false));
        assert!(needs_key(false, true));
        assert!(needs_key(true, false));
        assert!(!needs_key(true, true));
    }
}
