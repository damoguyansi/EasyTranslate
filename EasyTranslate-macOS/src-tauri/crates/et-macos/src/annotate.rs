//! 标注合成：在选区原分辨率上用 CoreGraphics/CoreText 绘制所有形状。
//!
//! 坐标约定：前端传来的形状坐标是显示器 CSS 坐标（左上原点），
//! 这里按 `scale` 换算到设备像素，再减去选区原点。

use crate::screen::Frame;
use core_graphics::context::CGContext;
use core_graphics::geometry::{CGPoint, CGRect, CGSize};
use core_text::font_descriptor::kCTFontOrientationHorizontal;
use serde::Deserialize;

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum Shape {
    Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        color: String,
        size: f64,
    },
    Ellipse {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        color: String,
        size: f64,
    },
    Arrow {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        color: String,
        size: f64,
    },
    Pen {
        pts: Vec<Point>,
        color: String,
        size: f64,
    },
    Mosaic {
        pts: Vec<Point>,
        #[serde(default)]
        color: String,
        size: f64,
    },
    Text {
        x: f64,
        y: f64,
        text: String,
        color: String,
        size: f64,
    },
    Number {
        x: f64,
        y: f64,
        n: u32,
        color: String,
        size: f64,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct Selection {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

pub struct Composed {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// 给「窗口截图」加 macOS 风格阴影与圆角，返回新图与四周留白（设备像素）。
pub fn with_window_shadow(image: &Composed, scale: f64) -> (Composed, u32) {
    let scale = scale.max(1.0);
    let pad = ((26.0 * scale).round() as u32).clamp(8, 120);
    let blur = (16.0 * scale).max(4.0);
    let radius = (10.0 * scale).max(2.0);
    let offset = (9.0 * scale).round() as i32;
    let width = image.width + pad * 2;
    let height = image.height + pad * 2;
    let mut out = vec![0u8; (width * height * 4) as usize];

    let left = pad as f64;
    let top = pad as f64;
    let right = (pad + image.width) as f64;
    let bottom = (pad + image.height) as f64;
    let cx = (left + right) / 2.0;
    let cy = (top + bottom) / 2.0 + offset as f64;
    let half_w = (right - left) / 2.0;
    let half_h = (bottom - top) / 2.0;

    // 1) 只计算四周留白区域的软阴影（内部会被窗口图像覆盖）
    for y in 0..height {
        for x in 0..width {
            if x >= pad && x < pad + image.width && y >= pad && y < pad + image.height {
                continue;
            }
            let px = x as f64 + 0.5 - cx;
            let py = y as f64 + 0.5 - cy;
            let qx = (px.abs() - (half_w - radius)).max(0.0);
            let qy = (py.abs() - (half_h - radius)).max(0.0);
            let dist = (qx * qx + qy * qy).sqrt() - radius;
            let t = ((dist - 3.0) / blur).clamp(0.0, 1.0);
            let alpha = (1.0 - t) * (1.0 - t) * 0.55;
            if alpha > 0.002 {
                out[((y * width + x) * 4 + 3) as usize] = (alpha * 255.0).round() as u8;
            }
        }
    }

    // 2) 图像本体（保持原始像素）
    for y in 0..image.height {
        let src = (y * image.width * 4) as usize;
        let dst = (((y + pad) * width + pad) * 4) as usize;
        let len = (image.width * 4) as usize;
        out[dst..dst + len].copy_from_slice(&image.rgba[src..src + len]);
    }

    // 3) 四角圆角遮罩
    let r = radius.round() as i64;
    let corners = [
        (0i64, 0i64),
        (image.width as i64 - r, 0),
        (0, image.height as i64 - r),
        (image.width as i64 - r, image.height as i64 - r),
    ];
    for (ox, oy) in corners {
        for y in oy..(oy + r).min(image.height as i64) {
            for x in ox..(ox + r).min(image.width as i64) {
                let ccx = if ox == 0 {
                    radius
                } else {
                    image.width as f64 - radius
                };
                let ccy = if oy == 0 {
                    radius
                } else {
                    image.height as f64 - radius
                };
                let dx = x as f64 + 0.5 - ccx;
                let dy = y as f64 + 0.5 - ccy;
                let dist = (dx * dx + dy * dy).sqrt() - radius;
                let coverage = (1.0 - dist / 1.5).clamp(0.0, 1.0);
                if coverage < 1.0 {
                    let index = ((((y as u32) + pad) * width + (x as u32) + pad) * 4 + 3) as usize;
                    out[index] = (out[index] as f64 * coverage).round() as u8;
                }
            }
        }
    }

    (
        Composed {
            rgba: out,
            width,
            height,
        },
        pad,
    )
}

fn parse_color(value: &str) -> (f64, f64, f64, f64) {
    let hex = value.trim().trim_start_matches('#');
    let component = |index: usize| -> f64 {
        let start = index * 2;
        if hex.len() >= start + 2 {
            u8::from_str_radix(&hex[start..start + 2], 16).unwrap_or(0) as f64 / 255.0
        } else {
            0.0
        }
    };
    let alpha = if hex.len() >= 8 { component(3) } else { 1.0 };
    (component(0), component(1), component(2), alpha)
}

fn set_stroke(context: &CGContext, color: &str, width: f64) {
    let (r, g, b, a) = parse_color(color);
    context.set_rgb_stroke_color(r, g, b, a);
    context.set_line_width(width.max(1.0));
}

fn set_fill(context: &CGContext, color: &str) {
    let (r, g, b, a) = parse_color(color);
    context.set_rgb_fill_color(r, g, b, a);
}

fn average_color(frame: &Frame, x0: u32, y0: u32, x1: u32, y1: u32) -> (f64, f64, f64, f64) {
    let x1 = x1.min(frame.width).max(x0 + 1);
    let y1 = y1.min(frame.height).max(y0 + 1);
    let mut sum = [0u64; 4];
    let mut count = 0u64;
    for y in y0..y1 {
        for x in x0..x1 {
            let index = ((y * frame.width + x) * 4) as usize;
            for (channel, value) in sum.iter_mut().enumerate() {
                *value += frame.rgba[index + channel] as u64;
            }
            count += 1;
        }
    }
    let count = count.max(1) as f64;
    (
        sum[0] as f64 / count / 255.0,
        sum[1] as f64 / count / 255.0,
        sum[2] as f64 / count / 255.0,
        1.0,
    )
}

fn draw_text(
    context: &CGContext,
    text: &str,
    x: f64,
    top: f64,
    size: f64,
    color: &str,
    scale: f64,
) {
    if text.is_empty() {
        return;
    }
    let Ok(font) = core_text::font::new_from_name("PingFang SC", size.max(4.0)) else {
        return;
    };
    set_fill(context, color);
    let line_height = size * 1.25;
    for (line_index, line) in text.split('\n').enumerate() {
        let units: Vec<u16> = line.encode_utf16().collect();
        if units.is_empty() {
            continue;
        }
        let mut glyphs = vec![0u16; units.len()];
        let ok = unsafe {
            font.get_glyphs_for_characters(
                units.as_ptr(),
                glyphs.as_mut_ptr(),
                units.len() as isize,
            )
        };
        if !ok {
            continue;
        }
        let mut advances = vec![CGSize::new(0.0, 0.0); units.len()];
        unsafe {
            font.get_advances_for_glyphs(
                kCTFontOrientationHorizontal,
                glyphs.as_ptr(),
                advances.as_mut_ptr(),
                units.len() as isize,
            );
        }
        let mut positions = Vec::with_capacity(units.len());
        let mut cursor = 0.0f64;
        for advance in &advances {
            positions.push(CGPoint::new(cursor, 0.0));
            cursor += advance.width;
        }
        // 顶对齐：基线 = 顶部 + 字号 * 0.82
        let baseline = top + line_index as f64 * line_height + size * 0.82;
        context.save();
        context.translate(x, baseline);
        // 抵消整体翻转，让字形正立
        context.scale(1.0, -1.0);
        font.draw_glyphs(&glyphs, &positions, context.clone());
        context.restore();
    }
    let _ = scale;
}

/// 绘制全部形状并返回选区图像（RGBA，设备像素）。
pub fn compose(
    frame: &Frame,
    selection: Selection,
    scale: f64,
    shapes: &[Shape],
) -> Result<Composed, String> {
    let scale = scale.max(0.5);
    let width = (selection.w * scale).round().max(1.0) as u32;
    let height = (selection.h * scale).round().max(1.0) as u32;
    let mut context = CGContext::create_bitmap_context(
        None,
        width as usize,
        height as usize,
        8,
        (width * 4) as usize,
        &core_graphics::color_space::CGColorSpace::create_device_rgb(),
        core_graphics::base::kCGImageAlphaPremultipliedLast
            | core_graphics::base::kCGBitmapByteOrder32Big,
    );

    // 1) 拷贝选区底图（行优先，左上为第 0 行）
    {
        let buffer = context.data();
        let origin_x = (selection.x * scale).round() as i64;
        let origin_y = (selection.y * scale).round() as i64;
        for row in 0..height as i64 {
            let source_y = origin_y + row;
            if source_y < 0 || source_y >= frame.height as i64 {
                continue;
            }
            for col in 0..width as i64 {
                let source_x = origin_x + col;
                if source_x < 0 || source_x >= frame.width as i64 {
                    continue;
                }
                let src = ((source_y as u32 * frame.width + source_x as u32) * 4) as usize;
                let dst = ((row as u32 * width + col as u32) * 4) as usize;
                buffer[dst..dst + 4].copy_from_slice(&frame.rgba[src..src + 4]);
            }
        }
    }

    // 2) 翻转到 y 向下的绘图坐标
    context.translate(0.0, height as f64);
    context.scale(1.0, -1.0);
    context.set_line_join(core_graphics::context::CGLineJoin::CGLineJoinRound);
    context.set_line_cap(core_graphics::context::CGLineCap::CGLineCapRound);
    context.set_allows_antialiasing(true);

    let dx = |x: f64| (x - selection.x) * scale;
    let dy = |y: f64| (y - selection.y) * scale;

    for shape in shapes {
        match shape {
            Shape::Rect {
                x,
                y,
                w,
                h,
                color,
                size,
            } => {
                set_stroke(&context, color, size * scale);
                context.stroke_rect(CGRect::new(
                    &CGPoint::new(dx(*x), dy(*y)),
                    &CGSize::new(w * scale, h * scale),
                ));
            }
            Shape::Ellipse {
                x,
                y,
                w,
                h,
                color,
                size,
            } => {
                set_stroke(&context, color, size * scale);
                context.stroke_ellipse_in_rect(CGRect::new(
                    &CGPoint::new(dx(*x), dy(*y)),
                    &CGSize::new(w * scale, h * scale),
                ));
            }
            Shape::Arrow {
                x1,
                y1,
                x2,
                y2,
                color,
                size,
            } => {
                let (x1, y1, x2, y2) = (dx(*x1), dy(*y1), dx(*x2), dy(*y2));
                let stroke = (size * scale).max(1.0);
                set_stroke(&context, color, stroke);
                let angle = (y2 - y1).atan2(x2 - x1);
                let length = ((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt();
                let head = (length * 0.6).min((stroke * 3.6).max(12.0 * scale));
                let base_x = x2 - head * 0.8 * angle.cos();
                let base_y = y2 - head * 0.8 * angle.sin();
                context.begin_path();
                context.move_to_point(x1, y1);
                context.add_line_to_point(base_x, base_y);
                context.stroke_path();
                context.begin_path();
                context.move_to_point(x2, y2);
                context.add_line_to_point(
                    x2 - head * (angle - 0.45).cos(),
                    y2 - head * (angle - 0.45).sin(),
                );
                context.add_line_to_point(
                    x2 - head * (angle + 0.45).cos(),
                    y2 - head * (angle + 0.45).sin(),
                );
                context.close_path();
                set_fill(&context, color);
                context.fill_path();
            }
            Shape::Pen { pts, color, size } => {
                if pts.len() < 2 {
                    continue;
                }
                set_stroke(&context, color, size * scale);
                context.begin_path();
                context.move_to_point(dx(pts[0].x), dy(pts[0].y));
                for point in &pts[1..] {
                    context.add_line_to_point(dx(point.x), dy(point.y));
                }
                context.stroke_path();
            }
            Shape::Mosaic { pts, size, .. } => {
                if pts.is_empty() {
                    continue;
                }
                let block = (10.0 * scale).round().max(8.0);
                let radius = (size * 2.5 * scale).max(block);
                let origin_x = (selection.x * scale).round() as i64;
                let origin_y = (selection.y * scale).round() as i64;
                let block_i = block as i64;
                let radius_i = radius as i64;
                for point in pts {
                    let cx = dx(point.x);
                    let cy = dy(point.y);
                    for offset_y in (-radius_i..=radius_i).step_by(block_i.max(1) as usize) {
                        for offset_x in (-radius_i..=radius_i).step_by(block_i.max(1) as usize) {
                            if (offset_x * offset_x + offset_y * offset_y) as f64 > radius * radius
                            {
                                continue;
                            }
                            let bx = cx + offset_x as f64;
                            let by = cy + offset_y as f64;
                            if bx < 0.0 || by < 0.0 || bx >= width as f64 || by >= height as f64 {
                                continue;
                            }
                            let frame_x = (origin_x + bx as i64).max(0) as u32;
                            let frame_y = (origin_y + by as i64).max(0) as u32;
                            let (r, g, b, a) = average_color(
                                frame,
                                frame_x,
                                frame_y,
                                frame_x + block as u32,
                                frame_y + block as u32,
                            );
                            context.set_rgb_fill_color(r, g, b, a);
                            context.fill_rect(CGRect::new(
                                &CGPoint::new(bx, by),
                                &CGSize::new(block, block),
                            ));
                        }
                    }
                }
            }
            Shape::Text {
                x,
                y,
                text,
                color,
                size,
            } => {
                draw_text(&context, text, dx(*x), dy(*y), size * scale, color, scale);
            }
            Shape::Number {
                x,
                y,
                n,
                color,
                size,
            } => {
                let radius = (10.0 + size * 1.6) * scale;
                let cx = dx(*x);
                let cy = dy(*y);
                set_fill(&context, color);
                context.fill_ellipse_in_rect(CGRect::new(
                    &CGPoint::new(cx - radius, cy - radius),
                    &CGSize::new(radius * 2.0, radius * 2.0),
                ));
                let (r, g, b, _) = parse_color(color);
                let dark = r * 0.299 + g * 0.587 + b * 0.114 > 0.6;
                let text_color = if dark { "#1c1c1e" } else { "#ffffff" };
                let font_size = radius * 1.1;
                let label = n.to_string();
                let approx_width = font_size * 0.6 * label.chars().count() as f64;
                draw_text(
                    &context,
                    &label,
                    cx - approx_width / 2.0,
                    cy - font_size * 0.52,
                    font_size,
                    text_color,
                    scale,
                );
            }
        }
    }

    Ok(Composed {
        rgba: context.data().to_vec(),
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(width: u32, height: u32) -> Frame {
        Frame {
            width,
            height,
            scale: 2.0,
            rgba: [40u8, 40, 40, 255].repeat((width * height) as usize),
        }
    }

    fn changed_pixels(before: &[u8], after: &[u8]) -> usize {
        before
            .chunks_exact(4)
            .zip(after.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count()
    }

    #[test]
    fn rect_and_arrow_change_pixels() {
        let base = frame(200, 200);
        let composed = compose(
            &base,
            Selection {
                x: 0.0,
                y: 0.0,
                w: 100.0,
                h: 100.0,
            },
            2.0,
            &[
                Shape::Rect {
                    x: 10.0,
                    y: 10.0,
                    w: 30.0,
                    h: 20.0,
                    color: "#ff3b30".into(),
                    size: 2.0,
                },
                Shape::Arrow {
                    x1: 10.0,
                    y1: 60.0,
                    x2: 80.0,
                    y2: 90.0,
                    color: "#0a84ff".into(),
                    size: 2.0,
                },
            ],
        )
        .unwrap();
        assert_eq!((composed.width, composed.height), (200, 200));
        assert!(changed_pixels(&base.rgba, &composed.rgba) > 200);
    }

    #[test]
    fn mosaic_uses_source_colors() {
        let mut base = frame(120, 120);
        // 左半红、右半绿，验证马赛克取色而不是纯黑
        for y in 0..120 {
            for x in 0..120 {
                let index = ((y * 120 + x) * 4) as usize;
                if x < 60 {
                    base.rgba[index..index + 4].copy_from_slice(&[255, 0, 0, 255]);
                } else {
                    base.rgba[index..index + 4].copy_from_slice(&[0, 255, 0, 255]);
                }
            }
        }
        let composed = compose(
            &base,
            Selection {
                x: 0.0,
                y: 0.0,
                w: 60.0,
                h: 60.0,
            },
            2.0,
            &[Shape::Mosaic {
                pts: vec![Point { x: 5.0, y: 5.0 }],
                color: String::new(),
                size: 4.0,
            }],
        )
        .unwrap();
        // 圆心附近应保留红色分量
        let index = ((20 * composed.width + 20) * 4) as usize;
        assert!(
            composed.rgba[index] > 100,
            "mosaic should sample red source"
        );
    }

    #[test]
    fn text_and_number_render_without_panic() {
        let base = frame(300, 200);
        let composed = compose(
            &base,
            Selection {
                x: 0.0,
                y: 0.0,
                w: 150.0,
                h: 100.0,
            },
            2.0,
            &[
                Shape::Text {
                    x: 10.0,
                    y: 10.0,
                    text: "你好 EasyTranslate".into(),
                    color: "#ffffff".into(),
                    size: 22.0,
                },
                Shape::Number {
                    x: 40.0,
                    y: 70.0,
                    n: 7,
                    color: "#ffcc00".into(),
                    size: 7.0,
                },
            ],
        )
        .unwrap();
        assert!(changed_pixels(&base.rgba, &composed.rgba) > 50);
    }

    #[test]
    fn color_parsing() {
        assert_eq!(parse_color("#ff0000"), (1.0, 0.0, 0.0, 1.0));
        assert_eq!(parse_color("000000"), (0.0, 0.0, 0.0, 1.0));
        assert!((parse_color("#ffffff80").3 - 0.502).abs() < 0.01);
    }
}
