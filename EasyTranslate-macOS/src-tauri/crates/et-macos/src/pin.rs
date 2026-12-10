//! 原生钉图（最小实现）：AppKit 自建窗口 + 系统 NSImageView。

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass, MainThreadMarker};
use objc2_app_kit::{
    NSBackingStoreType, NSBitmapImageRep, NSFloatingWindowLevel, NSImage, NSImageScaling,
    NSImageView, NSScreen, NSWindow, NSWindowStyleMask,
};
use objc2_core_foundation::CFData;
use objc2_foundation::{NSData, NSPoint, NSRect, NSSize};
use objc2_image_io::CGImageSource;

struct PinIvars {
    base_width: f64,
    base_height: f64,
    zoom: Cell<f64>,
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
