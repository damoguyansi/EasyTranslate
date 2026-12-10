//! 全局快捷键：按设置注册、冲突检测、录制期间暂停/恢复。

use crate::state::AppState;
use serde_json::Value;
use std::collections::HashMap;
use std::str::FromStr;
use tauri::AppHandle;
use tauri::Manager;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

pub const ACTIONS: [&str; 3] = ["toggle", "selection", "capture"];

/// 校验 `CommandOrControl+Shift+T` 形式：至少一个修饰键 + 一个普通键。
pub fn is_valid_accelerator(acc: &str) -> bool {
    let trimmed = acc.trim();
    if trimmed.is_empty() {
        return false;
    }
    let parts: Vec<&str> = trimmed.split('+').collect();
    if parts.iter().any(|p| p.is_empty()) {
        return false;
    }
    if Shortcut::from_str(trimmed).is_err() {
        return false;
    }
    let modifiers = [
        "Command",
        "Cmd",
        "Control",
        "Ctrl",
        "CommandOrControl",
        "CmdOrCtrl",
        "CmdOrControl",
        "Alt",
        "Option",
        "AltGr",
        "Shift",
        "Super",
        "Meta",
    ];
    let mods = parts
        .iter()
        .filter(|p| modifiers.iter().any(|m| m.eq_ignore_ascii_case(p)))
        .count();
    let keys = parts.len() - mods;
    let is_function = keys == 1 && whole_key_is_function(parts.last().copied().unwrap_or(""));
    keys == 1 && (mods >= 1 || is_function)
}

fn whole_key_is_function(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    if let Some(n) = upper.strip_prefix('F') {
        return n
            .parse::<u8>()
            .map(|v| (1..=24).contains(&v))
            .unwrap_or(false);
    }
    false
}

/// 重新注册全部快捷键，返回注册失败的动作名。
pub fn apply(app: &AppHandle, shortcuts: &Value) -> Vec<String> {
    let _ = app.global_shortcut().unregister_all();
    let mut map: HashMap<Shortcut, String> = HashMap::new();
    let mut failed = Vec::new();

    for action in ACTIONS {
        let acc = shortcuts
            .get(action)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if acc.is_empty() {
            continue;
        }
        if !is_valid_accelerator(acc) {
            failed.push(action.to_string());
            continue;
        }
        match app.global_shortcut().register(acc) {
            Ok(()) => match Shortcut::from_str(acc) {
                Ok(shortcut) => {
                    map.insert(shortcut, action.to_string());
                }
                Err(_) => failed.push(action.to_string()),
            },
            Err(_) => failed.push(action.to_string()),
        }
    }

    if let Some(state) = app.try_state::<AppState>() {
        if let Ok(mut actions) = state.shortcut_actions.lock() {
            *actions = map;
        }
    }
    failed
}

pub fn suspend(app: &AppHandle) {
    let _ = app.global_shortcut().unregister_all();
}

pub fn resume(app: &AppHandle) -> Vec<String> {
    let shortcuts = app
        .try_state::<AppState>()
        .map(|s| {
            s.settings()
                .get("shortcuts")
                .cloned()
                .unwrap_or(Value::Null)
        })
        .unwrap_or(Value::Null);
    apply(app, &shortcuts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accelerator_validation() {
        assert!(is_valid_accelerator("CommandOrControl+Shift+T"));
        assert!(is_valid_accelerator("F5"));
        assert!(!is_valid_accelerator("T"));
        assert!(!is_valid_accelerator("Shift+"));
        assert!(!is_valid_accelerator(""));
        assert!(!is_valid_accelerator("CommandOrControl+Nope"));
    }
}
