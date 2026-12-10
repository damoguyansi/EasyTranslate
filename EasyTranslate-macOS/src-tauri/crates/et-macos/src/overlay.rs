//! 原生截图覆盖层（骨架）：全屏 AppKit 窗口、选区、复制/取消。
//!
//! 目前只实现选区与复制，标注工具条/放大镜后续增量补齐。

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass, MainThreadMarker};
use objc2_app_kit::{
    NSBackingStoreType, NSBitmapImageRep, NSColor, NSCompositingOperation, NSEvent, NSImage,
    NSScreen, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::CFData;
use objc2_foundation::{NSPoint, NSRect, NSSize};
use objc2_image_io::CGImageSource;

type CopyHandler = Box<dyn Fn(f64, f64, f64, f64)>;
type CancelHandler = Box<dyn Fn()>;

thread_local! {
    static COPY_HANDLER: RefCell<Option<CopyHandler>> = const { RefCell::new(None) };
    static CANCEL_HANDLER: RefCell<Option<CancelHandler>> = const { RefCell::new(None) };
    static OVERLAY_WINDOWS: RefCell<Vec<Retained<NSWindow>>> = const { RefCell::new(Vec::new()) };
}

struct OverlayIvars {
    image: Retained<NSImage>,
    selection: Cell<NSRect>,
    dragging: Cell<bool>,
    origin: Cell<NSPoint>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[name = "ETNativeOverlayView"]
    #[ivars = OverlayIvars]
    struct OverlayView;

    impl OverlayView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            false
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let point = event.locationInWindow();
            self.ivars().origin.set(point);
            self.ivars().dragging.set(true);
            self.ivars().selection.set(NSRect::new(point, NSSize::new(0.0, 0.0)));
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            if !self.ivars().dragging.get() {
                return;
            }
            let current = event.locationInWindow();
            let origin = self.ivars().origin.get();
            let rect = NSRect::new(
                NSPoint::new(origin.x.min(current.x), origin.y.min(current.y)),
                NSSize::new((current.x - origin.x).abs(), (current.y - origin.y).abs()),
            );
            self.ivars().selection.set(rect);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            self.ivars().dragging.set(false);
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            match event.keyCode() {
                53 => {
                    // Esc
                    CANCEL_HANDLER.with(|handler| {
                        if let Some(handler) = handler.borrow().as_ref() {
                            handler();
                        }
                    });
                }
                36 | 76 => {
                    // Return / Enter
                    let selection = self.ivars().selection.get();
                    let height = self.bounds().size.height;
                    let rect = (
                        selection.origin.x,
                        height - (selection.origin.y + selection.size.height),
                        selection.size.width,
                        selection.size.height,
                    );
                    COPY_HANDLER.with(|handler| {
                        if let Some(handler) = handler.borrow().as_ref() {
                            handler(rect.0, rect.1, rect.2, rect.3);
                        }
                    });
                }
                _ => {}
            }
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let bounds = self.bounds();
            let image = &self.ivars().image;
            image.drawInRect(bounds);

            NSColor::colorWithRed_green_blue_alpha(0.0, 0.0, 0.0, 0.42).setFill();
            objc2_app_kit::NSBezierPath::fillRect(bounds);

            let selection = self.ivars().selection.get();
            if selection.size.width > 1.0 && selection.size.height > 1.0 {
                let size = image.size();
                let sx = selection.origin.x / bounds.size.width * size.width;
                let sy = selection.origin.y / bounds.size.height * size.height;
                let sw = selection.size.width / bounds.size.width * size.width;
                let sh = selection.size.height / bounds.size.height * size.height;
                image.drawInRect_fromRect_operation_fraction(
                    selection,
                    NSRect::new(NSPoint::new(sx, sy), NSSize::new(sw, sh)),
                    NSCompositingOperation::SourceOver,
                    1.0,
                );
                NSColor::colorWithRed_green_blue_alpha(0.04, 0.52, 1.0, 1.0).setStroke();
                let path = objc2_app_kit::NSBezierPath::bezierPathWithRect(selection);
                path.setLineWidth(1.5);
                path.stroke();
            }
        }
    }
);

/// 原生覆盖层配置。
pub struct OverlayConfig<'a> {
    pub png: &'a [u8],
    pub screen_x: f64,
    pub screen_y: f64,
    pub width: f64,
    pub height: f64,
    pub preset: Option<(f64, f64, f64, f64)>,
}

/// 显示原生覆盖层；屏幕坐标为左上原点，尺寸单位为点。
pub fn show(
    config: OverlayConfig,
    on_copy: CopyHandler,
    on_cancel: CancelHandler,
) -> Result<(), String> {
    let OverlayConfig {
        png,
        screen_x,
        screen_y,
        width,
        height,
        preset,
    } = config;
    let mtm = MainThreadMarker::new().ok_or_else(|| "需在主线程".to_string())?;
    let size = NSSize::new(width, height);
    let screen_height = NSScreen::mainScreen(mtm)
        .map(|screen| screen.frame().size.height)
        .unwrap_or(height);

    let data = CFData::from_bytes(png);
    let source =
        unsafe { CGImageSource::with_data(&data, None) }.ok_or_else(|| "解码失败".to_string())?;
    let cg_image =
        unsafe { source.image_at_index(0, None) }.ok_or_else(|| "解码失败".to_string())?;
    let image = NSBitmapImageRep::initWithData(
        NSBitmapImageRep::alloc(),
        &objc2_foundation::NSData::with_bytes(png),
    )
    .map(|rep| {
        let image = NSImage::initWithSize(NSImage::alloc(), NSSize::new(1.0, 1.0));
        image.addRepresentation(&rep);
        image.setSize(size);
        image
    })
    .unwrap_or_else(|| NSImage::initWithCGImage_size(NSImage::alloc(), &cg_image, size));

    let frame = NSRect::new(
        NSPoint::new(screen_x, screen_height - screen_y - size.height),
        size,
    );
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            mtm.alloc::<NSWindow>(),
            frame,
            NSWindowStyleMask::Borderless,
            NSBackingStoreType(2),
            false,
        )
    };
    window.setLevel(1000);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    window.setOpaque(true);

    let view: Retained<OverlayView> = {
        let this = mtm.alloc::<OverlayView>().set_ivars(OverlayIvars {
            image,
            selection: Cell::new(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0))),
            dragging: Cell::new(false),
            origin: Cell::new(NSPoint::new(0.0, 0.0)),
        });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    };
    view.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), size));
    if let Some((x, y, w, h)) = preset {
        view.ivars()
            .selection
            .set(NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)));
    }
    window.setContentView(Some(&view));
    window.makeFirstResponder(Some(&view));
    window.makeKeyAndOrderFront(None);

    COPY_HANDLER.with(|handler| *handler.borrow_mut() = Some(on_copy));
    CANCEL_HANDLER.with(|handler| *handler.borrow_mut() = Some(on_cancel));
    OVERLAY_WINDOWS.with(|windows| windows.borrow_mut().push(window));
    Ok(())
}

/// 关闭全部原生覆盖层。
pub fn close_all() {
    OVERLAY_WINDOWS.with(|windows| {
        for window in windows.borrow().iter() {
            window.orderOut(None);
        }
        windows.borrow_mut().clear();
    });
}
