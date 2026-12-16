//! 屏幕采集：显示器枚举与单帧抓取（CoreGraphics，ScreenCaptureKit 作为后续增强）。
//!
//! 抓到的帧以 RGBA 保留在 Rust，只有缩略预览会转成 JPEG 发给 WebView。

use core_graphics::base::{kCGBitmapByteOrder32Big, kCGImageAlphaPremultipliedLast};
use core_graphics::color_space::CGColorSpace;
use core_graphics::context::CGContext;
use core_graphics::display::CGDisplay;
use core_graphics::geometry::{CGPoint, CGRect, CGSize};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayInfo {
    pub id: u32,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
}

/// 当前所有在线显示器（坐标为全局左上原点，与 WebView 的 screenX/Y 一致）。
pub fn active_displays() -> Vec<DisplayInfo> {
    let Ok(ids) = CGDisplay::active_displays() else {
        return Vec::new();
    };
    ids.into_iter()
        .map(|id| {
            let display = CGDisplay::new(id);
            let bounds = display.bounds();
            // 缩放模式（如“看起来像 2560×1440”的 5K 屏）下 pixels_wide 不等于物理像素，
            // 需要用当前显示模式的像素宽度 / 点宽度得到真实 backing scale。
            let scale = display
                .display_mode()
                .map(|mode| {
                    if mode.width() > 0 {
                        mode.pixel_width() as f64 / mode.width() as f64
                    } else {
                        1.0
                    }
                })
                .unwrap_or(1.0)
                .max(1.0);
            DisplayInfo {
                id,
                x: bounds.origin.x,
                y: bounds.origin.y,
                width: bounds.size.width,
                height: bounds.size.height,
                scale,
            }
        })
        .collect()
}

/// 选择包含给定全局坐标的显示器；找不到时回退到第一个。
pub fn display_at(x: f64, y: f64) -> Option<DisplayInfo> {
    let displays = active_displays();
    displays
        .iter()
        .find(|d| x >= d.x && x <= d.x + d.width && y >= d.y && y <= d.y + d.height)
        .copied()
        .or_else(|| displays.first().copied())
}

#[derive(Debug, Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub scale: f64,
    /// RGBA8，行优先，左上为第 0 行。
    pub rgba: Vec<u8>,
}

impl Frame {
    pub fn pixel(&self, x: u32, y: u32) -> (u8, u8, u8, u8) {
        let index = ((y * self.width + x) * 4) as usize;
        (
            self.rgba[index],
            self.rgba[index + 1],
            self.rgba[index + 2],
            self.rgba[index + 3],
        )
    }
}

/// ScreenCaptureKit 单帧抓取（macOS 14+，仅 Apple Silicon 构建）。
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn capture_sck(display: DisplayInfo) -> Result<Frame, String> {
    use screencapturekit::screenshot_manager::SCScreenshotManager;
    use screencapturekit::shareable_content::SCShareableContent;
    use screencapturekit::stream::configuration::{SCCaptureResolutionType, SCStreamConfiguration};
    use screencapturekit::stream::content_filter::SCContentFilter;

    let content = SCShareableContent::get().map_err(|e| format!("SCShareableContent 失败：{e}"))?;
    let target = content
        .displays()
        .into_iter()
        .find(|candidate| candidate.display_id() == display.id)
        .ok_or_else(|| "ScreenCaptureKit 未找到对应显示器".to_string())?;
    // 排除自身窗口（弹窗/覆盖层/钉图）
    let own_pid = std::process::id() as i32;
    let owned_windows: Vec<_> = content
        .windows()
        .into_iter()
        .filter(|window| {
            window
                .owning_application()
                .map(|app| app.process_id() == own_pid)
                .unwrap_or(false)
        })
        .collect();
    let exclude: Vec<&_> = owned_windows.iter().collect();
    let filter = SCContentFilter::create()
        .with_display(&target)
        .with_excluding_windows(&exclude)
        .build()
        .map_err(|e| format!("SCContentFilter 失败：{e}"))?;
    // SCDisplay 的宽高是点，需要乘缩放拿到设备像素
    let pixel_width = (target.width() as f64 * display.scale).round().max(1.0) as u32;
    let pixel_height = (target.height() as f64 * display.scale).round().max(1.0) as u32;
    let config = SCStreamConfiguration::new()
        .with_width(pixel_width)
        .with_height(pixel_height)
        .with_shows_cursor(false)
        .with_capture_resolution_type(SCCaptureResolutionType::Best)
        .unwrap_or_else(|_| {
            SCStreamConfiguration::new()
                .with_width(pixel_width)
                .with_height(pixel_height)
                .with_shows_cursor(false)
        });
    let image = SCScreenshotManager::capture_image(&filter, &config)
        .map_err(|e| format!("SCScreenshotManager 失败：{e}"))?;

    let width = image.width();
    let height = image.height();
    if width == 0 || height == 0 {
        return Err("ScreenCaptureKit 返回空图像".to_string());
    }
    let context = apple_cf::cg::CGContext::new_rgba8(width, height)
        .map_err(|e| format!("创建位图上下文失败：{e}"))?;
    context.draw_image(0.0, 0.0, width as f64, height as f64, &image);
    let pointer = context.data();
    if pointer.is_null() {
        return Err("位图上下文为空".to_string());
    }
    // SAFETY: 上下文按 RGBA8 创建，data 至少有 width*height*4 字节
    let rgba = unsafe { std::slice::from_raw_parts(pointer, width * height * 4) }.to_vec();
    Ok(Frame {
        width: width as u32,
        height: height as u32,
        scale: display.scale,
        rgba,
    })
}

/// 抓取指定显示器的一帧全分辨率图像：优先 ScreenCaptureKit，失败回退 CoreGraphics。
pub fn capture_display(display: DisplayInfo) -> Result<Frame, String> {
    // 实测：SCShareableContent 每次枚举会带来额外延迟（debug 下 CG ~100ms / SCK ~180ms），
    // 因此默认使用 CoreGraphics；需要「排除自身窗口」等能力时可用 ET_USE_SCK=1 启用 SCK。
    // SCK 依赖 Swift 兼容库，仅 Apple Silicon 构建包含；Intel 切片走 CG。
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        if std::env::var_os("ET_USE_SCK").is_some() || std::env::var_os("ET_SCK_ONLY").is_some() {
            return capture_sck(display);
        }
    }
    capture_cg(display)
}

/// CoreGraphics 抓屏回退路径。
fn capture_cg(display: DisplayInfo) -> Result<Frame, String> {
    let cg_display = CGDisplay::new(display.id);
    let image = cg_display
        .image()
        .ok_or_else(|| "无法获取屏幕图像，请检查「屏幕录制」权限".to_string())?;
    let width = image.width() as u32;
    let height = image.height() as u32;
    if width == 0 || height == 0 {
        return Err("屏幕图像为空，请检查「屏幕录制」权限".to_string());
    }

    let mut context = CGContext::create_bitmap_context(
        None,
        width as usize,
        height as usize,
        8,
        (width * 4) as usize,
        &CGColorSpace::create_device_rgb(),
        kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big,
    );
    context.draw_image(
        CGRect::new(
            &CGPoint::new(0.0, 0.0),
            &CGSize::new(width as f64, height as f64),
        ),
        &image,
    );

    let rgba = context.data().to_vec();
    Ok(Frame {
        width,
        height,
        scale: display.scale,
        rgba,
    })
}

/// 把帧缩放到长边不超过 `max_side`，返回缩放后的 RGBA 与尺寸。
pub fn downscale(frame: &Frame, max_side: u32) -> (Vec<u8>, u32, u32) {
    let longest = frame.width.max(frame.height);
    if longest <= max_side {
        return (frame.rgba.clone(), frame.width, frame.height);
    }
    let ratio = max_side as f64 / longest as f64;
    let width = ((frame.width as f64 * ratio).round() as u32).max(1);
    let height = ((frame.height as f64 * ratio).round() as u32).max(1);
    let mut out = vec![0u8; (width * height * 4) as usize];
    // 盒式采样：按目标像素覆盖的源区域取平均，避免缩略图出现锯齿
    for y in 0..height {
        let sy0 = (y as f64 * frame.height as f64 / height as f64).floor() as u32;
        let sy1 = (((y + 1) as f64 * frame.height as f64 / height as f64).ceil() as u32)
            .min(frame.height);
        for x in 0..width {
            let sx0 = (x as f64 * frame.width as f64 / width as f64).floor() as u32;
            let sx1 = (((x + 1) as f64 * frame.width as f64 / width as f64).ceil() as u32)
                .min(frame.width);
            let mut sum = [0u32; 4];
            let mut count = 0u32;
            for sy in sy0..sy1.max(sy0 + 1) {
                for sx in sx0..sx1.max(sx0 + 1) {
                    let index = ((sy.min(frame.height - 1) * frame.width + sx.min(frame.width - 1))
                        * 4) as usize;
                    for (channel, value) in sum.iter_mut().enumerate() {
                        *value += frame.rgba[index + channel] as u32;
                    }
                    count += 1;
                }
            }
            let index = ((y * width + x) * 4) as usize;
            for (channel, value) in out[index..index + 4].iter_mut().enumerate() {
                *value = (sum[channel] / count.max(1)) as u8;
            }
        }
    }
    (out, width, height)
}

/// 读取放大镜需要的一小块区域（设备像素坐标），返回 RGBA。
pub fn crop(frame: &Frame, x: i32, y: i32, width: u32, height: u32) -> Vec<u8> {
    let mut out = vec![0u8; (width * height * 4) as usize];
    for row in 0..height {
        let sy = y + row as i32;
        if sy < 0 || sy as u32 >= frame.height {
            continue;
        }
        for col in 0..width {
            let sx = x + col as i32;
            if sx < 0 || sx as u32 >= frame.width {
                continue;
            }
            let src = ((sy as u32 * frame.width + sx as u32) * 4) as usize;
            let dst = ((row * width + col) * 4) as usize;
            out[dst..dst + 4].copy_from_slice(&frame.rgba[src..src + 4]);
        }
    }
    out
}

/// RGBA → PNG 字节。
pub fn encode_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let buffer = image::RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| "图像尺寸与像素数据不匹配".to_string())?;
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(buffer)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|e| format!("PNG 编码失败：{e}"))?;
    Ok(out)
}

/// RGBA → JPEG 字节（缩略预览用）。
pub fn encode_jpeg(rgba: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>, String> {
    let buffer = image::RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| "图像尺寸与像素数据不匹配".to_string())?;
    let rgb = image::DynamicImage::ImageRgba8(buffer).to_rgb8();
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.max(1));
    encoder
        .encode_image(&rgb)
        .map_err(|e| format!("JPEG 编码失败：{e}"))?;
    Ok(out)
}

/// 当前鼠标的全局坐标（点，左上原点），与 `DisplayInfo` 坐标一致。
pub fn cursor_point() -> Option<(f64, f64)> {
    use core_graphics::event::CGEvent;
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState).ok()?;
    let event = CGEvent::new(source).ok()?;
    let point = event.location();
    Some((point.x, point.y))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: u32, height: u32, color: [u8; 4]) -> Frame {
        Frame {
            width,
            height,
            scale: 2.0,
            rgba: color.repeat((width * height) as usize),
        }
    }

    #[test]
    fn displays_are_reported_or_empty() {
        for display in active_displays() {
            assert!(display.width > 0.0 && display.height > 0.0);
            assert!(display.scale >= 1.0);
        }
    }

    #[test]
    fn downscale_preserves_aspect_and_average() {
        let frame = solid(400, 200, [10, 20, 30, 255]);
        let (rgba, width, height) = downscale(&frame, 100);
        assert_eq!((width, height), (100, 50));
        assert_eq!(rgba.len(), (100 * 50 * 4) as usize);
        assert_eq!(&rgba[0..4], &[10, 20, 30, 255]);
    }

    #[test]
    fn crop_and_pixel_are_bounds_safe() {
        let frame = solid(4, 4, [1, 2, 3, 255]);
        assert_eq!(frame.pixel(0, 0), (1, 2, 3, 255));
        let piece = crop(&frame, -2, -2, 4, 4);
        assert_eq!(piece.len(), 64);
        // 左上角在源图之外 → 透明；偏移 (2,2) 起才落在源图内
        assert_eq!(&piece[0..4], &[0, 0, 0, 0]);
        assert_eq!(&piece[(2 * 4 + 2) * 4..][..4], &[1, 2, 3, 255]);
        assert_eq!(&piece[(3 * 4 + 3) * 4..][..4], &[1, 2, 3, 255]);
    }

    #[test]
    fn encodes_png_and_jpeg() {
        let frame = solid(8, 8, [200, 100, 50, 255]);
        let png = encode_png(&frame.rgba, 8, 8).unwrap();
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        let jpeg = encode_jpeg(&frame.rgba, 8, 8, 80).unwrap();
        assert_eq!(&jpeg[..2], &[0xff, 0xd8]);
    }
}
