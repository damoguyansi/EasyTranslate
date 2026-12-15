//! iCloud Drive 文件协调：通过 NSFileCoordinator 避免与系统同步进程产生冲突副本。

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_foundation::{
    NSData, NSError, NSFileCoordinator, NSFileCoordinatorReadingOptions,
    NSFileCoordinatorWritingOptions, NSString, NSURL,
};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

type ReadSink = Arc<Mutex<Option<Result<Vec<u8>, String>>>>;
type WriteSink = Arc<Mutex<Option<Result<(), String>>>>;

fn url_for(path: &str) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(path))
}

pub fn coordinated_read(path: &str) -> Result<Vec<u8>, String> {
    let url = url_for(path);
    let coordinator = NSFileCoordinator::new();
    let result: ReadSink = Arc::new(Mutex::new(None));
    let sink = result.clone();
    let block = RcBlock::new(move |actual: NonNull<NSURL>| {
        let actual = unsafe { actual.as_ref() };
        let data = NSData::dataWithContentsOfURL(actual);
        let value = match data {
            Some(data) => Ok(data.to_vec()),
            None => Err("iCloud 文件读取失败".to_string()),
        };
        if let Ok(mut slot) = sink.lock() {
            *slot = Some(value);
        }
    });
    let mut error: Option<Retained<NSError>> = None;
    coordinator.coordinateReadingItemAtURL_options_error_byAccessor(
        &url,
        NSFileCoordinatorReadingOptions(0),
        Some(&mut error),
        &block,
    );
    if let Some(error) = error {
        return Err(format!("iCloud 协调读取失败：{error}"));
    }
    let outcome = result
        .lock()
        .map_err(|_| "iCloud 协调状态不可用".to_string())?
        .take()
        .unwrap_or_else(|| Err("iCloud 协调读取未返回数据".to_string()));
    outcome
}

pub fn coordinated_write(path: &str, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = std::path::Path::new(path).parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("无法创建 iCloud 目录：{e}"))?;
    }
    let url = url_for(path);
    let coordinator = NSFileCoordinator::new();
    let payload = NSData::with_bytes(data);
    let result: WriteSink = Arc::new(Mutex::new(None));
    let sink = result.clone();
    let block = RcBlock::new(move |actual: NonNull<NSURL>| {
        let actual = unsafe { actual.as_ref() };
        let ok = payload.writeToURL_atomically(actual, true);
        if let Ok(mut slot) = sink.lock() {
            *slot = Some(if ok {
                Ok(())
            } else {
                Err("iCloud 文件写入失败".to_string())
            });
        }
    });
    let mut error: Option<Retained<NSError>> = None;
    coordinator.coordinateWritingItemAtURL_options_error_byAccessor(
        &url,
        NSFileCoordinatorWritingOptions(0),
        Some(&mut error),
        &block,
    );
    if let Some(error) = error {
        return Err(format!("iCloud 协调写入失败：{error}"));
    }
    let outcome = result
        .lock()
        .map_err(|_| "iCloud 协调状态不可用".to_string())?
        .take()
        .unwrap_or_else(|| Err("iCloud 协调写入未返回结果".to_string()));
    outcome
}
