//! HAR (HTTP Archive): what a browser records. Read as a collection (its
//! answers become examples), written from one.

use std::collections::HashMap;

use serde_json::{json, Value};

use super::curl::{pairs_of, percent_decode};
use super::model::{
    Body, BodyKind, Collection, Example, Item, Method, Pair, Request, ResolvedBody,
};
use super::postman::Imported;

pub fn is_har(text: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .map(|v| v["log"]["entries"].is_array())
        .unwrap_or(false)
}

fn text(v: &Value) -> String {
    v.as_str().map(str::to_string).unwrap_or_default()
}

fn name_values(list: &Value) -> Vec<(String, String)> {
    list.as_array()
        .into_iter()
        .flatten()
        .map(|p| (text(&p["name"]), text(&p["value"])))
        .collect()
}

/// Reads a HAR file: a request for each entry, with its answer as an example.
pub fn import(json_text: &str) -> Result<Imported, String> {
    let value: Value = serde_json::from_str(json_text)
        .map_err(|e| t!("api.err_not_json", error = e).to_string())?;
    let entries = value["log"]["entries"]
        .as_array()
        .ok_or_else(|| t!("api.err_not_har").to_string())?;
    let mut warnings = Vec::new();
    let mut items = Vec::new();
    for entry in entries {
        let req = &entry["request"];
        let method = Method::parse(req["method"].as_str().unwrap_or("GET")).unwrap_or_default();
        let url = text(&req["url"]);
        let (base, query) = match url.split_once('?') {
            Some((b, q)) => (
                b.to_string(),
                pairs_of(q.split('#').next().unwrap_or(""), false),
            ),
            None => (url.clone(), Vec::new()),
        };
        let mut request = Request::new("");
        request.method = method;
        request.url = base.clone();
        request.params = if query.is_empty() {
            name_values(&req["queryString"])
                .into_iter()
                .map(|(k, v)| Pair::new(&percent_decode(&k, false), &percent_decode(&v, false)))
                .collect()
        } else {
            query
        };
        request.headers = name_values(&req["headers"])
            .into_iter()
            // The pseudo-headers of HTTP/2 and what the client works out.
            .filter(|(k, _)| {
                !k.starts_with(':')
                    && !matches!(
                        k.to_ascii_lowercase().as_str(),
                        "host" | "content-length" | "connection" | "accept-encoding"
                    )
            })
            .map(|(k, v)| Pair::new(&k, &v))
            .collect();
        let post = &req["postData"];
        if post.is_object() {
            let mime = text(&post["mimeType"]).to_ascii_lowercase();
            if mime.contains("x-www-form-urlencoded") {
                let fields = if post["params"].is_array() {
                    name_values(&post["params"])
                        .into_iter()
                        .map(|(k, v)| Pair::new(&k, &v))
                        .collect()
                } else {
                    pairs_of(&text(&post["text"]), true)
                };
                request.body = Body {
                    kind: BodyKind::Form,
                    form: fields,
                    ..Body::default()
                };
            } else if mime.contains("multipart") {
                let fields = post["params"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|p| {
                        if p["fileName"].is_string() {
                            Pair::new(&text(&p["name"]), "@")
                        } else {
                            Pair::new(&text(&p["name"]), &text(&p["value"]))
                        }
                    })
                    .collect();
                request.body = Body {
                    kind: BodyKind::Multipart,
                    form: fields,
                    ..Body::default()
                };
                // The boundary of the recording is not this request's.
                request
                    .headers
                    .retain(|h| !h.key.eq_ignore_ascii_case("content-type"));
            } else if !text(&post["text"]).is_empty() {
                request.body = Body {
                    kind: if mime.contains("json") {
                        BodyKind::Json
                    } else {
                        BodyKind::Text
                    },
                    text: text(&post["text"]),
                    ..Body::default()
                };
            }
        }
        let res = &entry["response"];
        if let Some(status) = res["status"].as_u64().filter(|s| *s > 0) {
            let mut body = text(&res["content"]["text"]);
            if res["content"]["encoding"] == "base64" {
                body = String::new();
                warnings.push(t!("api.warn_har_binary", url = url.as_str()).to_string());
            }
            request.examples.push(Example {
                name: text(&res["statusText"]),
                status: status as u16,
                headers: name_values(&res["headers"])
                    .into_iter()
                    .filter(|(k, _)| {
                        !k.starts_with(':')
                            && !matches!(
                                k.to_ascii_lowercase().as_str(),
                                "content-length"
                                    | "content-encoding"
                                    | "transfer-encoding"
                                    | "connection"
                            )
                    })
                    .collect(),
                body,
                time: text(&entry["startedDateTime"]),
            });
        }
        request.name = format!("{} {}", method.as_str(), super::mock::path_of(&base));
        items.push(Item::Request(request));
    }
    let name = value["log"]["pages"][0]["title"]
        .as_str()
        .filter(|t| !t.is_empty())
        .unwrap_or("HAR")
        .to_string();
    Ok(Imported {
        collection: Collection {
            name,
            items,
            ..Collection::default()
        },
        variables: Vec::new(),
        warnings,
        ..Imported::default()
    })
}

fn pairs(list: &[(String, String)]) -> Value {
    Value::Array(
        list.iter()
            .map(|(n, v)| json!({"name": n, "value": v}))
            .collect(),
    )
}

/// A collection as a HAR file: each request as it goes (with the variables
/// of the environment and what its folders give it), with its first example
/// as the answer.
pub fn export(collection: &Collection, env: &HashMap<String, String>) -> String {
    fn walk(
        collection: &Collection,
        items: &[Item],
        env: &HashMap<String, String>,
        out: &mut Vec<Value>,
    ) {
        for item in items {
            match item {
                Item::Folder(f) => walk(collection, &f.items, env, out),
                Item::Request(r) => {
                    let inherited = collection.inherited(r.id);
                    let mut vars = inherited.vars.clone();
                    vars.extend(env.clone());
                    let resolved = r.with_scope(&inherited).resolve(&vars);
                    let query: Vec<(String, String)> = reqwest::Url::parse(&resolved.url)
                        .map(|u| {
                            u.query_pairs()
                                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                                .collect()
                        })
                        .unwrap_or_default();
                    let mime = resolved
                        .headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                        .map(|(_, v)| v.clone())
                        .unwrap_or_default();
                    let post = match &resolved.body {
                        ResolvedBody::None => Value::Null,
                        ResolvedBody::Bytes(b) => {
                            json!({"mimeType": mime, "text": String::from_utf8_lossy(b)})
                        }
                        ResolvedBody::Multipart(fields) => json!({
                            "mimeType": "multipart/form-data",
                            "params": fields.iter().map(|(k, v)| match v.strip_prefix('@') {
                                Some(p) => json!({"name": k, "fileName": p}),
                                None => json!({"name": k, "value": v}),
                            }).collect::<Vec<_>>()
                        }),
                        ResolvedBody::File(p) => {
                            json!({"mimeType": "application/octet-stream", "text": "", "comment": p})
                        }
                    };
                    let mut request = json!({
                        "method": resolved.method.as_str(),
                        "url": resolved.url,
                        "httpVersion": "HTTP/1.1",
                        "cookies": [],
                        "headers": pairs(&resolved.headers),
                        "queryString": pairs(&query),
                        "headersSize": -1,
                        "bodySize": -1,
                    });
                    if !post.is_null() {
                        request["postData"] = post;
                    }
                    let response = match r.examples.first() {
                        Some(e) => json!({
                            "status": e.status,
                            "statusText": e.name,
                            "httpVersion": "HTTP/1.1",
                            "cookies": [],
                            "headers": pairs(&e.headers),
                            "content": {
                                "size": e.body.len(),
                                "mimeType": e.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.clone()).unwrap_or_default(),
                                "text": e.body,
                            },
                            "redirectURL": "",
                            "headersSize": -1,
                            "bodySize": e.body.len(),
                        }),
                        None => json!({
                            "status": 0, "statusText": "", "httpVersion": "HTTP/1.1",
                            "cookies": [], "headers": [],
                            "content": {"size": 0, "mimeType": "", "text": ""},
                            "redirectURL": "", "headersSize": -1, "bodySize": -1,
                        }),
                    };
                    out.push(json!({
                        "startedDateTime": chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
                        "time": 0,
                        "request": request,
                        "response": response,
                        "cache": {},
                        "timings": {"send": 0, "wait": 0, "receive": 0},
                        "comment": r.title(),
                    }));
                }
            }
        }
    }
    let mut entries = Vec::new();
    walk(collection, &collection.items, env, &mut entries);
    serde_json::to_string_pretty(&json!({"log": {
        "version": "1.2",
        "creator": {"name": "Ardoise API", "version": env!("CARGO_PKG_VERSION")},
        "entries": entries,
    }}))
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HAR: &str = r#"{"log": {"version": "1.2", "creator": {"name": "browser"}, "entries": [
      {"startedDateTime": "2024-05-01T10:00:00.000Z",
       "request": {"method": "POST", "url": "https://shop.test/api/items?page=2&q=a%20b",
         "headers": [{"name": ":authority", "value": "shop.test"}, {"name": "Content-Type", "value": "application/json"},
                     {"name": "Host", "value": "shop.test"}, {"name": "X-Key", "value": "k"}],
         "queryString": [{"name": "page", "value": "2"}],
         "postData": {"mimeType": "application/json", "text": "{\"a\":1}"}},
       "response": {"status": 201, "statusText": "Created",
         "headers": [{"name": "Content-Type", "value": "application/json"}, {"name": "Content-Length", "value": "9"}],
         "content": {"size": 9, "mimeType": "application/json", "text": "{\"id\":7}"}}},
      {"request": {"method": "GET", "url": "https://shop.test/img.png", "headers": []},
       "response": {"status": 200, "statusText": "OK", "headers": [], "content": {"encoding": "base64", "text": "AAAA"}}},
      {"request": {"method": "POST", "url": "https://shop.test/form", "headers": [],
         "postData": {"mimeType": "application/x-www-form-urlencoded", "params": [{"name": "a", "value": "1"}]}},
       "response": {"status": 0}}
    ]}}"#;

    #[test]
    fn a_har_file_becomes_requests_with_their_answers() {
        assert!(is_har(HAR) && !is_har("{}") && !is_har("nope"));
        let got = import(HAR).unwrap();
        assert_eq!(got.collection.items.len(), 3);
        let Item::Request(first) = &got.collection.items[0] else {
            panic!()
        };
        assert_eq!(first.name, "POST /api/items");
        assert_eq!(first.url, "https://shop.test/api/items");
        assert_eq!(
            first.params,
            vec![Pair::new("page", "2"), Pair::new("q", "a b")]
        );
        let headers: Vec<&str> = first.headers.iter().map(|h| h.key.as_str()).collect();
        assert_eq!(headers, vec!["Content-Type", "X-Key"]);
        assert_eq!(
            (first.body.kind, first.body.text.as_str()),
            (BodyKind::Json, "{\"a\":1}")
        );
        assert_eq!(first.examples.len(), 1);
        assert_eq!(first.examples[0].status, 201);
        assert_eq!(first.examples[0].body, "{\"id\":7}");
        assert_eq!(first.examples[0].headers.len(), 1, "no content-length kept");
        let Item::Request(third) = &got.collection.items[2] else {
            panic!()
        };
        assert_eq!(third.body.kind, BodyKind::Form);
        assert!(
            third.examples.is_empty(),
            "a request with no answer has no example"
        );
        assert!(got.warnings.iter().any(|w| w.contains("img.png")));
    }

    #[test]
    fn a_collection_is_written_as_a_har_and_read_back() {
        let got = import(HAR).unwrap();
        let mut collection = got.collection;
        collection.number(&mut 0);
        let har = export(&collection, &HashMap::new());
        assert!(is_har(&har));
        let parsed: Value = serde_json::from_str(&har).unwrap();
        let entries = parsed["log"]["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0]["request"]["method"], "POST");
        assert_eq!(entries[0]["request"]["queryString"][1]["value"], "a b");
        assert_eq!(entries[0]["request"]["postData"]["text"], "{\"a\":1}");
        assert_eq!(entries[0]["response"]["status"], 201);
        assert_eq!(entries[2]["response"]["status"], 0);
        let again = import(&har).unwrap();
        assert_eq!(again.collection.items.len(), 3);
        let Item::Request(r) = &again.collection.items[0] else {
            panic!()
        };
        assert_eq!(r.examples[0].body, "{\"id\":7}");
        assert_eq!(r.params.len(), 2);
    }

    #[test]
    fn the_variables_are_filled_in_when_writing() {
        let mut request = Request::new("r");
        request.id = 1;
        request.url = "{{base}}/x".into();
        let collection = Collection {
            items: vec![Item::Request(request)],
            ..Collection::default()
        };
        let env = HashMap::from([("base".to_string(), "https://e.test".to_string())]);
        assert!(export(&collection, &env).contains("https://e.test/x"));
        assert!(import("[]").is_err());
    }
}
