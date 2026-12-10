//! 语言检测与目标语言推断（1:1 移植 v3 `src/core/language.js`）。

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Language {
    pub code: &'static str,
    pub name: &'static str,
}

pub const LANGUAGES: [Language; 9] = [
    Language {
        code: "zh-Hans",
        name: "中文",
    },
    Language {
        code: "en",
        name: "英语",
    },
    Language {
        code: "ja",
        name: "日语",
    },
    Language {
        code: "ko",
        name: "韩语",
    },
    Language {
        code: "fr",
        name: "法语",
    },
    Language {
        code: "de",
        name: "德语",
    },
    Language {
        code: "es",
        name: "西班牙语",
    },
    Language {
        code: "ru",
        name: "俄语",
    },
    Language {
        code: "zh-Hant",
        name: "繁体中文",
    },
];

pub fn language_name(code: &str) -> String {
    if code.is_empty() {
        return String::new();
    }
    if let Some(l) = LANGUAGES.iter().find(|l| l.code == code) {
        return l.name.to_string();
    }
    if code.starts_with("zh") {
        return "中文".to_string();
    }
    code.to_string()
}

/// 本地快速检测：只区分 中 / 日 / 韩 / 英，其它语言交给翻译接口。
pub fn detect_language(text: &str) -> &'static str {
    if text.trim().is_empty() {
        return "en";
    }
    let mut kana = 0u32;
    let mut han = 0u32;
    let mut hangul = 0u32;
    let mut latin = 0u32;
    for ch in text.chars() {
        let c = ch as u32;
        if (0x3040..=0x30ff).contains(&c) || (0x31f0..=0x31ff).contains(&c) {
            kana += 1;
        } else if (0x4e00..=0x9fff).contains(&c) || (0x3400..=0x4dbf).contains(&c) {
            han += 1;
        } else if (0xac00..=0xd7af).contains(&c) || (0x1100..=0x11ff).contains(&c) {
            hangul += 1;
        } else if (65..=90).contains(&c) || (97..=122).contains(&c) {
            latin += 1;
        }
    }
    if kana > 0 {
        return "ja";
    }
    if hangul > 0 && hangul >= han {
        return "ko";
    }
    let total = (han + latin + hangul).max(1);
    if (han as f64) / (total as f64) > 0.2 {
        "zh-Hans"
    } else {
        "en"
    }
}

pub fn is_chinese(code: &str) -> bool {
    code.starts_with("zh")
}

#[derive(Debug, Clone)]
pub struct TargetOptions<'a> {
    pub preferred_foreign: &'a str,
    pub requested: &'a str,
}

impl Default for TargetOptions<'_> {
    fn default() -> Self {
        Self {
            preferred_foreign: "en",
            requested: "auto",
        }
    }
}

/// 源语言为中文 → 用户设置的「中文译入」语言；其它语言 → 中文。
pub fn resolve_target(source: &str, opts: TargetOptions<'_>) -> &'static str {
    let preferred: &'static str = match opts.preferred_foreign {
        "en" => "en",
        "ja" => "ja",
        "ko" => "ko",
        "fr" => "fr",
        "de" => "de",
        "es" => "es",
        "ru" => "ru",
        _ => "en",
    };
    let requested = opts.requested;
    if !requested.is_empty() && requested != "auto" {
        let req: &'static str = match requested {
            "zh-Hans" => "zh-Hans",
            "zh-Hant" => "zh-Hant",
            "en" => "en",
            "ja" => "ja",
            "ko" => "ko",
            "fr" => "fr",
            "de" => "de",
            "es" => "es",
            "ru" => "ru",
            _ => "zh-Hans",
        };
        if req == source {
            return if is_chinese(source) {
                preferred
            } else {
                "zh-Hans"
            };
        }
        return req;
    }
    if is_chinese(source) {
        preferred
    } else {
        "zh-Hans"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_and_resolve() {
        assert_eq!(detect_language("你好世界"), "zh-Hans");
        assert_eq!(detect_language("hello world"), "en");
        assert_eq!(detect_language("こんにちは"), "ja");
        assert_eq!(detect_language("안녕하세요"), "ko");
        assert_eq!(resolve_target("zh-Hans", TargetOptions::default()), "en");
        assert_eq!(
            resolve_target(
                "zh-Hans",
                TargetOptions {
                    preferred_foreign: "ja",
                    requested: "auto"
                }
            ),
            "ja"
        );
        assert_eq!(resolve_target("en", TargetOptions::default()), "zh-Hans");
        assert_eq!(
            resolve_target(
                "en",
                TargetOptions {
                    preferred_foreign: "en",
                    requested: "en"
                }
            ),
            "zh-Hans"
        );
        assert_eq!(
            resolve_target(
                "en",
                TargetOptions {
                    preferred_foreign: "en",
                    requested: "fr"
                }
            ),
            "fr"
        );
        assert_eq!(language_name("zh-Hans"), "中文");
        assert_eq!(language_name("xx"), "xx");
    }
}
