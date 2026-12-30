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
                // 窗口在后台可能仍保持 key 状态，必须按应用激活态判断。
                if !NSApplication::sharedApplication(mtm).isActive() {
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
