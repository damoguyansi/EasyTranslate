//! 截图几何计算（纯函数）：选区、手柄、移动、缩放、窗口命中。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x <= self.x + self.w && p.y >= self.y && p.y <= self.y + self.h
    }

    pub fn intersect(&self, other: &Rect) -> Option<Rect> {
        let x1 = self.x.max(other.x);
        let y1 = self.y.max(other.y);
        let x2 = (self.x + self.w).min(other.x + other.w);
        let y2 = (self.y + self.h).min(other.y + other.h);
        if x2 - x1 <= 0.0 || y2 - y1 <= 0.0 {
            return None;
        }
        Some(Rect::new(x1, y1, x2 - x1, y2 - y1))
    }
}

pub fn clamp(value: f64, min: f64, max: f64) -> f64 {
    value.max(min).min(max)
}

pub fn norm_rect(x1: f64, y1: f64, x2: f64, y2: f64) -> Rect {
    Rect::new(x1.min(x2), y1.min(y2), (x2 - x1).abs(), (y2 - y1).abs())
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Handle {
    /// nw / n / ne / e / se / s / sw / w
    pub k: &'static str,
    pub x: f64,
    pub y: f64,
    pub cursor: &'static str,
}

pub fn handles(rect: Rect) -> [Handle; 8] {
    let Rect { x, y, w, h } = rect;
    [
        Handle {
            k: "nw",
            x,
            y,
            cursor: "nwse-resize",
        },
        Handle {
            k: "n",
            x: x + w / 2.0,
            y,
            cursor: "ns-resize",
        },
        Handle {
            k: "ne",
            x: x + w,
            y,
            cursor: "nesw-resize",
        },
        Handle {
            k: "e",
            x: x + w,
            y: y + h / 2.0,
            cursor: "ew-resize",
        },
        Handle {
            k: "se",
            x: x + w,
            y: y + h,
            cursor: "nwse-resize",
        },
        Handle {
            k: "s",
            x: x + w / 2.0,
            y: y + h,
            cursor: "ns-resize",
        },
        Handle {
            k: "sw",
            x,
            y: y + h,
            cursor: "nesw-resize",
        },
        Handle {
            k: "w",
            x,
            y: y + h / 2.0,
            cursor: "ew-resize",
        },
    ]
}

pub fn hit_handle(rect: Rect, p: Point, tol: f64) -> Option<Handle> {
    let mut best: Option<Handle> = None;
    let mut best_d = f64::INFINITY;
    for handle in handles(rect) {
        let d = (handle.x - p.x).abs().max((handle.y - p.y).abs());
        if d <= tol && d < best_d {
            best = Some(handle);
            best_d = d;
        }
    }
    best
}

pub fn move_rect(rect: Rect, dx: f64, dy: f64, width: f64, height: f64) -> Rect {
    Rect::new(
        clamp(rect.x + dx, 0.0, (width - rect.w).max(0.0)),
        clamp(rect.y + dy, 0.0, (height - rect.h).max(0.0)),
        rect.w,
        rect.h,
    )
}

pub fn resize_rect(orig: Rect, handle: Handle, p: Point, width: f64, height: f64) -> Rect {
    let mut x1 = orig.x;
    let mut y1 = orig.y;
    let mut x2 = orig.x + orig.w;
    let mut y2 = orig.y + orig.h;
    let k = handle.k;
    let px = clamp(p.x, 0.0, width);
    let py = clamp(p.y, 0.0, height);
    if k.contains('w') {
        x1 = px;
    }
    if k.contains('e') {
        x2 = px;
    }
    if k.contains('n') {
        y1 = py;
    }
    if k.contains('s') {
        y2 = py;
    }
    let r = norm_rect(x1, y1, x2, y2);
    Rect::new(r.x, r.y, r.w.max(2.0), r.h.max(2.0))
}

/// 返回包含点 p 的最上层（列表中最靠前）窗口。
pub fn pick_window(windows: &[Rect], p: Point) -> Option<Rect> {
    windows.iter().copied().find(|w| w.contains(p))
}

/// 把全屏全局坐标裁剪到某显示器本地坐标（多显示器截图用）。
pub fn to_local_rects(rects: &[Rect], bounds: Rect) -> Vec<Rect> {
    let mut out = Vec::new();
    for r in rects {
        if let Some(i) = r.intersect(&bounds) {
            if i.w < 16.0 || i.h < 16.0 {
                continue;
            }
            out.push(Rect::new(i.x - bounds.x, i.y - bounds.y, i.w, i.h));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_move_resize() {
        assert_eq!(
            norm_rect(10.0, 10.0, 0.0, 5.0),
            Rect::new(0.0, 5.0, 10.0, 5.0)
        );
        assert_eq!(
            move_rect(Rect::new(0.0, 0.0, 10.0, 10.0), 100.0, -5.0, 50.0, 50.0),
            Rect::new(40.0, 0.0, 10.0, 10.0)
        );
        assert_eq!(
            resize_rect(
                Rect::new(10.0, 10.0, 10.0, 10.0),
                handles(Rect::new(10.0, 10.0, 10.0, 10.0))[4],
                Point { x: 40.0, y: 30.0 },
                100.0,
                100.0
            ),
            Rect::new(10.0, 10.0, 30.0, 20.0)
        );
    }

    #[test]
    fn handles_and_pick() {
        let r = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert_eq!(
            hit_handle(r, Point { x: 10.0, y: 10.0 }, 7.0).unwrap().k,
            "se"
        );
        assert!(hit_handle(r, Point { x: 50.0, y: 50.0 }, 7.0).is_none());
        let wins = [
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Rect::new(0.0, 0.0, 100.0, 100.0),
        ];
        assert_eq!(pick_window(&wins, Point { x: 5.0, y: 5.0 }), Some(wins[0]));
        assert_eq!(
            pick_window(&wins, Point { x: 50.0, y: 50.0 }),
            Some(wins[1])
        );
    }

    #[test]
    fn clips_to_display() {
        let bounds = Rect::new(100.0, 100.0, 1000.0, 800.0);
        let rects = [
            Rect::new(0.0, 0.0, 200.0, 200.0),
            Rect::new(5000.0, 5000.0, 10.0, 10.0),
        ];
        let local = to_local_rects(&rects, bounds);
        assert_eq!(local, vec![Rect::new(0.0, 0.0, 100.0, 100.0)]);
    }
}
