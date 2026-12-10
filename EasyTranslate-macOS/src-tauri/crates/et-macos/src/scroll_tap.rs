//! 监听系统滚动事件，为滚动截图提供「真实滚动增量」。
//!
//! 使用只读的 `CGEventTap`（ListenOnly），在独立线程 run loop 上累计
//! `kCGEventScrollWheelEventPointDeltaAxis1`，供拼接时做事件级校准。

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use core_foundation::runloop::{kCFRunLoopDefaultMode, CFRunLoop};
use core_graphics::event::{
    CGEvent, CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventType,
    CallbackResult, EventField,
};

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis() as u64)
        .unwrap_or(0)
}

/// 滚动事件监视器；`Drop` 时停止线程。
pub struct ScrollMonitor {
    delta: Arc<AtomicI64>,
    last_event_ms: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl ScrollMonitor {
    /// 启动监听；无辅助功能/输入监控权限时返回错误。
    pub fn start() -> Result<Self, String> {
        let delta = Arc::new(AtomicI64::new(0));
        let last_event_ms = Arc::new(AtomicU64::new(now_ms()));
        let stop = Arc::new(AtomicBool::new(false));

        let thread_delta = delta.clone();
        let thread_last = last_event_ms.clone();
        let thread_stop = stop.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();

        let handle = std::thread::spawn(move || {
            let callback = move |_proxy, _event_type: CGEventType, event: &CGEvent| {
                let pixels = event
                    .get_integer_value_field(EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1);
                if pixels != 0 {
                    thread_delta.fetch_add(pixels, Ordering::SeqCst);
                    thread_last.store(now_ms(), Ordering::SeqCst);
                }
                CallbackResult::Keep
            };
            let mut ready = Some(ready_tx);
            let tap = CGEventTap::with_enabled(
                CGEventTapLocation::HID,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::ListenOnly,
                vec![CGEventType::ScrollWheel],
                callback,
                || {
                    let _ = ready.take().map(|sender| sender.send(Ok(())));
                    while !thread_stop.load(Ordering::SeqCst) {
                        let _ = CFRunLoop::run_in_mode(
                            unsafe { kCFRunLoopDefaultMode },
                            std::time::Duration::from_millis(120),
                            false,
                        );
                    }
                },
            );
            if tap.is_err() {
                let _ = ready.take().map(|sender| {
                    sender.send(Err(
                        "无法创建滚动事件监听（检查辅助功能/输入监控权限）".to_string()
                    ))
                });
            }
        });

        match ready_rx.recv_timeout(std::time::Duration::from_millis(800)) {
            Ok(Ok(())) => Ok(Self {
                delta,
                last_event_ms,
                stop,
                handle: Some(handle),
            }),
            Ok(Err(error)) => {
                stop.store(true, Ordering::SeqCst);
                let _ = handle.join();
                Err(error)
            }
            Err(_) => {
                stop.store(true, Ordering::SeqCst);
                Err("滚动事件监听启动超时".to_string())
            }
        }
    }

    /// 取走并清零累计滚动像素（正负与系统滚动方向一致）。
    pub fn take_delta(&self) -> i64 {
        self.delta.swap(0, Ordering::SeqCst)
    }

    /// 距上次滚动事件的毫秒数。
    pub fn idle_ms(&self) -> u64 {
        now_ms().saturating_sub(self.last_event_ms.load(Ordering::SeqCst))
    }
}

impl Drop for ScrollMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
