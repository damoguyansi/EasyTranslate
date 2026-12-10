//! 数据格式互转：JSON / YAML / TOML / CSV。

use crate::error::{CoreError, CoreResult};
use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DataFormat {
    Json,
    Yaml,
    Toml,
    Csv,
    Xml,
}

impl DataFormat {
    pub fn parse(name: &str) -> CoreResult<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "json" => Ok(Self::Json),
            "yaml" | "yml" => Ok(Self::Yaml),
            "toml" => Ok(Self::Toml),
            "csv" => Ok(Self::Csv),
            "xml" => Ok(Self::Xml),
            other => Err(CoreError::invalid(format!("不支持的格式：{other}"))),
        }
    }
}

pub fn detect(text: &str) -> DataFormat {
    let trimmed = text.trim_start();
    if trimmed.starts_with('<') {
        return DataFormat::Xml;
    }
    if trimmed.starts_with('{') {
        return DataFormat::Json;
    }
    if trimmed.starts_with('[') {
        // `[[table]]` / `[table]` 是 TOML；`[1, 2]` / `[{...}]` 是 JSON 数组
        let first = trimmed.lines().next().unwrap_or("").trim();
        let is_toml_table = first.starts_with("[[")
            || (first.starts_with('[')
                && first.ends_with(']')
                && !first.contains(',')
                && !first.contains('"')
                && !first.contains(':'));
        return if is_toml_table {
            DataFormat::Toml
        } else {
            DataFormat::Json
        };
    }
    let mut toml_score = 0;
    let mut yaml_score = 0;
    for line in trimmed.lines().take(20) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if (line.starts_with('[') && line.ends_with(']')) || line.contains(" = ") {
            toml_score += 2;
        } else if line.contains(": ") && !line.contains('{') {
            yaml_score += 1;
        }
    }
    if toml_score > yaml_score {
        return DataFormat::Toml;
    }
    if yaml_score > 0 {
        return DataFormat::Yaml;
    }
    if trimmed.lines().count() > 1
        && trimmed
            .lines()
            .next()
            .map(|l| l.contains(','))
            .unwrap_or(false)
    {
        return DataFormat::Csv;
    }
    DataFormat::Json
}

fn scalar_to_cell(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn serialize_csv(value: &Value) -> CoreResult<String> {
    let rows = value
        .as_array()
        .ok_or_else(|| CoreError::invalid("CSV 导出需要顶层为数组"))?;
    if rows.is_empty() {
        return Ok(String::new());
    }
    if rows.iter().any(|row| !row.is_object()) {
        return Err(CoreError::invalid("CSV 导出需要数组元素为对象"));
    }
    let mut columns: Vec<String> = Vec::new();
    for row in rows {
        for key in row.as_object().map(|o| o.keys()).into_iter().flatten() {
            if !columns.iter().any(|c| c == key) {
                columns.push(key.clone());
            }
        }
    }
    let mut writer = csv::WriterBuilder::new().from_writer(Vec::new());
    writer
        .write_record(&columns)
        .map_err(|e| CoreError::msg(e.to_string()))?;
    for row in rows {
        let object = row.as_object().unwrap();
        let record: Vec<String> = columns
            .iter()
            .map(|column| object.get(column).map(scalar_to_cell).unwrap_or_default())
            .collect();
        writer
            .write_record(&record)
            .map_err(|e| CoreError::msg(e.to_string()))?;
    }
    let bytes = writer
        .into_inner()
        .map_err(|e| CoreError::msg(e.to_string()))?;
    String::from_utf8(bytes).map_err(|_| CoreError::msg("CSV 编码失败"))
}

fn parse_csv(text: &str) -> CoreResult<Value> {
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(text.as_bytes());
    let headers = reader
        .headers()
        .map_err(|e| CoreError::invalid(format!("CSV 表头无效：{e}")))?
        .clone();
    if headers.is_empty() {
        return Err(CoreError::invalid("CSV 缺少表头"));
    }
    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record.map_err(|e| CoreError::invalid(format!("CSV 行解析失败：{e}")))?;
        let mut object = Map::new();
        for (index, field) in record.iter().enumerate() {
            let key = headers.get(index).unwrap_or("").to_string();
            if key.is_empty() {
                continue;
            }
            object.insert(key, Value::String(field.to_string()));
        }
        rows.push(Value::Object(object));
    }
    Ok(Value::Array(rows))
}

pub fn parse(text: &str, format: DataFormat) -> CoreResult<Value> {
    match format {
        DataFormat::Json => {
            serde_json::from_str(text).map_err(|e| CoreError::invalid(e.to_string()))
        }
        DataFormat::Yaml => serde_yaml_ng::from_str::<Value>(text)
            .map_err(|e| CoreError::invalid(format!("YAML 解析失败：{e}"))),
        DataFormat::Toml => {
            let value: toml::Value = toml::from_str(text)
                .map_err(|e| CoreError::invalid(format!("TOML 解析失败：{e}")))?;
            serde_json::to_value(value).map_err(|e| CoreError::invalid(e.to_string()))
        }
        DataFormat::Csv => parse_csv(text),
        DataFormat::Xml => parse_xml(text),
    }
}

pub fn serialize(value: &Value, format: DataFormat) -> CoreResult<String> {
    match format {
        DataFormat::Json => {
            serde_json::to_string_pretty(value).map_err(|e| CoreError::msg(e.to_string()))
        }
        DataFormat::Yaml => serde_yaml_ng::to_string(value)
            .map_err(|e| CoreError::msg(format!("YAML 生成失败：{e}"))),
        DataFormat::Toml => {
            let toml_value = toml::Value::try_from(value)
                .map_err(|e| CoreError::invalid(format!("TOML 仅支持对象作为根节点：{e}")))?;
            toml::to_string(&toml_value).map_err(|e| CoreError::msg(format!("TOML 生成失败：{e}")))
        }
        DataFormat::Csv => serialize_csv(value),
        DataFormat::Xml => serialize_xml(value),
    }
}

/* ---------------- XML ---------------- */

fn element_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for (index, ch) in name.chars().enumerate() {
        let valid = ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.';
        if valid && !(index == 0 && ch.is_ascii_digit()) {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "item".to_string()
    } else {
        out
    }
}

fn scalar_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn write_xml_element(
    writer: &mut quick_xml::Writer<Vec<u8>>,
    name: &str,
    value: &Value,
) -> CoreResult<()> {
    let name = element_name(name);
    match value {
        Value::Array(items) => {
            for item in items {
                write_xml_element(writer, &name, item)?;
            }
        }
        Value::Object(map) => {
            writer
                .write_event(quick_xml::events::Event::Start(
                    quick_xml::events::BytesStart::new(name.clone()),
                ))
                .map_err(|e| CoreError::msg(e.to_string()))?;
            for (key, child) in map {
                write_xml_element(writer, key, child)?;
            }
            writer
                .write_event(quick_xml::events::Event::End(
                    quick_xml::events::BytesEnd::new(name),
                ))
                .map_err(|e| CoreError::msg(e.to_string()))?;
        }
        scalar => {
            writer
                .write_event(quick_xml::events::Event::Start(
                    quick_xml::events::BytesStart::new(name.clone()),
                ))
                .map_err(|e| CoreError::msg(e.to_string()))?;
            writer
                .write_event(quick_xml::events::Event::Text(
                    quick_xml::events::BytesText::new(&scalar_text(scalar)),
                ))
                .map_err(|e| CoreError::msg(e.to_string()))?;
            writer
                .write_event(quick_xml::events::Event::End(
                    quick_xml::events::BytesEnd::new(name),
                ))
                .map_err(|e| CoreError::msg(e.to_string()))?;
        }
    }
    Ok(())
}

fn serialize_xml(value: &Value) -> CoreResult<String> {
    let mut writer = quick_xml::Writer::new_with_indent(Vec::new(), b' ', 2);
    writer
        .write_event(quick_xml::events::Event::Decl(
            quick_xml::events::BytesDecl::new("1.0", Some("UTF-8"), None),
        ))
        .map_err(|e| CoreError::msg(e.to_string()))?;
    match value {
        Value::Object(map) => {
            // 统一包一层 <root>，保证 XML 只有一个根节点
            writer
                .write_event(quick_xml::events::Event::Start(
                    quick_xml::events::BytesStart::new("root"),
                ))
                .map_err(|e| CoreError::msg(e.to_string()))?;
            for (key, child) in map {
                write_xml_element(&mut writer, key, child)?;
            }
            writer
                .write_event(quick_xml::events::Event::End(
                    quick_xml::events::BytesEnd::new("root"),
                ))
                .map_err(|e| CoreError::msg(e.to_string()))?;
        }
        Value::Array(items) => {
            writer
                .write_event(quick_xml::events::Event::Start(
                    quick_xml::events::BytesStart::new("root"),
                ))
                .map_err(|e| CoreError::msg(e.to_string()))?;
            for item in items {
                write_xml_element(&mut writer, "item", item)?;
            }
            writer
                .write_event(quick_xml::events::Event::End(
                    quick_xml::events::BytesEnd::new("root"),
                ))
                .map_err(|e| CoreError::msg(e.to_string()))?;
        }
        other => write_xml_element(&mut writer, "root", other)?,
    }
    String::from_utf8(writer.into_inner()).map_err(|_| CoreError::msg("XML 编码失败"))
}

struct XmlNode {
    name: String,
    attributes: Map<String, Value>,
    children: Map<String, Value>,
    text: String,
}

impl XmlNode {
    fn new(name: String) -> Self {
        Self {
            name,
            attributes: Map::new(),
            children: Map::new(),
            text: String::new(),
        }
    }

    fn into_value(self) -> Value {
        let has_children = !self.children.is_empty();
        let attrs = self.attributes;
        let text = self.text.trim().to_string();
        if !has_children && attrs.is_empty() {
            return Value::String(text);
        }
        let mut object = Map::new();
        for (key, value) in attrs {
            object.insert(format!("@{key}"), value);
        }
        if !text.is_empty() {
            object.insert("#text".to_string(), Value::String(text));
        }
        for (key, value) in self.children {
            object.insert(key, value);
        }
        Value::Object(object)
    }
}

fn insert_child(parent: &mut XmlNode, child: XmlNode) {
    let key = child.name.clone();
    let value = child.into_value();
    match parent.children.get_mut(&key) {
        Some(Value::Array(items)) => items.push(value),
        Some(existing) => {
            let first = std::mem::replace(existing, Value::Null);
            parent
                .children
                .insert(key, Value::Array(vec![first, value]));
        }
        None => {
            parent.children.insert(key, value);
        }
    }
}

fn parse_xml(text: &str) -> CoreResult<Value> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;
    loop {
        match reader
            .read_event()
            .map_err(|e| CoreError::invalid(format!("XML 解析失败：{e}")))?
        {
            Event::Start(start) => {
                let name = start.name().as_ref().to_string();
                let mut node = XmlNode::new(name);
                for attribute in start.attributes() {
                    let attribute =
                        attribute.map_err(|e| CoreError::invalid(format!("XML 属性无效：{e}")))?;
                    let key = attribute.key.as_ref().to_string();
                    let value = attribute
                        .normalized_value(quick_xml::XmlVersion::Explicit1_0)
                        .unwrap_or_default()
                        .to_string();
                    node.attributes.insert(key, Value::String(value));
                }
                stack.push(node);
            }
            Event::Text(chunk) => {
                let value = quick_xml::escape::unescape(&chunk.into_inner())
                    .map_err(|e| CoreError::invalid(format!("XML 文本无效：{e}")))?
                    .to_string();
                if let Some(node) = stack.last_mut() {
                    node.text.push_str(&value);
                }
            }
            Event::CData(chunk) => {
                let value = chunk.into_inner();
                if let Some(node) = stack.last_mut() {
                    node.text.push_str(&value);
                }
            }
            Event::End(_) => {
                let node = stack
                    .pop()
                    .ok_or_else(|| CoreError::invalid("XML 结构不完整"))?;
                match stack.last_mut() {
                    Some(parent) => insert_child(parent, node),
                    None => {
                        if root.is_some() {
                            return Err(CoreError::invalid("XML 只能有一个根节点"));
                        }
                        root = Some(node);
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err(CoreError::invalid("XML 结构不完整"));
    }
    let node = root.ok_or_else(|| CoreError::invalid("XML 内容为空"))?;
    // 单个根节点：直接返回其内容，便于与 JSON 往返
    let value = node.into_value();
    Ok(match value {
        Value::Object(mut map) if map.len() == 1 => {
            let key = map.keys().next().cloned().unwrap_or_default();
            if ["@", "#"].iter().any(|prefix| key.starts_with(prefix)) {
                Value::Object(map)
            } else {
                map.remove(&key).unwrap_or(Value::Null)
            }
        }
        other => other,
    })
}

/// 跨格式转换：解析 `from` 后按 `to` 输出。
pub fn convert(text: &str, from: DataFormat, to: DataFormat) -> CoreResult<String> {
    let value = parse(text, from)?;
    serialize(&value, to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn yaml_round_trip() {
        let value = json!({ "name": "EasyTranslate", "features": ["翻译", "JSON"], "count": 3 });
        let yaml = serialize(&value, DataFormat::Yaml).unwrap();
        assert!(yaml.contains("name: EasyTranslate"));
        assert_eq!(parse(&yaml, DataFormat::Yaml).unwrap(), value);
        assert_eq!(detect(&yaml), DataFormat::Yaml);
    }

    #[test]
    fn toml_round_trip_and_root_check() {
        let value = json!({ "name": "et", "owner": { "name": "demo" }, "ports": [1, 2] });
        let toml = serialize(&value, DataFormat::Toml).unwrap();
        assert!(toml.contains("name = \"et\""));
        assert_eq!(parse(&toml, DataFormat::Toml).unwrap(), value);
        assert_eq!(detect("[server]\nport = 8080\n"), DataFormat::Toml);
        assert!(serialize(&json!([1, 2]), DataFormat::Toml).is_err());
    }

    #[test]
    fn csv_round_trip_union_of_columns() {
        let value = json!([
            { "id": 1, "name": "a,b" },
            { "id": 2, "extra": true }
        ]);
        let csv_text = serialize(&value, DataFormat::Csv).unwrap();
        assert!(csv_text.starts_with("id,name,extra"));
        assert!(csv_text.contains("\"a,b\""));
        let parsed = parse(&csv_text, DataFormat::Csv).unwrap();
        assert_eq!(parsed[0]["name"], "a,b");
        assert_eq!(parsed[1]["extra"], "true");
        assert_eq!(detect("id,name\n1,a\n"), DataFormat::Csv);
    }

    #[test]
    fn xml_round_trip() {
        let value = json!({ "name": "et", "list": [1, 2], "nested": { "ok": true } });
        let xml = serialize(&value, DataFormat::Xml).unwrap();
        assert!(xml.contains("<name>et</name>"));
        assert!(xml.contains("<list>1</list>"));
        assert!(xml.contains("<list>2</list>"));
        let parsed = parse(&xml, DataFormat::Xml).unwrap();
        assert_eq!(parsed["name"], "et");
        // XML 文本没有类型信息，数字/布尔会以字符串返回
        assert_eq!(parsed["list"], json!(["1", "2"]));
        assert_eq!(parsed["nested"]["ok"], "true");
        assert_eq!(detect(&xml), DataFormat::Xml);
    }

    #[test]
    fn xml_attributes_and_text() {
        let parsed = parse(r#"<a x="1">hello</a>"#, DataFormat::Xml).unwrap();
        assert_eq!(parsed["@x"], "1");
        assert_eq!(parsed["#text"], "hello");
        assert!(parse("<a><b></a>", DataFormat::Xml).is_err());
        assert!(parse("", DataFormat::Xml).is_err());
    }

    #[test]
    fn json_detect_and_convert() {
        let value = json!({ "a": 1 });
        let json_text = serialize(&value, DataFormat::Json).unwrap();
        assert_eq!(detect(&json_text), DataFormat::Json);
        let yaml = convert(&json_text, DataFormat::Json, DataFormat::Yaml).unwrap();
        assert!(yaml.contains("a: 1"));
        assert!(DataFormat::parse("yml").is_ok());
        assert!(DataFormat::parse("xml").is_ok());
        assert!(DataFormat::parse("ini").is_err());
    }
}
