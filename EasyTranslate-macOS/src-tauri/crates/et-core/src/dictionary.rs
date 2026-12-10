//! 词典解析：有道 jsonapi 数据整理为界面结构（1:1 移植 v3 `electron/dictionary.js`）。

use lru::LruCache;
use serde::Serialize;
use serde_json::Value;
use std::num::NonZeroUsize;
use std::sync::Mutex;

pub const ENDPOINT: &str = "https://dict.youdao.com/jsonapi";
pub const VOICE: &str = "https://dict.youdao.com/dictvoice";
pub const CACHE_LIMIT: usize = 200;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Phonetic {
    pub label: String,
    pub text: String,
    pub audio: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Definition {
    pub pos: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub link: bool,
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WordForm {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SynonymGroup {
    pub pos: String,
    pub words: Vec<String>,
    pub tran: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Phrase {
    pub text: String,
    pub tran: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Example {
    pub src: String,
    pub tran: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DictionaryEntry {
    pub word: String,
    pub phonetics: Vec<Phonetic>,
    pub defs: Vec<Definition>,
    pub exams: Vec<String>,
    pub forms: Vec<WordForm>,
    pub synonyms: Vec<SynonymGroup>,
    pub phrases: Vec<Phrase>,
    pub examples: Vec<Example>,
}

/// 是否值得查词：英文 ≤ 3 个单词，或中文 ≤ 6 个字，且不含句子标点。
pub fn is_lookup_candidate(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || t.chars().count() > 40 {
        return false;
    }
    let is_ascii_word_char = |c: char| c.is_ascii_alphabetic() || c == '\'' || c == '’' || c == '-';
    let words: Vec<&str> = t.split_whitespace().collect();
    if !words.is_empty()
        && words.len() <= 3
        && words
            .iter()
            .all(|w| !w.is_empty() && w.chars().all(is_ascii_word_char))
        && t.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
    {
        return true;
    }
    let count = t.chars().count();
    (1..=6).contains(&count) && t.chars().all(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// 递归提取有道数据结构里的文本（字符串 / 数组 / `{"#text": ...}`）。
pub fn text_of(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().map(text_of).collect(),
        Value::Object(obj) => obj.get("#text").map(text_of).unwrap_or_default(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// 把 "adj. 显著的；重要的" 拆成词性与释义。
pub fn split_pos(line: &str) -> (String, String) {
    let trimmed = line.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.is_empty() {
        return (String::new(), String::new());
    }
    // [缩写] 形式
    if chars[0] == '[' {
        if let Some(end) = chars.iter().position(|&c| c == ']') {
            let pos: String = chars[..=end].iter().collect();
            let rest: String = chars[end + 1..].iter().collect();
            return (pos, rest.trim().to_string());
        }
    }
    // 字母 + '.'，可带 " & xxx."
    let mut i = 0;
    while i < chars.len() && chars[i].is_ascii_alphabetic() {
        i += 1;
    }
    if i > 0 && i < chars.len() && chars[i] == '.' {
        let mut end = i + 1;
        // 处理 "adj. & adv."
        let rest: String = chars[end..].iter().collect();
        if let Some(after) = rest.strip_prefix(" & ") {
            let mut j = 0;
            let after_chars: Vec<char> = after.chars().collect();
            while j < after_chars.len() && after_chars[j].is_ascii_alphabetic() {
                j += 1;
            }
            if j > 0 && j < after_chars.len() && after_chars[j] == '.' {
                let consumed: String = after_chars[..=j].iter().collect();
                let pos: String =
                    format!("{} & {consumed}", chars[..=i].iter().collect::<String>());
                let remainder: String = after_chars[j + 1..].iter().collect();
                return (pos, remainder.trim().to_string());
            }
        }
        let pos: String = chars[..end].iter().collect();
        end = end.min(chars.len());
        let remainder: String = chars[end..].iter().collect();
        return (pos.trim().to_string(), remainder.trim().to_string());
    }
    (String::new(), trimmed.to_string())
}

fn s_of(value: &Value, key: &str) -> String {
    value.get(key).map(text_of).unwrap_or_default()
}

/// 把有道返回的原始数据整理成界面需要的结构；没有有效词条时返回 None。
pub fn parse_youdao(data: &Value, query: &str) -> Option<DictionaryEntry> {
    if !data.is_object() {
        return None;
    }
    let mut out = DictionaryEntry {
        word: query.to_string(),
        phonetics: Vec::new(),
        defs: Vec::new(),
        exams: Vec::new(),
        forms: Vec::new(),
        synonyms: Vec::new(),
        phrases: Vec::new(),
        examples: Vec::new(),
    };

    if let Some(ec) = data
        .get("ec")
        .and_then(|v| v.get("word"))
        .and_then(|v| v.get(0))
    {
        let word = text_of(
            ec.get("return-phrase")
                .and_then(|v| v.get("l"))
                .and_then(|v| v.get("i"))
                .unwrap_or(&Value::Null),
        );
        if !word.is_empty() {
            out.word = word.clone();
        }
        let uk = s_of(ec, "ukphone");
        if !uk.is_empty() {
            out.phonetics.push(Phonetic {
                label: "英".into(),
                text: uk,
                audio: format!(
                    "{VOICE}?audio={}&type=1",
                    crate::codec::url_encode(&out.word)
                ),
            });
        }
        let us = s_of(ec, "usphone");
        if !us.is_empty() {
            out.phonetics.push(Phonetic {
                label: "美".into(),
                text: us,
                audio: format!(
                    "{VOICE}?audio={}&type=2",
                    crate::codec::url_encode(&out.word)
                ),
            });
        }
        if let Some(trs) = ec.get("trs").and_then(Value::as_array) {
            for tr in trs {
                if let Some(inner) = tr.get("tr").and_then(Value::as_array) {
                    for t in inner {
                        if let Some(lines) = t
                            .get("l")
                            .and_then(|l| l.get("i"))
                            .and_then(Value::as_array)
                        {
                            for line in lines {
                                if let Value::String(s) = line {
                                    let s = s.trim();
                                    if !s.is_empty() {
                                        let (pos, text) = split_pos(s);
                                        out.defs.push(Definition {
                                            pos,
                                            text,
                                            note: None,
                                            link: false,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(wfs) = ec.get("wfs").and_then(Value::as_array) {
            for w in wfs {
                let wf = w.get("wf").unwrap_or(&Value::Null);
                let name = s_of(wf, "name");
                let value = s_of(wf, "value");
                if !name.is_empty() && !value.is_empty() {
                    out.forms.push(WordForm { name, value });
                }
            }
        }
        if let Some(exams) = data
            .get("ec")
            .and_then(|v| v.get("exam_type"))
            .and_then(Value::as_array)
        {
            out.exams = exams.iter().take(8).map(text_of).collect();
        }
    }

    if let Some(ce) = data
        .get("ce")
        .and_then(|v| v.get("word"))
        .and_then(|v| v.get(0))
    {
        let word = text_of(
            ce.get("return-phrase")
                .and_then(|v| v.get("l"))
                .and_then(|v| v.get("i"))
                .unwrap_or(&Value::Null),
        );
        if !word.is_empty() {
            out.word = word;
        }
        let phone = s_of(ce, "phone");
        if !phone.is_empty() {
            out.phonetics.push(Phonetic {
                label: "拼音".into(),
                text: phone,
                audio: String::new(),
            });
        }
        if let Some(trs) = ce.get("trs").and_then(Value::as_array) {
            for tr in trs {
                if let Some(inner) = tr.get("tr").and_then(Value::as_array) {
                    for t in inner {
                        let l = t.get("l").unwrap_or(&Value::Null);
                        let text = text_of(l.get("i").unwrap_or(&Value::Null))
                            .trim()
                            .to_string();
                        if text.is_empty() {
                            continue;
                        }
                        let pos = s_of(l, "pos");
                        let note = strip_tags(&s_of(l, "#tran"))
                            .trim_end_matches('；')
                            .trim()
                            .to_string();
                        out.defs.push(Definition {
                            pos,
                            text,
                            note: if note.is_empty() { None } else { Some(note) },
                            link: true,
                        });
                    }
                }
            }
        }
    }

    if let Some(synos) = data
        .get("syno")
        .and_then(|v| v.get("synos"))
        .and_then(Value::as_array)
    {
        for s in synos {
            let syno = s.get("syno").unwrap_or(&Value::Null);
            let words: Vec<String> = syno
                .get("ws")
                .and_then(Value::as_array)
                .map(|ws| {
                    ws.iter()
                        .map(|w| text_of(w.get("w").unwrap_or(&Value::Null)))
                        .filter(|w| !w.is_empty())
                        .take(8)
                        .collect()
                })
                .unwrap_or_default();
            if !words.is_empty() {
                out.synonyms.push(SynonymGroup {
                    pos: s_of(syno, "pos"),
                    words,
                    tran: s_of(syno, "tran"),
                });
            }
        }
    }

    if let Some(phrs) = data
        .get("phrs")
        .and_then(|v| v.get("phrs"))
        .and_then(Value::as_array)
    {
        for p in phrs.iter().take(5) {
            let phr = p.get("phr").unwrap_or(&Value::Null);
            let text = text_of(
                phr.get("headword")
                    .and_then(|v| v.get("l"))
                    .and_then(|v| v.get("i"))
                    .unwrap_or(&Value::Null),
            );
            let tran = text_of(
                phr.get("trs")
                    .and_then(|v| v.get(0))
                    .and_then(|v| v.get("tr"))
                    .and_then(|v| v.get("l"))
                    .and_then(|v| v.get("i"))
                    .unwrap_or(&Value::Null),
            );
            if !text.is_empty() {
                out.phrases.push(Phrase { text, tran });
            }
        }
    }

    if let Some(pairs) = data
        .get("blng_sents_part")
        .and_then(|v| v.get("sentence-pair"))
        .and_then(Value::as_array)
    {
        for s in pairs.iter().take(2) {
            let raw = s
                .get("sentence-eng")
                .or_else(|| s.get("sentence"))
                .map(text_of)
                .unwrap_or_default();
            let src = strip_tags(&raw);
            if !src.is_empty() {
                out.examples.push(Example {
                    src,
                    tran: strip_tags(&s_of(s, "sentence-translation")),
                });
            }
        }
    }

    // 没有标准释义时，用网络释义兜底
    if out.defs.is_empty() {
        let values: Vec<String> = data
            .get("web_trans")
            .and_then(|v| v.get("web-translation"))
            .and_then(|v| v.get(0))
            .and_then(|v| v.get("trans"))
            .and_then(Value::as_array)
            .map(|trans| {
                trans
                    .iter()
                    .map(|t| text_of(t.get("value").unwrap_or(&Value::Null)))
                    .filter(|s| !s.is_empty())
                    .take(4)
                    .collect()
            })
            .unwrap_or_default();
        if !values.is_empty() {
            out.defs.push(Definition {
                pos: "网络".into(),
                text: values.join("；"),
                note: None,
                link: false,
            });
        }
    }

    if out.defs.is_empty() && out.synonyms.is_empty() {
        return None;
    }
    Some(out)
}

/// 查词缓存（LRU）；网络请求由调用方完成。
pub struct DictionaryCache {
    inner: Mutex<LruCache<String, Option<DictionaryEntry>>>,
}

impl Default for DictionaryCache {
    fn default() -> Self {
        Self::new(CACHE_LIMIT)
    }
}

impl DictionaryCache {
    pub fn new(capacity: usize) -> Self {
        let cap = NonZeroUsize::new(capacity.max(1)).unwrap();
        Self {
            inner: Mutex::new(LruCache::new(cap)),
        }
    }

    pub fn get(&self, query: &str) -> Option<Option<DictionaryEntry>> {
        let key = query.to_lowercase();
        self.inner.lock().ok()?.get(&key).cloned()
    }

    pub fn put(&self, query: &str, entry: Option<DictionaryEntry>) {
        let key = query.to_lowercase();
        if let Ok(mut cache) = self.inner.lock() {
            cache.put(key, entry);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn candidates() {
        assert!(is_lookup_candidate("significant"));
        assert!(is_lookup_candidate("take off"));
        assert!(is_lookup_candidate("重要"));
        assert!(!is_lookup_candidate("This is a full sentence."));
        assert!(!is_lookup_candidate("今天天气很好我们出去玩吧"));
        assert!(!is_lookup_candidate(""));
    }

    #[test]
    fn split_pos_lines() {
        assert_eq!(
            split_pos("adj. 显著的；重要的"),
            ("adj.".to_string(), "显著的；重要的".to_string())
        );
        assert_eq!(split_pos("无词性"), (String::new(), "无词性".to_string()));
        assert_eq!(
            split_pos("[名] 东西"),
            ("[名]".to_string(), "东西".to_string())
        );
        assert_eq!(
            split_pos("adj. & adv. 好的"),
            ("adj. & adv.".to_string(), "好的".to_string())
        );
    }

    #[test]
    fn parses_english_entry() {
        let data = json!({
            "ec": {
                "exam_type": ["CET4"],
                "word": [{
                    "ukphone": "a",
                    "usphone": "b",
                    "trs": [{ "tr": [{ "l": { "i": ["adj. 显著的"] } }] }],
                    "wfs": [{ "wf": { "name": "比较级", "value": "more x" } }],
                    "return-phrase": { "l": { "i": "significant" } }
                }]
            },
            "syno": { "synos": [{ "syno": { "pos": "adj.", "ws": [{ "w": "important" }], "tran": "重要的" } }] },
            "phrs": { "phrs": [{ "phr": { "headword": { "l": { "i": "significant other" } }, "trs": [{ "tr": { "l": { "i": "重要他人" } } }] } }] },
            "blng_sents_part": { "sentence-pair": [{ "sentence-eng": "A <b>significant</b> change.", "sentence-translation": "重大变化。" }] }
        });
        let d = parse_youdao(&data, "significant").unwrap();
        assert_eq!(d.phonetics.len(), 2);
        assert!(d.phonetics[1].audio.contains("type=2"));
        assert_eq!(d.defs[0].pos, "adj.");
        assert_eq!(d.defs[0].text, "显著的");
        assert_eq!(d.synonyms[0].words[0], "important");
        assert_eq!(d.phrases[0].tran, "重要他人");
        assert_eq!(d.examples[0].src, "A significant change.");
        assert_eq!(d.forms[0].name, "比较级");
    }

    #[test]
    fn parses_chinese_and_rejects_empty() {
        let data = json!({
            "ce": { "word": [{ "phone": "zhòng yào", "trs": [{ "tr": [{ "l": { "pos": "n.", "i": ["", { "#text": "importance" }], "#tran": "重要性；" } }] }] }] }
        });
        let d = parse_youdao(&data, "重要").unwrap();
        assert_eq!(d.phonetics[0].text, "zhòng yào");
        assert_eq!(d.defs[0].pos, "n.");
        assert_eq!(d.defs[0].text, "importance");
        assert_eq!(d.defs[0].note.as_deref(), Some("重要性"));
        assert!(d.defs[0].link);
        assert!(parse_youdao(&json!({}), "x").is_none());
    }

    #[test]
    fn cache_hits() {
        let cache = DictionaryCache::new(2);
        assert!(cache.get("hello").is_none());
        cache.put("Hello", None);
        assert!(cache.get("hello").is_some());
    }
}
