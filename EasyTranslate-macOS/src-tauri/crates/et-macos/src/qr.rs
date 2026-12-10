//! 二维码识别：rqrr 纯 Rust 解码，多次尝试（缩放/反色/旋转）提高识别率。

use image::{GrayImage, Luma};

fn to_gray(rgba: &[u8], width: u32, height: u32) -> GrayImage {
    let mut gray = GrayImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let index = ((y * width + x) * 4) as usize;
            let r = rgba[index] as u32;
            let g = rgba[index + 1] as u32;
            let b = rgba[index + 2] as u32;
            let value = ((r * 299 + g * 587 + b * 114) / 1000) as u8;
            gray.put_pixel(x, y, Luma([value]));
        }
    }
    gray
}

fn decode_gray(image: &GrayImage) -> Option<String> {
    let mut prepared = rqrr::PreparedImage::prepare(image.clone());
    for grid in prepared.detect_grids() {
        if let Ok((_meta, content)) = grid.decode() {
            if !content.is_empty() {
                return Some(content);
            }
        }
    }
    None
}

fn upscale(image: &GrayImage, factor: u32) -> GrayImage {
    let width = image.width() * factor;
    let height = image.height() * factor;
    let mut out = GrayImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let source = image.get_pixel(x / factor, y / factor);
            out.put_pixel(x, y, *source);
        }
    }
    out
}

fn invert(image: &GrayImage) -> GrayImage {
    let mut out = image.clone();
    for pixel in out.pixels_mut() {
        pixel.0[0] = 255 - pixel.0[0];
    }
    out
}

fn rotate90(image: &GrayImage) -> GrayImage {
    let width = image.height();
    let height = image.width();
    let mut out = GrayImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            // 源图 (y, height-1-x) → 目标 (x, y)
            out.put_pixel(x, y, *image.get_pixel(y, height - 1 - x));
        }
    }
    out
}

/// 从 RGBA 位图识别二维码；失败返回 `None`。
pub fn decode_rgba(rgba: &[u8], width: u32, height: u32) -> Option<String> {
    if width == 0 || height == 0 || rgba.len() < (width * height * 4) as usize {
        return None;
    }
    let gray = to_gray(rgba, width, height);

    // 依次尝试：原图 → 2 倍放大 → 反色 → 旋转 90/180/270
    if let Some(text) = decode_gray(&gray) {
        return Some(text);
    }
    if let Some(text) = decode_gray(&upscale(&gray, 2)) {
        return Some(text);
    }
    if let Some(text) = decode_gray(&invert(&gray)) {
        return Some(text);
    }

    let mut rotated = gray.clone();
    for _ in 0..3 {
        rotated = rotate90(&rotated);
        if let Some(text) = decode_gray(&rotated) {
            return Some(text);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;

    fn qr_fixture() -> GrayImage {
        // 由 `qrcode` 开发依赖生成，见下方测试
        let code =
            qrcode::QrCode::new(b"otpauth://totp/EasyTranslate:test?secret=JBSWY3DPEHPK3PXP")
                .expect("生成测试二维码失败");
        code.render::<Luma<u8>>().quiet_zone(true).build()
    }

    fn to_rgba(gray: &GrayImage) -> Vec<u8> {
        let mut rgba = Vec::with_capacity((gray.width() * gray.height() * 4) as usize);
        for pixel in gray.pixels() {
            let value = pixel.0[0];
            rgba.extend_from_slice(&[value, value, value, 255]);
        }
        rgba
    }

    #[test]
    fn decodes_generated_qr() {
        let gray = qr_fixture();
        let rgba = to_rgba(&gray);
        let text = decode_rgba(&rgba, gray.width(), gray.height()).expect("应识别出二维码");
        assert!(text.starts_with("otpauth://totp/"));
    }

    #[test]
    fn decodes_inverted_and_rotated() {
        let gray = qr_fixture();
        let inverted = invert(&gray);
        let rgba = to_rgba(&inverted);
        assert!(decode_rgba(&rgba, gray.width(), gray.height()).is_some());

        let rotated = rotate90(&rotate90(&gray));
        let rgba = to_rgba(&rotated);
        assert!(decode_rgba(&rgba, rotated.width(), rotated.height()).is_some());
    }

    #[test]
    fn empty_input_returns_none() {
        assert!(decode_rgba(&[], 0, 0).is_none());
        assert!(decode_rgba(&[0u8; 64], 4, 4).is_none());
    }
}
