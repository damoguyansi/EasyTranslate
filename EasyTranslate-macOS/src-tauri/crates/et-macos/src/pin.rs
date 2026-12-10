//! 原生钉图（最小实现）：AppKit 自建窗口 + 系统 NSImageView。

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{define_class, msg_send, sel, AllocAnyThread, DefinedClass, MainThreadMarker};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSBitmapImageRep, NSFloatingWindowLevel, NSImage,
    NSImageScaling, NSImageView, NSMenu, NSMenuItem, NSSavePanel, NSScreen, NSWindow,
    NSWindowStyleMask,
};
use objc2_core_foundation::CFData;
use objc2_foundation::{NSData, NSPoint, NSRect, NSSize, NSString};
use objc2_image_io::CGImageSource;

struct PinIvars {
    base_width: f64,
    base_height: f64,
    zoom: Cell<f64>,
    png: Vec<u8>,
}

define_class!(
    #[unsafe(super(NSImageView))]
    #[name = "ETPinContentView"]
    #[ivars = PinIvars]
    struct PinView;

    impl PinView {
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &objc2_app_kit::NSEvent) {
            if event.clickCount() == 2 {
                if let Some(window) = self.window() {
                    window.orderOut(None);
                }
                return;
            }
            if let Some(window) = self.window() {
                window.performWindowDragWithEvent(event);
            }
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &objc2_app_kit::NSEvent) {
            let Some(mtm) = MainThreadMarker::new() else { return };
            let menu = NSMenu::new(mtm);
            let target: &AnyObject = unsafe { &*(self as *const Self as *const AnyObject) };
            let add = |title: &str, action: Sel, key: &str| {
                let item = unsafe {
                    menu.addItemWithTitle_action_keyEquivalent(
                        &NSString::from_str(title),
                        Some(action),
                        &NSString::from_str(key),
                    )
                };
                unsafe { item.setTarget(Some(target)) };
            };
            add("复制", sel!(copyPin:), "c");
            add("保存…", sel!(savePin:), "s");
            add("原始大小", sel!(resetSize:), "");
            let separator = NSMenuItem::separatorItem(mtm);
            menu.addItem(&separator);
            add("关闭", sel!(closePin:), "");
            add("关闭全部", sel!(closeAllPins:), "");
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            menu.popUpMenuPositioningItem_atLocation_inView(None, point, Some(self));
        }

        #[unsafe(method(copyPin:))]
        fn copy_pin(&self, _sender: &AnyObject) {
            crate::pasteboard::write_png(&self.ivars().png);
        }

        #[unsafe(method(savePin:))]
        fn save_pin(&self, _sender: &AnyObject) {
            let Some(mtm) = MainThreadMarker::new() else { return };
            let panel = NSSavePanel::savePanel(mtm);
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_secs())
                .unwrap_or(0);
            panel.setNameFieldStringValue(&NSString::from_str(&format!("钉图-{stamp}.png")));
            let app = NSApplication::sharedApplication(mtm);
            if app.runModalForWindow(&panel) == 1 {
                if let Some(url) = panel.URL() {
                    if let Some(path) = url.path() {
                        let _ = std::fs::write(path.to_string(), &self.ivars().png);
                    }
                }
            }
        }

        #[unsafe(method(resetSize:))]
        fn reset_size(&self, _sender: &AnyObject) {
            let ivars = self.ivars();
            let (width, height) = (ivars.base_width, ivars.base_height);
            let Some(window) = self.window() else { return };
            let frame = window.frame();
            let top = frame.origin.y + frame.size.height;
            window.setFrame_display(
                NSRect::new(NSPoint::new(frame.origin.x, top - height), NSSize::new(width, height)),
                true,
            );
        }

        #[unsafe(method(closePin:))]
        fn close_pin(&self, _sender: &AnyObject) {
            if let Some(window) = self.window() {
                window.orderOut(None);
            }
        }

        #[unsafe(method(closeAllPins:))]
        fn close_all_pins(&self, _sender: &AnyObject) {
            close_all();
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &objc2_app_kit::NSEvent) {
            let delta = event.scrollingDeltaY();
            if delta == 0.0 {
                return;
            }
            let factor = if delta > 0.0 { 1.08 } else { 1.0 / 1.08 };
            let ivars = self.ivars();
            let zoom = (ivars.zoom.get() * factor).clamp(0.2, 4.0);
            ivars.zoom.set(zoom);
            let (base_width, base_height) = (ivars.base_width, ivars.base_height);
            let Some(window) = self.window() else { return };
            let frame = window.frame();
            let top = frame.origin.y + frame.size.height;
            let size = NSSize::new(base_width * zoom, base_height * zoom);
            window.setFrame_display(
                NSRect::new(NSPoint::new(frame.origin.x, top - size.height), size),
                true,
            );
        }
    }
);

thread_local! {
    static WINDOWS: RefCell<Vec<Retained<NSWindow>>> = const { RefCell::new(Vec::new()) };
}

pub fn show(png: &[u8], x: f64, y: f64) -> Result<usize, String> {
    let mtm = MainThreadMarker::new().ok_or_else(|| "需在主线程".to_string())?;
    let screen_height = NSScreen::mainScreen(mtm)
        .map(|screen| screen.frame().size.height)
        .unwrap_or(1080.0);
    let data = CFData::from_bytes(png);
    let source =
        unsafe { CGImageSource::with_data(&data, None) }.ok_or_else(|| "解码失败".to_string())?;
    let cg_image =
        unsafe { source.image_at_index(0, None) }.ok_or_else(|| "解码失败".to_string())?;

    let size = NSSize::new(
        objc2_core_graphics::CGImage::width(Some(&cg_image)) as f64,
        objc2_core_graphics::CGImage::height(Some(&cg_image)) as f64,
    );
    // 优先用 NSBitmapImageRep（与 AppKit 原生位图路径一致）
    let bitmap_image =
        NSBitmapImageRep::initWithData(NSBitmapImageRep::alloc(), &NSData::with_bytes(png)).map(
            |rep| {
                let image = NSImage::initWithSize(NSImage::alloc(), NSSize::new(1.0, 1.0));
                image.addRepresentation(&rep);
                image.setSize(size);
                image
            },
        );
    let image = bitmap_image
        .unwrap_or_else(|| NSImage::initWithCGImage_size(NSImage::alloc(), &cg_image, size));
    let rect = NSRect::new(NSPoint::new(x, screen_height - y - size.height), size);
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            mtm.alloc::<NSWindow>(),
            rect,
            NSWindowStyleMask::Borderless,
            NSBackingStoreType(2),
            false,
        )
    };
    window.setLevel(NSFloatingWindowLevel);
    window.setOpaque(true);

    let view: Retained<PinView> = {
        let this = mtm.alloc::<PinView>().set_ivars(PinIvars {
            base_width: size.width,
            base_height: size.height,
            zoom: Cell::new(1.0),
            png: png.to_vec(),
        });
        unsafe { msg_send![super(this), initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), size)] }
    };
    view.setImage(Some(&image));
    view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
    window.setContentView(Some(&view));
    window.makeFirstResponder(Some(&view));
    window.orderFrontRegardless();

    WINDOWS.with(|windows| {
        let mut windows = windows.borrow_mut();
        windows.push(window);
        Ok(windows.len())
    })
}

/// 关闭全部钉图。
pub fn close_all() -> usize {
    WINDOWS.with(|windows| {
        let mut windows = windows.borrow_mut();
        for window in windows.iter() {
            window.orderOut(None);
        }
        let count = windows.len();
        windows.clear();
        count
    })
}
