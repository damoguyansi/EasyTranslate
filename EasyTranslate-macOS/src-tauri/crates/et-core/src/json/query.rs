//! JSON 查询：JSONPath 与 JMESPath。

use crate::error::{CoreError, CoreResult};
use jsonpath_rust::JsonPath;
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum QueryLang {
    Jsonpath,
    Jmespath,
}

impl QueryLang {
    pub fn parse(name: &str) -> CoreResult<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "jsonpath" | "json-path" => Ok(Self::Jsonpath),
            "jmespath" | "jmes" => Ok(Self::Jmespath),
            other => Err(CoreError::invalid(format!("不支持的查询语言：{other}"))),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryOutcome {
    pub value: Value,
    pub count: usize,
}

fn outcome_from_items(items: Vec<Value>) -> QueryOutcome {
    let count = items.len();
    let value = if count == 1 {
        items.into_iter().next().unwrap_or(Value::Null)
    } else {
        Value::Array(items)
    };
    QueryOutcome { value, count }
}

pub fn run(value: &Value, lang: QueryLang, expression: &str) -> CoreResult<QueryOutcome> {
    let expression = expression.trim();
    if expression.is_empty() {
        return Err(CoreError::invalid("请输入查询表达式"));
    }
    match lang {
        QueryLang::Jsonpath => {
            let matches = value
                .query(expression)
                .map_err(|e| CoreError::invalid(format!("JSONPath 语法错误：{e}")))?;
            Ok(outcome_from_items(matches.into_iter().cloned().collect()))
        }
        QueryLang::Jmespath => {
            let compiled = jmespath::compile(expression)
                .map_err(|e| CoreError::invalid(format!("JMESPath 语法错误：{e}")))?;
            let result = compiled
                .search(value)
                .map_err(|e| CoreError::invalid(format!("JMESPath 执行失败：{e}")))?;
            let json = serde_json::to_value(&*result).map_err(|e| CoreError::msg(e.to_string()))?;
            let items = match json {
                Value::Array(items) => items,
                other => vec![other],
            };
            Ok(outcome_from_items(items))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "store": {
                "book": [
                    { "title": "A", "price": 8 },
                    { "title": "B", "price": 12 },
                    { "title": "C", "price": 15 }
                ]
            }
        })
    }

    #[test]
    fn jsonpath_selects_and_filters() {
        let value = sample();
        let titles = run(&value, QueryLang::Jsonpath, "$.store.book[*].title").unwrap();
        assert_eq!(titles.count, 3);
        assert_eq!(titles.value, json!(["A", "B", "C"]));

        let cheap = run(
            &value,
            QueryLang::Jsonpath,
            "$.store.book[?(@.price < 10)].title",
        )
        .unwrap();
        assert_eq!(cheap.count, 1);
        assert_eq!(cheap.value, json!("A"));
    }

    #[test]
    fn jmespath_projection_and_errors() {
        let value = sample();
        let titles = run(&value, QueryLang::Jmespath, "store.book[*].title").unwrap();
        assert_eq!(titles.count, 3);
        assert_eq!(titles.value, json!(["A", "B", "C"]));

        let filtered = run(
            &value,
            QueryLang::Jmespath,
            "store.book[?price > `10`].title",
        )
        .unwrap();
        assert_eq!(filtered.value, json!(["B", "C"]));

        assert!(run(&value, QueryLang::Jmespath, "store.book[").is_err());
        assert!(run(&value, QueryLang::Jsonpath, "$.store[").is_err());
        assert!(run(&value, QueryLang::Jmespath, "").is_err());
    }

    #[test]
    fn language_parsing() {
        assert_eq!(QueryLang::parse("jsonpath").unwrap(), QueryLang::Jsonpath);
        assert_eq!(QueryLang::parse("JMESPath").unwrap(), QueryLang::Jmespath);
        assert!(QueryLang::parse("jq").is_err());
    }
}
