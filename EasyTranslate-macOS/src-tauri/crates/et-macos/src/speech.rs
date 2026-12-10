//! 朗读：NSSpeechSynthesizer（按语言挑选系统语音）。
#![allow(deprecated)]
//!
//! 只在主线程调用；AppKit 语音对象保存在主线程的 thread-local 中，避免跨线程访问。

use objc2::rc::Retained;
use objc2::AnyThread;
use objc2_app_kit::NSSpeechSynthesizer;
use objc2_foundation::NSString;
use std::cell::RefCell;

thread_local! {
    static SYNTH: RefCell<Option<Retained<NSSpeechSynthesizer>>> = const { RefCell::new(None) };
}

fn locale_for(lang: &str) -> &'static str {
    match lang {
        "zh-Hans" | "zh-CN" | "zh" => "zh-CN",
        "zh-Hant" | "zh-TW" => "zh-TW",
        "ja" => "ja-JP",
        "ko" => "ko-KR",
        "fr" => "fr-FR",
        "de" => "de-DE",
        "es" => "es-ES",
        "ru" => "ru-RU",
        _ => "en-US",
    }
}

/// 在系统语音里找到匹配语言的标识，例如 `com.apple.voice.compact.zh-CN.Tingting`。
fn voice_for(lang: &str) -> Option<Retained<NSString>> {
    let locale = locale_for(lang);
    let needle = format!(".{locale}.");
    let voices = NSSpeechSynthesizer::availableVoices();
    for voice in voices.iter() {
        let name = voice.to_string();
        if name.contains(&needle) {
            return Some(voice);
        }
    }
    None
}

/// 朗读文本；`lang` 传 v3 的语言代码（zh-Hans / en / ja …）。
pub fn speak(text: &str, lang: &str) {
    let trimmed: String = text.chars().take(1000).collect();
    if trimmed.trim().is_empty() {
        return;
    }
    SYNTH.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            // SAFETY: 仅在主线程创建并使用 AppKit 对象
            let synth = NSSpeechSynthesizer::initWithVoice(NSSpeechSynthesizer::alloc(), None);
            let Some(synth) = synth else { return };
            *slot = Some(synth);
        }
        let Some(synth) = slot.as_ref() else { return };
        if let Some(voice) = voice_for(lang) {
            synth.setVoice(Some(&voice));
        }
        synth.startSpeakingString(&NSString::from_str(&trimmed));
    });
}

pub fn stop() {
    SYNTH.with(|cell| {
        if let Some(synth) = cell.borrow().as_ref() {
            synth.stopSpeaking();
        }
    });
}

pub fn is_speaking() -> bool {
    SYNTH.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|synth| synth.isSpeaking())
            .unwrap_or(false)
    })
}
