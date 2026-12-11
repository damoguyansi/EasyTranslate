//! 原生截图覆盖层：全屏 AppKit 窗口、选区、基础标注、复制/取消。

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, AllocAnyThread, DefinedClass, MainThreadMarker};
use objc2_app_kit::{
    NSApplication, NSAttributedStringNSStringDrawing, NSBackingStoreType, NSBezierPath,
    NSBitmapImageRep, NSColor, NSColorSpace, NSCompositingOperation, NSEvent, NSFont,
    NSFontAttributeName, NSForegroundColorAttributeName, NSImage, NSSavePanel, NSScreen,
    NSTextField, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::CFData;
use objc2_foundation::{NSAttributedString, NSDictionary, NSPoint, NSRect, NSSize, NSString};
use objc2_image_io::CGImageSource;

/// 覆盖层标注（视图坐标，左下原点）。
#[derive(Clone, Debug)]
pub enum NativeShape {
    Rect { x: f64, y: f64, w: f64, h: f64 },
    Ellipse { x: f64, y: f64, w: f64, h: f64 },
    Arrow { x1: f64, y1: f64, x2: f64, y2: f64 },
    Pen { pts: Vec<(f64, f64)> },
    Mosaic { pts: Vec<(f64, f64)>, size: f64 },
    Number { x: f64, y: f64, n: u32 },
    Text { x: f64, y: f64, text: String },
}

type ShapeHandler = Box<dyn Fn(f64, f64, f64, f64, Vec<NativeShape>)>;
type CopyHandler = ShapeHandler;
type SaveHandler = ShapeHandler;
type PinHandler = ShapeHandler;
type OcrHandler = ShapeHandler;
type CancelHandler = Box<dyn Fn()>;

thread_local! {
    static COPY_HANDLER: RefCell<Option<CopyHandler>> = const { RefCell::new(None) };
    static SAVE_HANDLER: RefCell<Option<SaveHandler>> = const { RefCell::new(None) };
    static PIN_HANDLER: RefCell<Option<PinHandler>> = const { RefCell::new(None) };
    static OCR_HANDLER: RefCell<Option<OcrHandler>> = const { RefCell::new(None) };
    static CANCEL_HANDLER: RefCell<Option<CancelHandler>> = const { RefCell::new(None) };
    static OVERLAY_WINDOWS: RefCell<Vec<Retained<NSWindow>>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    None,
    Rect,
    Ellipse,
    Arrow,
    Pen,
    Mosaic,
    Number,
    Text,
}

struct OverlayIvars {
    image: Retained<NSImage>,
    selection: Cell<NSRect>,
    origin: Cell<NSPoint>,
    dragging: Cell<bool>,
    tool: Cell<Tool>,
    shapes: RefCell<Vec<NativeShape>>,
    current: RefCell<Option<NativeShape>>,
    mouse: Cell<NSPoint>,
    counter: Cell<u32>,
    field: RefCell<Option<Retained<NSTextField>>>,
    field_origin: Cell<NSPoint>,
    rep: Option<Retained<NSBitmapImageRep>>,
}

fn blue() -> Retained<NSColor> {
    NSColor::colorWithRed_green_blue_alpha(0.04, 0.52, 1.0, 1.0)
}

fn stroke_shape(shape: &NativeShape) {
    blue().setStroke();
    match shape {
        NativeShape::Rect { x, y, w, h } => {
            let path = NSBezierPath::bezierPathWithRect(NSRect::new(
                NSPoint::new(*x, *y),
                NSSize::new(*w, *h),
            ));
            path.setLineWidth(3.0);
            path.stroke();
        }
        NativeShape::Ellipse { x, y, w, h } => {
            let path = NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
                NSPoint::new(*x, *y),
                NSSize::new(*w, *h),
            ));
            path.setLineWidth(3.0);
            path.stroke();
        }
        NativeShape::Arrow { x1, y1, x2, y2 } => {
            let path = NSBezierPath::bezierPath();
            path.moveToPoint(NSPoint::new(*x1, *y1));
            path.lineToPoint(NSPoint::new(*x2, *y2));
            path.setLineWidth(3.0);
            path.stroke();
        }
        NativeShape::Pen { pts } => {
            let path = NSBezierPath::bezierPath();
            for (index, (x, y)) in pts.iter().enumerate() {
                if index == 0 {
                    path.moveToPoint(NSPoint::new(*x, *y));
                } else {
                    path.lineToPoint(NSPoint::new(*x, *y));
                }
            }
            path.setLineWidth(3.0);
            path.stroke();
        }
        NativeShape::Text { x, y, text } => {
            draw_overlay_text(text, NSPoint::new(*x, *y), 16.0);
        }
        NativeShape::Number { x, y, n } => {
            NSColor::colorWithRed_green_blue_alpha(0.04, 0.52, 1.0, 1.0).setFill();
            NSBezierPath::fillRect(NSRect::new(
                NSPoint::new(x - 11.0, y - 11.0),
                NSSize::new(22.0, 22.0),
            ));
            draw_overlay_text(&n.to_string(), NSPoint::new(x - 4.0, y - 7.0), 13.0);
        }
        NativeShape::Mosaic { pts, size } => {
            NSColor::colorWithWhite_alpha(0.0, 0.35).setFill();
            for (x, y) in pts {
                NSBezierPath::fillRect(NSRect::new(
                    NSPoint::new(x - size / 2.0, y - size / 2.0),
                    NSSize::new(*size, *size),
                ));
            }
        }
    }
}

fn draw_overlay_text(text: &str, point: NSPoint, size: f64) -> f64 {
    let string = NSString::from_str(text);
    let font = NSFont::systemFontOfSize(size);
    let white = NSColor::whiteColor();
    let keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
    let objects = [
        unsafe { &*(&*font as *const NSFont as *const AnyObject) },
        unsafe { &*(&*white as *const NSColor as *const AnyObject) },
    ];
    let attributes: objc2::rc::Retained<NSDictionary<NSString, AnyObject>> =
        NSDictionary::from_slices(&keys, &objects);
    let attributed = unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &string,
            Some(&attributes),
        )
    };
    let text_size = attributed.size();
    attributed.drawAtPoint(point);
    text_size.width
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Tool(Tool),
    Copy,
    Save,
    Pin,
    Ocr,
    Cancel,
}

/// 工具条布局：位于选区下方，空间不足时放到上方。
fn toolbar_layout(selection: NSRect, bounds: NSRect) -> Vec<(NSRect, Action)> {
    let actions = [
        Action::Tool(Tool::Rect),
        Action::Tool(Tool::Ellipse),
        Action::Tool(Tool::Arrow),
        Action::Tool(Tool::Pen),
        Action::Tool(Tool::Mosaic),
        Action::Tool(Tool::Number),
        Action::Tool(Tool::Text),
        Action::Copy,
        Action::Save,
        Action::Pin,
        Action::Ocr,
        Action::Cancel,
    ];
    let button = 30.0;
    let gap = 6.0;
    let count = actions.len() as f64;
    let width = count * button + (count - 1.0) * gap;
    let mut x = (selection.origin.x + selection.size.width / 2.0 - width / 2.0).clamp(
        bounds.origin.x + 8.0,
        bounds.origin.x + bounds.size.width - width - 8.0,
    );
    let mut y = selection.origin.y - button - 12.0;
    if y < bounds.origin.y + 8.0 {
        y = selection.origin.y + selection.size.height + 12.0;
    }
    let mut items = Vec::with_capacity(actions.len());
    for action in actions {
        items.push((
            NSRect::new(NSPoint::new(x, y), NSSize::new(button, button)),
            action,
        ));
        x += button + gap;
    }
    items
}

fn draw_icon(action: Action, rect: NSRect) {
    let inset = NSRect::new(
        NSPoint::new(rect.origin.x + 9.0, rect.origin.y + 9.0),
        NSSize::new(rect.size.width - 18.0, rect.size.height - 18.0),
    );
    let path = NSBezierPath::bezierPath();
    match action {
        Action::Tool(Tool::Rect) => {
            path.appendBezierPathWithRect(inset);
        }
        Action::Tool(Tool::Ellipse) => {
            path.appendBezierPathWithOvalInRect(inset);
        }
        Action::Tool(Tool::Arrow) => {
            path.moveToPoint(NSPoint::new(inset.origin.x, inset.origin.y));
            path.lineToPoint(NSPoint::new(
                inset.origin.x + inset.size.width,
                inset.origin.y + inset.size.height,
            ));
            path.moveToPoint(NSPoint::new(
                inset.origin.x + inset.size.width * 0.55,
                inset.origin.y + inset.size.height,
            ));
            path.lineToPoint(NSPoint::new(
                inset.origin.x + inset.size.width,
                inset.origin.y + inset.size.height,
            ));
            path.lineToPoint(NSPoint::new(
                inset.origin.x + inset.size.width,
                inset.origin.y + inset.size.height * 0.55,
            ));
        }
        Action::Tool(Tool::Pen) => {
            path.moveToPoint(NSPoint::new(
                inset.origin.x,
                inset.origin.y + inset.size.height * 0.35,
            ));
            path.lineToPoint(NSPoint::new(
                inset.origin.x + inset.size.width * 0.35,
                inset.origin.y + inset.size.height,
            ));
            path.lineToPoint(NSPoint::new(
                inset.origin.x + inset.size.width * 0.65,
                inset.origin.y,
            ));
            path.lineToPoint(NSPoint::new(
                inset.origin.x + inset.size.width,
                inset.origin.y + inset.size.height * 0.65,
            ));
        }
        Action::Tool(Tool::Mosaic) => {
            let cell = inset.size.width / 3.0;
            for row in 0..3 {
                for col in 0..3 {
                    if (row + col) % 2 == 0 {
                        path.appendBezierPathWithRect(NSRect::new(
                            NSPoint::new(
                                inset.origin.x + col as f64 * cell,
                                inset.origin.y + row as f64 * cell,
                            ),
                            NSSize::new(cell - 1.0, cell - 1.0),
                        ));
                    }
                }
            }
        }
        Action::Tool(Tool::Number) => {
            path.appendBezierPathWithOvalInRect(inset);
        }
        Action::Tool(Tool::Text) => {
            path.moveToPoint(NSPoint::new(
                inset.origin.x,
                inset.origin.y + inset.size.height,
            ));
            path.lineToPoint(NSPoint::new(
                inset.origin.x + inset.size.width,
                inset.origin.y + inset.size.height,
            ));
            path.moveToPoint(NSPoint::new(
                inset.origin.x + inset.size.width * 0.5,
                inset.origin.y + inset.size.height,
            ));
            path.lineToPoint(NSPoint::new(
                inset.origin.x + inset.size.width * 0.5,
                inset.origin.y,
            ));
        }
        Action::Copy => {
            path.appendBezierPathWithRect(NSRect::new(
                NSPoint::new(inset.origin.x, inset.origin.y),
                NSSize::new(inset.size.width * 0.7, inset.size.height * 0.7),
            ));
            path.appendBezierPathWithRect(NSRect::new(
                NSPoint::new(
                    inset.origin.x + inset.size.width * 0.3,
                    inset.origin.y + inset.size.height * 0.3,
                ),
                NSSize::new(inset.size.width * 0.7, inset.size.height * 0.7),
            ));
        }
        Action::Save => {
            path.moveToPoint(NSPoint::new(
                inset.origin.x,
                inset.origin.y + inset.size.height,
            ));
            path.lineToPoint(NSPoint::new(
                inset.origin.x + inset.size.width * 0.5,
                inset.origin.y,
            ));
            path.lineToPoint(NSPoint::new(
                inset.origin.x + inset.size.width,
                inset.origin.y + inset.size.height,
            ));
            path.moveToPoint(NSPoint::new(inset.origin.x, inset.origin.y));
            path.lineToPoint(NSPoint::new(
                inset.origin.x + inset.size.width,
                inset.origin.y,
            ));
        }
        Action::Pin => {
            path.appendBezierPathWithOvalInRect(NSRect::new(
                NSPoint::new(
                    inset.origin.x + inset.size.width * 0.2,
                    inset.origin.y + inset.size.height * 0.2,
                ),
                NSSize::new(inset.size.width * 0.6, inset.size.height * 0.6),
            ));
            path.moveToPoint(NSPoint::new(
                inset.origin.x + inset.size.width * 0.5,
                inset.origin.y + inset.size.height * 0.8,
            ));
            path.lineToPoint(NSPoint::new(
                inset.origin.x + inset.size.width * 0.5,
                inset.origin.y + inset.size.height,
            ));
        }
        Action::Ocr => {
            path.moveToPoint(NSPoint::new(inset.origin.x, inset.origin.y));
            path.lineToPoint(NSPoint::new(
                inset.origin.x + inset.size.width * 0.5,
                inset.origin.y + inset.size.height,
            ));
            path.lineToPoint(NSPoint::new(
                inset.origin.x + inset.size.width,
                inset.origin.y,
            ));
            path.moveToPoint(NSPoint::new(
                inset.origin.x + inset.size.width * 0.2,
                inset.origin.y + inset.size.height * 0.5,
            ));
            path.lineToPoint(NSPoint::new(
                inset.origin.x + inset.size.width * 0.8,
                inset.origin.y + inset.size.height * 0.5,
            ));
        }
        Action::Cancel => {
            path.moveToPoint(NSPoint::new(inset.origin.x, inset.origin.y));
            path.lineToPoint(NSPoint::new(
                inset.origin.x + inset.size.width,
                inset.origin.y + inset.size.height,
            ));
            path.moveToPoint(NSPoint::new(
                inset.origin.x + inset.size.width,
                inset.origin.y,
            ));
            path.lineToPoint(NSPoint::new(
                inset.origin.x,
                inset.origin.y + inset.size.height,
            ));
        }
        Action::Tool(Tool::None) => {}
    }
    path.setLineWidth(1.6);
    if let Action::Tool(Tool::Mosaic) = action {
        path.fill();
    } else {
        path.stroke();
    }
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
            let selection = self.ivars().selection.get();
            if selection.size.width > 1.0 && selection.size.height > 1.0 {
                if let Some((_, action)) = toolbar_layout(selection, self.bounds())
                    .into_iter()
                    .find(|(rect, _)| {
                        point.x >= rect.origin.x
                            && point.x <= rect.origin.x + rect.size.width
                            && point.y >= rect.origin.y
                            && point.y <= rect.origin.y + rect.size.height
                    })
                {
                    match action {
                        Action::Tool(tool) => self.ivars().tool.set(tool),
                        Action::Copy => self.trigger_copy(),
                        Action::Save => self.trigger_action(&SAVE_HANDLER),
                        Action::Pin => self.trigger_action(&PIN_HANDLER),
                        Action::Ocr => self.trigger_action(&OCR_HANDLER),
                        Action::Cancel => CANCEL_HANDLER.with(|handler| {
                            if let Some(handler) = handler.borrow().as_ref() {
                                handler();
                            }
                        }),
                    }
                    self.setNeedsDisplay(true);
                    return;
                }
            }
            let tool = self.ivars().tool.get();
            if tool == Tool::Text {
                self.start_text_field(point);
                return;
            }
            if tool != Tool::None {
                self.ivars().origin.set(point);
                self.ivars().dragging.set(true);
                *self.ivars().current.borrow_mut() = Some(match tool {
                    Tool::Rect => NativeShape::Rect {
                        x: point.x,
                        y: point.y,
                        w: 0.0,
                        h: 0.0,
                    },
                    Tool::Ellipse => NativeShape::Ellipse {
                        x: point.x,
                        y: point.y,
                        w: 0.0,
                        h: 0.0,
                    },
                    Tool::Arrow => NativeShape::Arrow {
                        x1: point.x,
                        y1: point.y,
                        x2: point.x,
                        y2: point.y,
                    },
                    Tool::Pen => NativeShape::Pen {
                        pts: vec![(point.x, point.y)],
                    },
                    Tool::Mosaic => NativeShape::Mosaic {
                        pts: vec![(point.x, point.y)],
                        size: 18.0,
                    },
                    Tool::Text => unreachable!(),
                    Tool::Number => {
                        let n = self.ivars().counter.get() + 1;
                        self.ivars().counter.set(n);
                        self.ivars().shapes.borrow_mut().push(NativeShape::Number {
                            x: point.x,
                            y: point.y,
                            n,
                        });
                        self.setNeedsDisplay(true);
                        return;
                    }
                    Tool::None => unreachable!(),
                });
                self.setNeedsDisplay(true);
                return;
            }
            self.ivars().origin.set(point);
            self.ivars().dragging.set(true);
            self.ivars()
                .selection
                .set(NSRect::new(point, NSSize::new(0.0, 0.0)));
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            if !self.ivars().dragging.get() {
                return;
            }
            let current_point = event.locationInWindow();
            let origin = self.ivars().origin.get();
            let tool = self.ivars().tool.get();
            if tool != Tool::None {
                let mut current = self.ivars().current.borrow_mut();
                match current.as_mut() {
                    Some(NativeShape::Rect { x, y, w, h })
                    | Some(NativeShape::Ellipse { x, y, w, h }) => {
                        *x = origin.x.min(current_point.x);
                        *y = origin.y.min(current_point.y);
                        *w = (current_point.x - origin.x).abs();
                        *h = (current_point.y - origin.y).abs();
                    }
                    Some(NativeShape::Arrow { x2, y2, .. }) => {
                        *x2 = current_point.x;
                        *y2 = current_point.y;
                    }
                    Some(NativeShape::Pen { pts }) => {
                        pts.push((current_point.x, current_point.y));
                    }
                    Some(NativeShape::Mosaic { pts, .. }) => {
                        pts.push((current_point.x, current_point.y));
                    }
                    Some(NativeShape::Number { .. }) => {}
                    Some(NativeShape::Text { .. }) => {}
                    None => {}
                }
                drop(current);
                self.setNeedsDisplay(true);
                return;
            }
            let rect = NSRect::new(
                NSPoint::new(origin.x.min(current_point.x), origin.y.min(current_point.y)),
                NSSize::new(
                    (current_point.x - origin.x).abs(),
                    (current_point.y - origin.y).abs(),
                ),
            );
            self.ivars().selection.set(rect);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            if self.ivars().dragging.get() {
                return;
            }
            self.ivars().mouse.set(event.locationInWindow());
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            self.ivars().dragging.set(false);
            if let Some(shape) = self.ivars().current.borrow_mut().take() {
                self.ivars().shapes.borrow_mut().push(shape);
            }
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(commitText:))]
        fn commit_text(&self, _sender: &AnyObject) {
            let Some(field) = self.ivars().field.borrow_mut().take() else { return };
            let text = field.stringValue().to_string();
            field.removeFromSuperview();
            let text = text.trim().to_string();
            if !text.is_empty() {
                self.ivars().shapes.borrow_mut().push(NativeShape::Text {
                    x: self.ivars().field_origin.get().x,
                    y: self.ivars().field_origin.get().y,
                    text,
                });
            }
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            match event.keyCode() {
                53 => {
                    CANCEL_HANDLER.with(|handler| {
                        if let Some(handler) = handler.borrow().as_ref() {
                            handler();
                        }
                    });
                }
                36 | 76 => self.trigger_copy(),
                // r / o / a / p 切换标注工具
                15 => self.ivars().tool.set(Tool::Rect),
                31 => self.ivars().tool.set(Tool::Ellipse),
                0 => self.ivars().tool.set(Tool::Arrow),
                35 => self.ivars().tool.set(Tool::Pen),
                46 => self.ivars().tool.set(Tool::Mosaic),
                45 => self.ivars().tool.set(Tool::Number),
                17 => self.ivars().tool.set(Tool::Text),
                _ => {}
            }
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let bounds = self.bounds();
            let image = &self.ivars().image;
            image.drawInRect(bounds);

            NSColor::colorWithRed_green_blue_alpha(0.0, 0.0, 0.0, 0.42).setFill();
            NSBezierPath::fillRect(bounds);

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
                blue().setStroke();
                let path = NSBezierPath::bezierPathWithRect(selection);
                path.setLineWidth(1.5);
                path.stroke();

                let label_point = NSPoint::new(
                    selection.origin.x + 8.0,
                    selection.origin.y + selection.size.height - 24.0,
                );
                NSColor::colorWithWhite_alpha(0.0, 0.65).setFill();
                NSBezierPath::fillRect(NSRect::new(
                    NSPoint::new(label_point.x - 4.0, label_point.y - 3.0),
                    NSSize::new(96.0, 20.0),
                ));
                draw_overlay_text(
                    &format!(
                        "{} × {}",
                        selection.size.width.round(),
                        selection.size.height.round()
                    ),
                    label_point,
                    12.0,
                );
            }
            for shape in self.ivars().shapes.borrow().iter() {
                stroke_shape(shape);
            }
            if let Some(shape) = self.ivars().current.borrow().as_ref() {
                stroke_shape(shape);
            }
            // 放大镜：跟随鼠标，4× 放大并显示坐标
            if !self.ivars().dragging.get() && self.ivars().tool.get() == Tool::None {
                let mouse = self.ivars().mouse.get();
                if mouse.x > 0.0 || mouse.y > 0.0 {
                    let loupe_w = 132.0;
                    let loupe_h = 96.0;
                    let mut loupe_x = mouse.x + 20.0;
                    let mut loupe_y = mouse.y - loupe_h / 2.0;
                    if loupe_x + loupe_w > bounds.size.width - 8.0 {
                        loupe_x = mouse.x - loupe_w - 20.0;
                    }
                    if loupe_y < 8.0 {
                        loupe_y = 8.0;
                    }
                    if loupe_y + loupe_h > bounds.size.height - 8.0 {
                        loupe_y = bounds.size.height - loupe_h - 8.0;
                    }
                    let loupe = NSRect::new(NSPoint::new(loupe_x, loupe_y), NSSize::new(loupe_w, loupe_h));
                    let src_w = loupe_w / 4.0;
                    let src_h = loupe_h / 4.0;
                    image.drawInRect_fromRect_operation_fraction(
                        loupe,
                        NSRect::new(
                            NSPoint::new(mouse.x - src_w / 2.0, mouse.y - src_h / 2.0),
                            NSSize::new(src_w, src_h),
                        ),
                        NSCompositingOperation::SourceOver,
                        1.0,
                    );
                    NSColor::colorWithWhite_alpha(1.0, 0.9).setStroke();
                    let loupe_path = NSBezierPath::bezierPathWithRect(loupe);
                    loupe_path.setLineWidth(1.5);
                    loupe_path.stroke();
                    draw_overlay_text(
                        &format!("{:.0}, {:.0}", mouse.x, mouse.y),
                        NSPoint::new(loupe_x + 6.0, loupe_y - 18.0),
                        11.0,
                    );
                    if let Some(rep) = &self.ivars().rep {
                        let px = (mouse.x / bounds.size.width * rep.pixelsWide().max(1) as f64)
                            .round() as isize;
                        let py = ((1.0 - mouse.y / bounds.size.height)
                            * rep.pixelsHigh().max(1) as f64)
                            .round() as isize;
                        if let Some(color) = rep.colorAtX_y(px, py) {
                            if let Some(color) = color
                                .colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
                            {
                                let red = (color.redComponent() * 255.0).round() as u8;
                                let green = (color.greenComponent() * 255.0).round() as u8;
                                let blue = (color.blueComponent() * 255.0).round() as u8;
                                NSColor::colorWithRed_green_blue_alpha(
                                    red as f64 / 255.0,
                                    green as f64 / 255.0,
                                    blue as f64 / 255.0,
                                    1.0,
                                )
                                .setFill();
                                NSBezierPath::fillRect(NSRect::new(
                                    NSPoint::new(loupe_x + loupe_w - 22.0, loupe_y + 4.0),
                                    NSSize::new(18.0, 18.0),
                                ));
                                draw_overlay_text(
                                    &format!("#{red:02X}{green:02X}{blue:02X}"),
                                    NSPoint::new(loupe_x + 6.0, loupe_y - 33.0),
                                    11.0,
                                );
                            }
                        }
                    }
                }
            }
            if selection.size.width > 1.0 && selection.size.height > 1.0 {
                let active = self.ivars().tool.get();
                for (rect, action) in toolbar_layout(selection, bounds) {
                    let is_active = matches!(action, Action::Tool(tool) if tool == active);
                    if is_active {
                        NSColor::colorWithRed_green_blue_alpha(0.04, 0.52, 1.0, 0.95).setFill();
                    } else {
                        NSColor::colorWithWhite_alpha(0.15, 0.92).setFill();
                    }
                    NSBezierPath::bezierPathWithOvalInRect(rect).fill();
                    NSColor::whiteColor().setStroke();
                    NSColor::whiteColor().setFill();
                    draw_icon(action, rect);
                }
            }
        }
    }
);

impl OverlayView {
    fn trigger_copy(&self) {
        let selection = self.ivars().selection.get();
        if selection.size.width <= 1.0 || selection.size.height <= 1.0 {
            return;
        }
        let height = self.bounds().size.height;
        let top = selection.origin.y + selection.size.height;
        let rect = (
            selection.origin.x,
            height - top,
            selection.size.width,
            selection.size.height,
        );
        let shapes: Vec<NativeShape> = self
            .ivars()
            .shapes
            .borrow()
            .iter()
            .map(|shape| convert_shape(shape, selection.origin.x, top))
            .collect();
        COPY_HANDLER.with(|handler| {
            if let Some(handler) = handler.borrow().as_ref() {
                handler(rect.0, rect.1, rect.2, rect.3, shapes);
            }
        });
    }
}

impl OverlayView {
    fn start_text_field(&self, point: NSPoint) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        if let Some(previous) = self.ivars().field.borrow_mut().take() {
            previous.removeFromSuperview();
        }
        let field = NSTextField::new(mtm);
        field.setFrame(NSRect::new(point, NSSize::new(220.0, 26.0)));
        field.setStringValue(&NSString::from_str(""));
        field.setFont(Some(&NSFont::systemFontOfSize(16.0)));
        field.setTextColor(Some(&NSColor::whiteColor()));
        field.setBackgroundColor(Some(&NSColor::colorWithWhite_alpha(0.0, 0.7)));
        field.setDrawsBackground(true);
        field.setBezeled(false);
        field.setEditable(true);
        field.setFocusRingType(objc2_app_kit::NSFocusRingType::None);
        let target: &AnyObject = unsafe { &*(self as *const Self as *const AnyObject) };
        unsafe {
            field.setTarget(Some(target));
            field.setAction(Some(sel!(commitText:)));
        }
        self.addSubview(&field);
        self.ivars().field_origin.set(point);
        self.ivars().field.borrow_mut().replace(field.clone());
        if let Some(window) = self.window() {
            window.makeFirstResponder(Some(&field));
        }
        self.setNeedsDisplay(true);
    }

    fn selection_rect(&self) -> Option<(f64, f64, f64, f64, Vec<NativeShape>)> {
        let selection = self.ivars().selection.get();
        if selection.size.width <= 1.0 || selection.size.height <= 1.0 {
            return None;
        }
        let height = self.bounds().size.height;
        let top = selection.origin.y + selection.size.height;
        let shapes: Vec<NativeShape> = self
            .ivars()
            .shapes
            .borrow()
            .iter()
            .map(|shape| convert_shape(shape, selection.origin.x, top))
            .collect();
        Some((
            selection.origin.x,
            height - top,
            selection.size.width,
            selection.size.height,
            shapes,
        ))
    }

    fn trigger_action(
        &self,
        handler: &'static std::thread::LocalKey<RefCell<Option<ShapeHandler>>>,
    ) {
        if let Some((x, y, w, h, shapes)) = self.selection_rect() {
            handler.with(|handler| {
                if let Some(handler) = handler.borrow().as_ref() {
                    handler(x, y, w, h, shapes);
                }
            });
        }
    }
}

/// 把视图坐标（左下原点）的标注转换为相对选区左上角的坐标。
fn convert_shape(shape: &NativeShape, selection_x: f64, selection_top: f64) -> NativeShape {
    let tx = |x: f64| x - selection_x;
    let ty = |y: f64| selection_top - y;
    match shape.clone() {
        NativeShape::Rect { x, y, w, h } => NativeShape::Rect {
            x: tx(x),
            y: ty(y + h),
            w,
            h,
        },
        NativeShape::Ellipse { x, y, w, h } => NativeShape::Ellipse {
            x: tx(x),
            y: ty(y + h),
            w,
            h,
        },
        NativeShape::Arrow { x1, y1, x2, y2 } => NativeShape::Arrow {
            x1: tx(x1),
            y1: ty(y1),
            x2: tx(x2),
            y2: ty(y2),
        },
        NativeShape::Pen { pts } => NativeShape::Pen {
            pts: pts.into_iter().map(|(x, y)| (tx(x), ty(y))).collect(),
        },
        NativeShape::Mosaic { pts, size } => NativeShape::Mosaic {
            pts: pts.into_iter().map(|(x, y)| (tx(x), ty(y))).collect(),
            size,
        },
        NativeShape::Number { x, y, n } => NativeShape::Number {
            x: tx(x),
            y: ty(y),
            n,
        },
        NativeShape::Text { x, y, text } => NativeShape::Text {
            x: tx(x),
            y: ty(y),
            text,
        },
    }
}

/// 原生覆盖层配置。
pub struct OverlayConfig<'a> {
    pub png: &'a [u8],
    pub screen_x: f64,
    pub screen_y: f64,
    pub width: f64,
    pub height: f64,
    pub preset: Option<(f64, f64, f64, f64)>,
    pub preset_shapes: Vec<NativeShape>,
    pub initial_mouse: Option<(f64, f64)>,
}

/// 显示原生覆盖层；屏幕坐标为左上原点，尺寸单位为点。
pub fn show(
    config: OverlayConfig,
    on_copy: CopyHandler,
    on_save: SaveHandler,
    on_pin: PinHandler,
    on_ocr: OcrHandler,
    on_cancel: CancelHandler,
) -> Result<(), String> {
    let OverlayConfig {
        png,
        screen_x,
        screen_y,
        width,
        height,
        preset,
        preset_shapes,
        initial_mouse,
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
    let rep = NSBitmapImageRep::initWithData(
        NSBitmapImageRep::alloc(),
        &objc2_foundation::NSData::with_bytes(png),
    );
    let image = match &rep {
        Some(rep) => {
            let image = NSImage::initWithSize(NSImage::alloc(), NSSize::new(1.0, 1.0));
            image.addRepresentation(rep);
            image.setSize(size);
            image
        }
        None => NSImage::initWithCGImage_size(NSImage::alloc(), &cg_image, size),
    };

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
    window.setAcceptsMouseMovedEvents(true);

    let view: Retained<OverlayView> = {
        let this = mtm.alloc::<OverlayView>().set_ivars(OverlayIvars {
            image,
            selection: Cell::new(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0))),
            origin: Cell::new(NSPoint::new(0.0, 0.0)),
            dragging: Cell::new(false),
            tool: Cell::new(Tool::None),
            shapes: RefCell::new(preset_shapes),
            current: RefCell::new(None),
            counter: Cell::new(0),
            field: RefCell::new(None),
            field_origin: Cell::new(NSPoint::new(0.0, 0.0)),
            rep: rep.clone(),
            mouse: Cell::new(match initial_mouse {
                Some((x, y)) => NSPoint::new(x, y),
                None => NSPoint::new(0.0, 0.0),
            }),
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
    SAVE_HANDLER.with(|handler| *handler.borrow_mut() = Some(on_save));
    PIN_HANDLER.with(|handler| *handler.borrow_mut() = Some(on_pin));
    OCR_HANDLER.with(|handler| *handler.borrow_mut() = Some(on_ocr));
    CANCEL_HANDLER.with(|handler| *handler.borrow_mut() = Some(on_cancel));
    OVERLAY_WINDOWS.with(|windows| windows.borrow_mut().push(window));
    Ok(())
}

/// 弹出系统保存面板并写入 PNG 字节。
pub fn save_png(png: &[u8], default_name: &str) -> Option<String> {
    let mtm = MainThreadMarker::new()?;
    let panel = NSSavePanel::savePanel(mtm);
    panel.setNameFieldStringValue(&NSString::from_str(default_name));
    let app = NSApplication::sharedApplication(mtm);
    if app.runModalForWindow(&panel) == 1 {
        if let Some(url) = panel.URL() {
            if let Some(path) = url.path() {
                let path = path.to_string();
                if std::fs::write(&path, png).is_ok() {
                    return Some(path);
                }
            }
        }
    }
    None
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
