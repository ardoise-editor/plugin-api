//! The tests of an answer and the values kept from it: what a request
//! asks to check (status, a header, the body, a place of the JSON, the
//! time) and to remember (a token, an id) for the requests that follow.

use std::collections::HashMap;

use serde_json::Value;

use super::http::Response;
use super::model::{substitute, Check, CheckOp, CheckSource, Extract, ExtractSource};

/// How a test went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub passed: bool,
    /// What was tested, in words.
    pub label: String,
    /// What the answer had (empty when nothing).
    pub actual: String,
}

/// The value at a place of a JSON text: `data.items[0].id`, `$.a.b`,
/// `items[*].id`, `items[?(@.price < 10)]`.
pub fn json_path(root: &Value, path: &str) -> Option<Value> {
    super::jsonpath::query(root, path)
}

/// A value as a text: a string as it is, the rest as JSON.
fn shown(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn number(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok()
}

fn holds(op: CheckOp, actual: Option<&str>, expected: &str) -> bool {
    let same = |a: &str| match (number(a), number(expected)) {
        (Some(x), Some(y)) => x == y,
        _ => a == expected,
    };
    match op {
        CheckOp::Exists => actual.is_some(),
        CheckOp::Equals => actual.is_some_and(same),
        CheckOp::NotEquals => !actual.is_some_and(same),
        CheckOp::Contains => actual.is_some_and(|a| a.contains(expected)),
        CheckOp::NotContains => !actual.is_some_and(|a| a.contains(expected)),
        CheckOp::Less => match (actual.and_then(number), number(expected)) {
            (Some(a), Some(e)) => a < e,
            _ => false,
        },
        CheckOp::Greater => match (actual.and_then(number), number(expected)) {
            (Some(a), Some(e)) => a > e,
            _ => false,
        },
        CheckOp::Matches => match (actual, regex::Regex::new(expected)) {
            (Some(a), Ok(re)) => re.is_match(a),
            _ => false,
        },
        CheckOp::In => {
            actual.is_some_and(|a| list_of(expected).iter().any(|item| same_text(a, item)))
        }
        // These look at the value itself: see `judge`.
        CheckOp::TypeIs | CheckOp::Schema => false,
    }
}

fn same_text(a: &str, b: &str) -> bool {
    match (number(a), number(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// The items of a list: a JSON list, or words between commas.
fn list_of(text: &str) -> Vec<String> {
    if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text) {
        return items.iter().map(shown).collect();
    }
    text.split(',').map(|s| s.trim().to_string()).collect()
}

/// How a check goes: whether it holds, and what to show of the answer.
fn judge(
    check: &Check,
    expected: &str,
    response: &Response,
    json: &Option<Value>,
) -> (bool, String) {
    // The value a check of the type or of a schema looks at.
    let value = match check.source {
        CheckSource::Json => json.as_ref().and_then(|root| json_path(root, &check.name)),
        CheckSource::Status => Some(Value::from(response.status)),
        CheckSource::Time => Some(Value::from(response.ms)),
        CheckSource::Header => response
            .header(check.name.trim())
            .map(|h| Value::String(h.into())),
        CheckSource::Body => Some(
            serde_json::from_slice(&response.body)
                .unwrap_or_else(|_| Value::String(response.text())),
        ),
    };
    match check.op {
        CheckOp::TypeIs => {
            let found = value.as_ref().map(super::jsonpath::type_of);
            let wanted = expected.trim().to_ascii_lowercase();
            let ok = value.as_ref().is_some_and(|v| {
                let t = super::jsonpath::type_of(v);
                t == wanted || (wanted == "number" && t == "integer")
            });
            (ok, found.unwrap_or_default().to_string())
        }
        CheckOp::Schema => match (&value, serde_json::from_str::<Value>(expected)) {
            (None, _) => (false, String::new()),
            (_, Err(e)) => (false, e.to_string()),
            (Some(v), Ok(schema)) => {
                let errors = super::jsonpath::validate(v, &schema);
                (
                    errors.is_empty(),
                    errors.into_iter().take(3).collect::<Vec<_>>().join("; "),
                )
            }
        },
        _ => {
            let actual = actual_of(check, response, json);
            let passed = holds(check.op, actual.as_deref(), expected);
            (passed, actual.unwrap_or_default())
        }
    }
}

/// What the answer has for a check, if it has anything.
fn actual_of(check: &Check, response: &Response, json: &Option<Value>) -> Option<String> {
    match check.source {
        CheckSource::Status => Some(response.status.to_string()),
        CheckSource::Time => Some(response.ms.to_string()),
        CheckSource::Header => response.header(check.name.trim()).map(str::to_string),
        CheckSource::Body => Some(response.text()),
        CheckSource::Json => json
            .as_ref()
            .and_then(|root| json_path(root, &check.name))
            .map(|v| shown(&v)),
    }
}

/// Runs the checks that are on against the answer.
#[cfg(test)]
pub fn evaluate(
    checks: &[Check],
    response: &Response,
    vars: &HashMap<String, String>,
) -> Vec<Outcome> {
    evaluate_with(checks, response, vars, &parse(response))
}

/// The body as JSON, parsed once for the tests and the values kept.
pub fn parse(response: &Response) -> Option<Value> {
    serde_json::from_slice(&response.body).ok()
}

/// `evaluate`, with the body already parsed.
pub fn evaluate_with(
    checks: &[Check],
    response: &Response,
    vars: &HashMap<String, String>,
    json: &Option<Value>,
) -> Vec<Outcome> {
    checks
        .iter()
        .filter(|c| c.enabled)
        .map(|check| {
            let expected = substitute(&check.expected, vars, &mut Vec::new());
            let (passed, actual) = judge(check, &expected, response, json);
            let subject = match check.source {
                CheckSource::Header | CheckSource::Json if !check.name.trim().is_empty() => {
                    format!("{} {}", check.source, check.name.trim())
                }
                other => other.to_string(),
            };
            let label = if matches!(check.op, CheckOp::Exists | CheckOp::Schema) {
                format!("{subject} {}", check.op)
            } else {
                format!("{subject} {} {expected}", check.op)
            };
            let mut actual = actual;
            if actual.chars().count() > 80 {
                actual = actual.chars().take(80).collect::<String>() + "…";
            }
            Outcome {
                passed,
                label,
                actual,
            }
        })
        .collect()
}

/// The values to keep: the name of the variable and the value, or why
/// there is none.
#[cfg(test)]
pub fn extract(extracts: &[Extract], response: &Response) -> Vec<(String, Result<String, String>)> {
    extract_with(extracts, response, &parse(response))
}

/// `extract`, with the body already parsed.
pub fn extract_with(
    extracts: &[Extract],
    response: &Response,
    json: &Option<Value>,
) -> Vec<(String, Result<String, String>)> {
    extracts
        .iter()
        .filter(|e| e.enabled && !e.variable.trim().is_empty())
        .map(|e| {
            let found: Result<String, String> = match e.source {
                ExtractSource::Json => json
                    .as_ref()
                    .and_then(|root| json_path(root, &e.path))
                    .map(|v| shown(&v))
                    .ok_or_else(|| t!("api.err_not_in_answer", path = e.path.trim()).to_string()),
                ExtractSource::Header => response
                    .header(e.path.trim())
                    .map(str::to_string)
                    .ok_or_else(|| t!("api.err_no_header", path = e.path.trim()).to_string()),
                ExtractSource::Body => regex::Regex::new(e.path.trim())
                    .map_err(|err| err.to_string())
                    .and_then(|re| {
                        let text = response.text();
                        re.captures(&text)
                            .map(|c| {
                                c.get(1)
                                    .or_else(|| c.get(0))
                                    .map_or("", |m| m.as_str())
                                    .to_string()
                            })
                            .ok_or_else(|| t!("api.err_no_match").to_string())
                    }),
            };
            (e.variable.trim().to_string(), found)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(status: u16, body: &str) -> Response {
        Response {
            status,
            reason: String::new(),
            version: String::new(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            cookies: Vec::new(),
            body: body.as_bytes().to_vec(),
            truncated: false,
            ms: 120,
            url: String::new(),
            ..Response::default()
        }
    }

    fn check(source: CheckSource, name: &str, op: CheckOp, expected: &str) -> Check {
        Check {
            enabled: true,
            source,
            name: name.into(),
            op,
            expected: expected.into(),
        }
    }

    #[test]
    fn places_of_a_json_are_found() {
        let v: Value =
            serde_json::from_str(r#"{"a": {"b": [10, {"c": "x"}]}, "s": "héé"}"#).unwrap();
        assert_eq!(json_path(&v, "a.b[0]"), Some(Value::from(10)));
        assert_eq!(json_path(&v, "$.a.b[1].c"), Some(Value::from("x")));
        assert_eq!(json_path(&v, "a.b.length"), Some(Value::from(2)));
        assert_eq!(json_path(&v, "s.length"), Some(Value::from(3)));
        assert_eq!(json_path(&v, "a.b.length.x"), None);
        assert_eq!(json_path(&v, "a.nope"), None);
        assert_eq!(json_path(&v, "a.b[5]"), None);
        assert!(json_path(&v, "").is_some());
    }

    #[test]
    fn checks_pass_and_fail_with_what_the_answer_had() {
        let r = response(201, r#"{"id": 7, "name": "Ann", "tags": ["a", "b"]}"#);
        let vars: HashMap<String, String> = [("who".to_string(), "Ann".to_string())].into();
        let checks = vec![
            check(CheckSource::Status, "", CheckOp::Equals, "201"),
            check(CheckSource::Status, "", CheckOp::Less, "300"),
            check(
                CheckSource::Header,
                "content-type",
                CheckOp::Contains,
                "json",
            ),
            check(CheckSource::Json, "id", CheckOp::Equals, "7.0"),
            check(CheckSource::Json, "name", CheckOp::Equals, "{{who}}"),
            check(CheckSource::Json, "tags.length", CheckOp::Greater, "5"),
            check(CheckSource::Json, "missing", CheckOp::Exists, ""),
            check(CheckSource::Body, "", CheckOp::Matches, r#""id":\s*\d+"#),
            check(CheckSource::Time, "", CheckOp::Less, "100"),
            Check {
                enabled: false,
                ..check(CheckSource::Status, "", CheckOp::Equals, "500")
            },
        ];
        let out = evaluate(&checks, &r, &vars);
        let passed: Vec<bool> = out.iter().map(|o| o.passed).collect();
        assert_eq!(
            passed,
            vec![true, true, true, true, true, false, false, true, false],
            "{out:#?}"
        );
        assert_eq!(out.len(), 9, "a check that is off is not run");
        assert_eq!(out[5].actual, "2");
        assert!(out[4].label.ends_with("Ann"), "{}", out[4].label);
        assert_eq!(out[6].actual, "");
    }

    #[test]
    fn values_are_kept_from_the_json_the_headers_and_the_body() {
        let r = response(200, r#"{"data": {"token": "abc", "n": 3}}"#);
        let extracts = vec![
            Extract {
                variable: "token".into(),
                path: "data.token".into(),
                ..Extract::default()
            },
            Extract {
                variable: "n".into(),
                path: "data.n".into(),
                ..Extract::default()
            },
            Extract {
                variable: "type".into(),
                source: ExtractSource::Header,
                path: "Content-Type".into(),
                ..Extract::default()
            },
            Extract {
                variable: "digit".into(),
                source: ExtractSource::Body,
                path: r#""n":\s*(\d)"#.into(),
                ..Extract::default()
            },
            Extract {
                variable: "none".into(),
                path: "data.zzz".into(),
                ..Extract::default()
            },
            Extract {
                enabled: false,
                variable: "off".into(),
                path: "data".into(),
                ..Extract::default()
            },
        ];
        let got = extract(&extracts, &r);
        assert_eq!(got.len(), 5);
        assert_eq!(got[0], ("token".into(), Ok("abc".into())));
        assert_eq!(got[1], ("n".into(), Ok("3".into())));
        assert_eq!(got[2].1, Ok("application/json".into()));
        assert_eq!(got[3].1, Ok("3".into()));
        assert!(got[4].1.is_err());
    }

    #[test]
    fn a_body_that_is_not_json_fails_a_json_check_without_a_panic() {
        let r = response(200, "plain text");
        let out = evaluate(
            &[check(CheckSource::Json, "a", CheckOp::Exists, "")],
            &r,
            &HashMap::new(),
        );
        assert!(!out[0].passed);
    }
}
