//! 滚动截图：多帧抓取 + 垂直重叠区域匹配拼接。

use crate::annotate::Selection;
use crate::screen::Frame;

/// 设备像素的 RGBA 图像。
#[derive(Clone)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// 把光标移动到全局坐标点（不产生鼠标事件）。
pub fn warp_cursor(x: f64, y: f64) {
    use core_graphics::display::CGDisplay;
    use core_graphics::geometry::CGPoint;
    let _ = CGDisplay::warp_mouse_cursor_position(CGPoint::new(x, y));
}

/// 发送垂直像素滚动事件（负值向下滚动内容）。
pub fn post_scroll_pixels(delta: i32) -> bool {
    use core_graphics::event::{CGEvent, CGEventTapLocation, EventField, ScrollEventUnit};
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
    let Ok(source) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else {
        return false;
    };
    match CGEvent::new_scroll_event(source, ScrollEventUnit::PIXEL, 1, delta, 0, 0) {
        Ok(event) => {
            // 标记为连续滚动并设置相位，否则 WKWebView 会忽略合成滚动
            event.set_integer_value_field(EventField::SCROLL_WHEEL_EVENT_IS_CONTINUOUS, 1);
            event.set_integer_value_field(99, 2); // kCGScrollWheelEventScrollPhase: changed
            event.post(CGEventTapLocation::HID);
            event.set_integer_value_field(99, 4); // ended
            event.post(CGEventTapLocation::HID);
            true
        }
        Err(_) => false,
    }
}

/// 从整屏帧中裁出选区（设备像素）。
pub fn crop(frame: &Frame, selection: Selection) -> Rgba {
    let scale = frame.scale.max(0.5);
    let width = (selection.w * scale).round().max(1.0) as u32;
    let height = (selection.h * scale).round().max(1.0) as u32;
    let x0 = ((selection.x * scale).round() as i64).clamp(0, frame.width as i64) as u32;
    let y0 = ((selection.y * scale).round() as i64).clamp(0, frame.height as i64) as u32;
    let width = width.min(frame.width.saturating_sub(x0));
    let height = height.min(frame.height.saturating_sub(y0));
    let mut data = vec![0u8; (width * height * 4) as usize];
    for row in 0..height {
        let src = (((y0 + row) * frame.width + x0) * 4) as usize;
        let dst = (row * width * 4) as usize;
        let len = (width * 4) as usize;
        data[dst..dst + len].copy_from_slice(&frame.rgba[src..src + len]);
    }
    Rgba {
        width,
        height,
        data,
    }
}

/// 计算 `next` 相对 `acc` 向上滚动的行数：全幅位移搜索 + 置信度校验。
pub fn find_shift(acc: &Rgba, next: &Rgba) -> Option<usize> {
    if acc.width != next.width || acc.height < 96 || next.height < 96 {
        return None;
    }
    let height = next.height as usize;
    let max_shift = height.saturating_sub(16);
    if max_shift <= 8 {
        return None;
    }
    let x_step = (acc.width as usize / 80).max(1);
    let rows_per_shift = 48usize;
    let row_step = (height / rows_per_shift).max(1);
    let mut best: Option<(usize, f64)> = None;
    let mut second = f64::MAX;
    for shift in 8..=max_shift {
        let mut sum = 0f64;
        let mut count = 0usize;
        let mut y = shift;
        while y < height {
            let mut x = 0usize;
            while x < acc.width as usize {
                let a = (y * acc.width as usize + x) * 4;
                let b = ((y - shift) * next.width as usize + x) * 4;
                sum += (acc.data[a] as f64 - next.data[b] as f64).abs()
                    + (acc.data[a + 1] as f64 - next.data[b + 1] as f64).abs()
                    + (acc.data[a + 2] as f64 - next.data[b + 2] as f64).abs();
                count += 1;
                x += x_step;
            }
            y += row_step;
        }
        if count == 0 {
            continue;
        }
        let score = sum / (count as f64 * 3.0);
        match best {
            None => best = Some((shift, score)),
            Some((_, best_score)) if score < best_score => {
                second = best_score;
                best = Some((shift, score));
            }
            Some(_) => {
                if score < second {
                    second = score;
                }
            }
        }
    }
    let (shift, score) = best?;
    if score > 10.0 || (second - score < 1.5 && score > 3.0) {
        return None;
    }
    Some(shift)
}

/// 在 `expected` 附近搜索位移（给定时缩小范围，降低重复内容误判）。
pub fn find_shift_near(acc: &Rgba, next: &Rgba, expected: usize) -> Option<usize> {
    let height = next.height as usize;
    if acc.width != next.width || height < 96 {
        return None;
    }
    let margin = (expected / 3).max(48);
    let lo = expected.saturating_sub(margin).max(6);
    let hi = (expected + margin).min(height.saturating_sub(16));
    if lo >= hi {
        return None;
    }
    let x_step = (acc.width as usize / 80).max(1);
    let row_step = (height / 48).max(1);
    let mut best: Option<(usize, f64)> = None;
    let mut second = f64::MAX;
    for shift in lo..=hi {
        let mut sum = 0f64;
        let mut count = 0usize;
        let mut y = shift;
        while y < height {
            let mut x = 0usize;
            while x < acc.width as usize {
                let a = (y * acc.width as usize + x) * 4;
                let b = ((y - shift) * next.width as usize + x) * 4;
                sum += (acc.data[a] as f64 - next.data[b] as f64).abs()
                    + (acc.data[a + 1] as f64 - next.data[b + 1] as f64).abs()
                    + (acc.data[a + 2] as f64 - next.data[b + 2] as f64).abs();
                count += 1;
                x += x_step;
            }
            y += row_step;
        }
        if count == 0 {
            continue;
        }
        let score = sum / (count as f64 * 3.0);
        match best {
            None => best = Some((shift, score)),
            Some((best_shift, best_score)) => {
                let better = score < best_score - 0.5
                    || ((score - best_score).abs() <= 0.5
                        && shift.abs_diff(expected) < best_shift.abs_diff(expected));
                if better {
                    second = best_score.max(second);
                    best = Some((shift, score));
                } else if score < second {
                    second = score;
                }
            }
        }
    }
    let (shift, score) = best?;
    if score > 10.0 || (second - score < 1.5 && score > 3.0) {
        return None;
    }
    Some(shift)
}

/// 把 `next` 底部新出现的 `shift` 行追加到 `acc`。
pub fn append(acc: &mut Rgba, next: &Rgba, shift: usize) {
    if shift == 0 || shift > next.height as usize {
        return;
    }
    let width = acc.width as usize;
    let start = (next.height as usize - shift) * width * 4;
    let end = start + shift * width * 4;
    if end > next.data.len() {
        return;
    }
    acc.data.extend_from_slice(&next.data[start..end]);
    acc.height += shift as u32;
}

/// 生成测试用的虚拟大图，按 `offset` 滚动后取一帧。
#[cfg(test)]
fn virtual_frame(width: u32, height: u32, offset: u32, frame_height: u32) -> Rgba {
    let mut data = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            let index = ((y * width + x) * 4) as usize;
            // 非周期性纹理，避免自相似内容让测试失真
            let mut hash = (y as u64)
                .wrapping_mul(0x9E37_79B1)
                .wrapping_add((x as u64).wrapping_mul(0x85EB_CA6B));
            hash ^= hash >> 15;
            hash = hash.wrapping_mul(0x2545_F491);
            hash ^= hash >> 13;
            let value = (hash % 251) as u8;
            data[index] = value;
            data[index + 1] = value.wrapping_add(37);
            data[index + 2] = value.wrapping_add(91);
            data[index + 3] = 255;
        }
    }
    let len = (width * frame_height * 4) as usize;
    let mut cropped = vec![0u8; len];
    let start = (offset * width * 4) as usize;
    cropped.copy_from_slice(&data[start..start + len]);
    Rgba {
        width,
        height: frame_height,
        data: cropped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlap_detects_scrolled_content() {
        let width = 120;
        let frame_height = 300;
        let acc = virtual_frame(width, 400, 0, frame_height);
        let next = virtual_frame(width, 400, 100, frame_height);
        let shift = find_shift(&acc, &next).expect("应找到滚动位移");
        assert_eq!(shift, 100);

        let mut stitched = acc;
        append(&mut stitched, &next, shift);
        assert_eq!(stitched.height, 400);
    }

    #[test]
    fn overlap_rejects_unrelated_frames() {
        let acc = virtual_frame(80, 200, 0, 200);
        let mut noise = vec![0u8; (80 * 200 * 4) as usize];
        for (index, byte) in noise.iter_mut().enumerate() {
            *byte = ((index * 37 + 11) % 255) as u8;
        }
        let next = Rgba {
            width: 80,
            height: 200,
            data: noise,
        };
        assert!(find_shift(&acc, &next).is_none());
    }
}
