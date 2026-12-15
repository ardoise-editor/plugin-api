//! Reads an OpenAPI 3 or Swagger 2 description (JSON or YAML) as a
//! collection of requests: one per operation, in a folder per tag, with the
//! address of the server and the parameters of the paths as variables.

use serde_json::Value;

use super::model::{
    Auth, AuthKind, Body, BodyKind, Collection, Example, Folder, Item, Method, Pair, Request,
    Variable,
};
use super::postman::Imported;

/// The description as data, whichever way it is written.
fn parse(text: &str) -> Option<Value> {
    serde_json::from_str::<Value>(text)
        .ok()
        .or_else(|| serde_norway::from_str::<Value>(text).ok())
}

/// Whether the text is an OpenAPI or a Swagger description.
#[cfg(test)]
pub fn is_openapi(text: &str) -> bool {
    parse(text).is_some_and(|v| is_openapi_value(&v))
}

fn is_openapi_value(v: &Value) -> bool {
    (v.get("openapi").is_some() || v.get("swagger").is_some()) && v["paths"].is_object()
}

/// A `$ref` (`#/components/schemas/Name`) followed, up to a few steps.
fn resolve<'a>(root: &'a Value, mut value: &'a Value) -> &'a Value {
    for _ in 0..8 {
        let Some(target) = value.get("$ref").and_then(Value::as_str) else {
            break;
        };
        let Some(pointer) = target.strip_prefix('#') else {
            break;
        };
        match root.pointer(pointer) {
            Some(found) => value = found,
            None => break,
        }
    }
    value
}

/// An example value for a schema: its own example, its default, the first
/// of its enumeration, or something of the right type.
fn example(root: &Value, schema: &Value, depth: usize) -> Value {
    NODES_LEFT.set(MAX_EXAMPLE_NODES);
    example_in(root, schema, depth, &mut Vec::new())
}

/// The most nodes one example may have: a wide schema, nested a few levels
/// deep, would otherwise grow to millions of them.
const MAX_EXAMPLE_NODES: usize = 5_000;

thread_local! {
    static NODES_LEFT: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_EXAMPLE_NODES) };
}

/// `example`, knowing which `$ref` are being expanded: a schema that contains
/// itself stops there instead of growing at every level.
fn example_in(root: &Value, schema: &Value, depth: usize, open: &mut Vec<String>) -> Value {
    let reference = schema.get("$ref").and_then(Value::as_str);
    if reference.is_some_and(|r| open.iter().any(|o| o == r)) {
        return Value::Null;
    }
    open.extend(reference.map(str::to_string));
    let value = example_of(root, resolve(root, schema), depth, open);
    if reference.is_some() {
        open.pop();
    }
    value
}

fn example_of(root: &Value, schema: &Value, depth: usize, open: &mut Vec<String>) -> Value {
    if depth > 6 || NODES_LEFT.get() == 0 {
        return Value::Null;
    }
    NODES_LEFT.set(NODES_LEFT.get() - 1);
    for key in ["example", "default"] {
        if let Some(v) = schema.get(key) {
            return v.clone();
        }
    }
    if let Some(first) = schema["enum"].as_array().and_then(|e| e.first()) {
        return first.clone();
    }
    for key in ["allOf", "oneOf", "anyOf"] {
        if let Some(parts) = schema[key].as_array() {
            if key == "allOf" {
                let mut merged = serde_json::Map::new();
                for part in parts {
                    if let Value::Object(map) = example_in(root, part, depth + 1, open) {
                        merged.extend(map);
                    }
                }
                return Value::Object(merged);
            }
            return parts
                .first()
                .map_or(Value::Null, |p| example_in(root, p, depth + 1, open));
        }
    }
    let kind = schema["type"]
        .as_str()
        .unwrap_or(if schema["properties"].is_object() {
            "object"
        } else {
            ""
        });
    match kind {
        "object" => {
            let mut map = serde_json::Map::new();
            if let Some(props) = schema["properties"].as_object() {
                for (name, prop) in props {
                    map.insert(name.clone(), example_in(root, prop, depth + 1, open));
                }
            }
            Value::Object(map)
        }
        "array" => Value::Array(vec![example_in(root, &schema["items"], depth + 1, open)]),
        "integer" => Value::from(0),
        "number" => Value::from(0.0),
        "boolean" => Value::Bool(false),
        "string" => Value::String(
            match schema["format"].as_str() {
                Some("date") => "2024-01-01",
                Some("date-time") => "2024-01-01T00:00:00Z",
                Some("email") => "user@example.com",
                Some("uuid") => "00000000-0000-0000-0000-000000000000",
                Some("uri") | Some("url") => "https://example.com",
                _ => "string",
            }
            .to_string(),
        ),
        _ => Value::Null,
    }
}

/// An example as the text of a parameter or a field.
fn as_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// `{id}` becomes `{{id}}` so that a variable fills it in.
fn variables_in(path: &str) -> (String, Vec<String>) {
    let mut out = String::new();
    let mut names = Vec::new();
    let mut rest = path;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else {
            break;
        };
        let name = &rest[open + 1..open + close];
        out.push_str(&rest[..open]);
        out.push_str(&format!("{{{{{name}}}}}"));
        names.push(name.to_string());
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    (out, names)
}

/// The address of the server: the first of `servers` (its variables at their
/// defaults), or Swagger's `scheme://host/basePath`.
fn base_url(root: &Value) -> String {
    if let Some(server) = root["servers"].as_array().and_then(|s| s.first()) {
        let mut url = server["url"].as_str().unwrap_or("").to_string();
        if let Some(vars) = server["variables"].as_object() {
            for (name, var) in vars {
                let default = var["default"].as_str().unwrap_or("");
                url = url.replace(&format!("{{{name}}}"), default);
            }
        }
        // A relative address (`/v1`) is relative to where the file came from.
        if url.starts_with('/') {
            url = format!("http://localhost{url}");
        }
        return url.trim_end_matches('/').to_string();
    }
    let host = root["host"].as_str().unwrap_or("");
    if host.is_empty() {
        return String::new();
    }
    let scheme = root["schemes"]
        .as_array()
        .and_then(|s| s.first())
        .and_then(Value::as_str)
        .unwrap_or("https");
    let base = root["basePath"]
        .as_str()
        .unwrap_or("")
        .trim_end_matches('/');
    format!("{scheme}://{host}{base}")
}

/// The sign-in the description asks for everywhere: a bearer token, basic,
/// or an API key, read from variables.
fn auth_of(root: &Value, security: &Value, variables: &mut Vec<Variable>) -> Auth {
    let Some(name) = security
        .as_array()
        .and_then(|s| s.first())
        .and_then(|s| s.as_object())
        .and_then(|s| s.keys().next())
    else {
        return Auth::default();
    };
    let scheme = root
        .pointer(&format!("/components/securitySchemes/{name}"))
        .or_else(|| root.pointer(&format!("/securityDefinitions/{name}")));
    let Some(scheme) = scheme else {
        return Auth::default();
    };
    let mut add = |key: &str| {
        if !variables.iter().any(|v| v.key == key) {
            variables.push(Variable {
                key: key.to_string(),
                value: String::new(),
                ..Variable::default()
            });
        }
    };
    match (scheme["type"].as_str(), scheme["scheme"].as_str()) {
        (Some("http"), Some(s)) if s.eq_ignore_ascii_case("bearer") => {
            add("token");
            Auth {
                kind: AuthKind::Bearer,
                token: "{{token}}".into(),
                ..Auth::default()
            }
        }
        (Some("http"), Some(s)) if s.eq_ignore_ascii_case("basic") => {
            add("username");
            add("password");
            Auth {
                kind: AuthKind::Basic,
                username: "{{username}}".into(),
                password: "{{password}}".into(),
                ..Auth::default()
            }
        }
        (Some("basic"), _) => {
            add("username");
            add("password");
            Auth {
                kind: AuthKind::Basic,
                username: "{{username}}".into(),
                password: "{{password}}".into(),
                ..Auth::default()
            }
        }
        (Some("apiKey"), _) => {
            add("apiKey");
            Auth {
                kind: AuthKind::ApiKey,
                key_name: scheme["name"].as_str().unwrap_or("X-API-Key").to_string(),
                key_value: "{{apiKey}}".into(),
                key_in_header: scheme["in"].as_str() != Some("query"),
                ..Auth::default()
            }
        }
        (Some("oauth2"), _) | (Some("openIdConnect"), _) => {
            add("token");
            Auth {
                kind: AuthKind::Bearer,
                token: "{{token}}".into(),
                ..Auth::default()
            }
        }
        _ => Auth::default(),
    }
}

#[cfg(test)]
pub fn import(text: &str) -> Result<Imported, String> {
    let root = parse(text).ok_or_else(|| t!("api.err_not_json_yaml").to_string())?;
    import_value(root)
}

/// The import of a text that may be a description: `None` when it is not
/// one, so that the file is parsed only once.
pub fn import_if_openapi(text: &str) -> Option<Result<Imported, String>> {
    let root = parse(text)?;
    is_openapi_value(&root).then(|| import_value(root))
}

/// The answers an operation describes, as examples: the successful ones
/// first.
fn examples_of(root: &Value, responses: &Value) -> Vec<Example> {
    let mut found: Vec<(String, Example)> = Vec::new();
    for (code, response) in responses.as_object().into_iter().flatten() {
        let Ok(status) = code.parse::<u16>() else {
            continue;
        };
        let response = resolve(root, response);
        // OpenAPI 3 has `content`; Swagger 2 has the schema in the answer.
        let (mime, media) = match response["content"].as_object() {
            Some(content) => match content
                .iter()
                .find(|(k, _)| k.contains("json"))
                .or_else(|| content.iter().next())
            {
                Some((k, v)) => (k.clone(), v.clone()),
                None => ("".to_string(), Value::Null),
            },
            None if response["schema"].is_object() => (
                "application/json".to_string(),
                serde_json::json!({"schema": response["schema"], "example": response["examples"]["application/json"]}),
            ),
            None => ("".to_string(), Value::Null),
        };
        let body = if media.is_null() {
            String::new()
        } else {
            let sample = if !media["example"].is_null() {
                media["example"].clone()
            } else {
                example(root, &media["schema"], 0)
            };
            match sample {
                Value::String(s) if !mime.contains("json") => s,
                other => serde_json::to_string_pretty(&other).unwrap_or_default(),
            }
        };
        found.push((
            code.clone(),
            Example {
                name: response["description"]
                    .as_str()
                    .map(str::to_string)
                    .filter(|d| !d.is_empty())
                    .unwrap_or_else(|| code.clone()),
                status,
                headers: if mime.is_empty() {
                    Vec::new()
                } else {
                    vec![("Content-Type".to_string(), mime)]
                },
                body,
                time: String::new(),
            },
        ));
    }
    // The first example is what a mock server says: a success if there is one.
    found.sort_by_key(|(code, _)| {
        let n: u16 = code.parse().unwrap_or(999);
        (!(200..300).contains(&n), n)
    });
    found.into_iter().map(|(_, e)| e).collect()
}

fn import_value(root: Value) -> Result<Imported, String> {
    let paths = root["paths"]
        .as_object()
        .ok_or_else(|| t!("api.err_not_openapi").to_string())?;
    let mut warnings = Vec::new();
    let mut variables = vec![Variable {
        key: "baseUrl".into(),
        value: base_url(&root),
        ..Variable::default()
    }];
    let auth = auth_of(&root, &root["security"], &mut variables);
    let mut top: Vec<Item> = Vec::new();
    let mut folders: Vec<Folder> = Vec::new();
    for (path, item) in paths {
        let item = resolve(&root, item);
        for (verb, operation) in item.as_object().into_iter().flatten() {
            let Some(method) = Method::parse(verb) else {
                continue;
            };
            let operation = resolve(&root, operation);
            let (url_path, path_names) = variables_in(path);
            let mut request = Request::new(
                operation["summary"]
                    .as_str()
                    .or_else(|| operation["operationId"].as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("{} {path}", method.as_str()))
                    .as_str(),
            );
            request.method = method;
            request.url = format!("{{{{baseUrl}}}}{url_path}");
            // An operation's own `security` replaces the global one
            // (`[]` means none).
            request.auth = if operation["security"].is_array() {
                auth_of(&root, &operation["security"], &mut variables)
            } else {
                auth.clone()
            };
            // The parameters of the path and of the operation.
            let listed = item["parameters"]
                .as_array()
                .into_iter()
                .chain(operation["parameters"].as_array())
                .flatten();
            for parameter in listed {
                let parameter = resolve(&root, parameter);
                let name = parameter["name"].as_str().unwrap_or("").to_string();
                if name.is_empty() {
                    continue;
                }
                let schema = if parameter["schema"].is_object() {
                    &parameter["schema"]
                } else {
                    parameter
                };
                let value = as_text(&example(&root, schema, 0));
                let required = parameter["required"].as_bool().unwrap_or(false);
                match parameter["in"].as_str() {
                    Some("query") => request.params.push(Pair {
                        enabled: required,
                        key: name,
                        value,
                    }),
                    Some("header") => request.headers.push(Pair {
                        enabled: required,
                        key: name,
                        value,
                    }),
                    Some("path") => {
                        if !variables.iter().any(|v| v.key == name) {
                            variables.push(Variable {
                                key: name,
                                value,
                                ..Variable::default()
                            });
                        }
                    }
                    Some("body") => {
                        request.body = Body {
                            kind: BodyKind::Json,
                            text: serde_json::to_string_pretty(&example(&root, schema, 0))
                                .unwrap_or_default(),
                            ..Body::default()
                        };
                    }
                    Some("formData") => {
                        request.body.kind = BodyKind::Form;
                        request.body.form.push(Pair::new(&name, &value));
                    }
                    _ => {}
                }
            }
            for name in path_names {
                if !variables.iter().any(|v| v.key == name) {
                    variables.push(Variable {
                        key: name,
                        ..Variable::default()
                    });
                }
            }
            // The body of OpenAPI 3.
            let content = &resolve(&root, &operation["requestBody"])["content"];
            if let Some(media) = content.as_object() {
                if let Some(json) = media
                    .iter()
                    .find(|(k, _)| k.contains("json"))
                    .map(|(_, v)| v)
                {
                    let sample = if json.get("example").is_some() {
                        json["example"].clone()
                    } else {
                        example(&root, &json["schema"], 0)
                    };
                    request.body = Body {
                        kind: BodyKind::Json,
                        text: serde_json::to_string_pretty(&sample).unwrap_or_default(),
                        ..Body::default()
                    };
                    request
                        .headers
                        .push(Pair::new("Content-Type", "application/json"));
                } else if let Some(form) = media
                    .iter()
                    .find(|(k, _)| k.contains("x-www-form-urlencoded"))
                    .map(|(_, v)| v)
                {
                    request.body.kind = BodyKind::Form;
                    if let Value::Object(fields) = example(&root, &form["schema"], 0) {
                        for (k, v) in fields {
                            request.body.form.push(Pair::new(&k, &as_text(&v)));
                        }
                    }
                } else if let Some((kind, _)) = media.iter().next() {
                    let m = method.as_str();
                    let text = t!("api.warn_body_type", method = m, path = path, kind = kind);
                    warnings.push(text.to_string());
                }
            }
            request.examples = examples_of(&root, &operation["responses"]);
            request.sync_key = format!("{} {}", method.as_str(), path);
            request.sync_base = Some(Box::new(request.clone()));
            let tag = operation["tags"]
                .as_array()
                .and_then(|t| t.first())
                .and_then(Value::as_str);
            match tag {
                Some(tag) => match folders.iter_mut().find(|f| f.name == tag) {
                    Some(folder) => folder.items.push(Item::Request(request)),
                    None => folders.push(Folder {
                        id: 0,
                        name: tag.to_string(),
                        items: vec![Item::Request(request)],
                        ..Folder::default()
                    }),
                },
                None => top.push(Item::Request(request)),
            }
        }
    }
    let mut items: Vec<Item> = folders.into_iter().map(Item::Folder).collect();
    items.extend(top);
    let title = root["info"]["title"].as_str().unwrap_or("OpenAPI");
    Ok(Imported {
        collection: Collection {
            id: 0,
            name: title.to_string(),
            items,
            ..Collection::default()
        },
        variables,
        warnings,
        ..Imported::default()
    })
}

/// The schema a sample of JSON follows.
fn schema_of(value: &Value) -> Value {
    match value {
        Value::Null => serde_json::json!({"nullable": true}),
        Value::Bool(_) => serde_json::json!({"type": "boolean"}),
        Value::Number(n) if n.is_i64() || n.is_u64() => serde_json::json!({"type": "integer"}),
        Value::Number(_) => serde_json::json!({"type": "number"}),
        Value::String(_) => serde_json::json!({"type": "string"}),
        Value::Array(items) => match items.first() {
            Some(first) => serde_json::json!({"type": "array", "items": schema_of(first)}),
            None => serde_json::json!({"type": "array", "items": {}}),
        },
        Value::Object(fields) => {
            let props: serde_json::Map<String, Value> = fields
                .iter()
                .map(|(k, v)| (k.clone(), schema_of(v)))
                .collect();
            serde_json::json!({"type": "object", "properties": props})
        }
    }
}

/// A collection as an OpenAPI 3.0 description (JSON): a path and an
/// operation for each request, its answers from its examples.
pub fn export(collection: &Collection) -> String {
    fn walk<'a>(
        items: &'a [Item],
        folder: Option<&'a str>,
        out: &mut Vec<(Option<&'a str>, &'a Request)>,
    ) {
        for item in items {
            match item {
                Item::Request(r) => out.push((folder, r)),
                Item::Folder(f) => walk(&f.items, Some(&f.name), out),
            }
        }
    }
    let mut all = Vec::new();
    walk(&collection.items, None, &mut all);
    // The server: what the addresses start with in common (a variable, a host).
    let origin_of = |url: &str| -> String {
        let url = url.trim();
        if let Some(rest) = url.strip_prefix("{{") {
            if let Some(end) = rest.find("}}") {
                return format!("{{{{{}}}}}", &rest[..end]);
            }
        }
        match url.find("://") {
            Some(i) => {
                let after = &url[i + 3..];
                let end = after.find('/').unwrap_or(after.len());
                url[..i + 3 + end].to_string()
            }
            None => String::new(),
        }
    };
    let server = all
        .first()
        .map(|(_, r)| origin_of(&r.url))
        .unwrap_or_default();
    let mut paths = serde_json::Map::new();
    for (folder, r) in all {
        let mut path = crate::api::mock::path_of(&r.url);
        // `{{id}}` and `:id` are path parameters.
        let mut names = Vec::new();
        let converted: Vec<String> = path
            .split('/')
            .map(|segment| {
                let name = segment
                    .strip_prefix("{{")
                    .and_then(|s| s.strip_suffix("}}"))
                    .or_else(|| segment.strip_prefix(':'))
                    .or_else(|| segment.strip_prefix('{').and_then(|s| s.strip_suffix('}')));
                match name {
                    Some(n) => {
                        names.push(n.to_string());
                        format!("{{{n}}}")
                    }
                    None => segment.to_string(),
                }
            })
            .collect();
        path = converted.join("/");
        if path.is_empty() {
            path = "/".into();
        }
        let mut parameters: Vec<Value> = names
            .iter()
            .map(|n| serde_json::json!({"name": n, "in": "path", "required": true, "schema": {"type": "string"}}))
            .collect();
        for p in r.params.iter().filter(|p| p.enabled && !p.key.is_empty()) {
            parameters.push(serde_json::json!({"name": p.key, "in": "query", "schema": {"type": "string"}, "example": p.value}));
        }
        for h in r.headers.iter().filter(|h| h.enabled && !h.key.is_empty()) {
            if matches!(
                h.key.to_ascii_lowercase().as_str(),
                "content-type" | "accept" | "authorization"
            ) {
                continue;
            }
            parameters.push(serde_json::json!({"name": h.key, "in": "header", "schema": {"type": "string"}, "example": h.value}));
        }
        let mut operation = serde_json::Map::new();
        operation.insert("summary".into(), Value::String(r.title()));
        if let Some(f) = folder {
            operation.insert("tags".into(), serde_json::json!([f]));
        }
        if !parameters.is_empty() {
            operation.insert("parameters".into(), Value::Array(parameters));
        }
        match r.body.kind {
            BodyKind::Json => {
                let sample: Value = serde_json::from_str(&r.body.text).unwrap_or(Value::Null);
                operation.insert(
                    "requestBody".into(),
                    serde_json::json!({"content": {"application/json": {"schema": schema_of(&sample), "example": sample}}}),
                );
            }
            BodyKind::Form => {
                let props: serde_json::Map<String, Value> = r
                    .body
                    .form
                    .iter()
                    .filter(|p| p.enabled)
                    .map(|p| {
                        (
                            p.key.clone(),
                            serde_json::json!({"type": "string", "example": p.value}),
                        )
                    })
                    .collect();
                operation.insert(
                    "requestBody".into(),
                    serde_json::json!({"content": {"application/x-www-form-urlencoded": {"schema": {"type": "object", "properties": props}}}}),
                );
            }
            BodyKind::Multipart => {
                let props: serde_json::Map<String, Value> = r
                    .body
                    .form
                    .iter()
                    .filter(|p| p.enabled)
                    .map(|p| {
                        let schema = if p.value.starts_with('@') {
                            serde_json::json!({"type": "string", "format": "binary"})
                        } else {
                            serde_json::json!({"type": "string"})
                        };
                        (p.key.clone(), schema)
                    })
                    .collect();
                operation.insert(
                    "requestBody".into(),
                    serde_json::json!({"content": {"multipart/form-data": {"schema": {"type": "object", "properties": props}}}}),
                );
            }
            _ => {}
        }
        let mut responses = serde_json::Map::new();
        for e in &r.examples {
            let mime = e
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                .map(|(_, v)| v.split(';').next().unwrap_or(v).trim().to_string())
                .unwrap_or_default();
            let mut response = serde_json::Map::new();
            response.insert("description".into(), Value::String(e.name.clone()));
            if !mime.is_empty() && !e.body.is_empty() {
                let content = match serde_json::from_str::<Value>(&e.body) {
                    Ok(v) if mime.contains("json") => {
                        serde_json::json!({"schema": schema_of(&v), "example": v})
                    }
                    _ => serde_json::json!({"schema": {"type": "string"}, "example": e.body}),
                };
                response.insert("content".into(), serde_json::json!({ mime: content }));
            }
            responses
                .entry(e.status.to_string())
                .or_insert(Value::Object(response));
        }
        if responses.is_empty() {
            responses.insert("200".into(), serde_json::json!({"description": "OK"}));
        }
        operation.insert("responses".into(), Value::Object(responses));
        let entry = paths
            .entry(path)
            .or_insert_with(|| Value::Object(Default::default()));
        if let Value::Object(item) = entry {
            item.insert(
                r.method.as_str().to_ascii_lowercase(),
                Value::Object(operation),
            );
        }
    }
    let mut root = serde_json::json!({
        "openapi": "3.0.3",
        "info": {"title": collection.name, "version": "1.0.0"},
        "paths": paths,
    });
    if !server.is_empty() {
        root["servers"] = serde_json::json!([{"url": server}]);
    }
    serde_json::to_string_pretty(&root).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = r##"{
      "openapi": "3.0.0",
      "info": {"title": "Pets"},
      "servers": [{"url": "https://{env}.example.com/v1/", "variables": {"env": {"default": "api"}}}],
      "security": [{"bearer": []}],
      "components": {
        "securitySchemes": {"bearer": {"type": "http", "scheme": "bearer"}},
        "schemas": {"Pet": {"type": "object", "properties": {
            "id": {"type": "integer"}, "name": {"type": "string", "example": "Rex"},
            "tags": {"type": "array", "items": {"type": "string"}},
            "kind": {"type": "string", "enum": ["dog", "cat"]}}}}
      },
      "paths": {
        "/pets": {
          "get": {"tags": ["pets"], "summary": "List pets", "parameters": [
            {"name": "limit", "in": "query", "required": true, "schema": {"type": "integer", "default": 10}},
            {"name": "q", "in": "query", "schema": {"type": "string"}}]},
          "post": {"tags": ["pets"], "operationId": "addPet", "requestBody": {"content": {
            "application/json": {"schema": {"$ref": "#/components/schemas/Pet"}}}}}
        },
        "/pets/{petId}": {
          "parameters": [{"name": "petId", "in": "path", "required": true, "schema": {"type": "integer", "example": 5}}],
          "delete": {"summary": "Remove"}
        }
      }
    }"##;

    #[test]
    fn an_openapi_description_is_recognised_in_json_and_yaml() {
        assert!(is_openapi(SPEC));
        assert!(is_openapi("openapi: 3.0.0\ninfo: {title: x}\npaths: {}\n"));
        assert!(!is_openapi(r#"{"info": {}, "item": []}"#));
        assert!(!is_openapi("not a description"));
    }

    #[test]
    fn operations_become_requests_in_folders_with_variables() {
        let imported = import(SPEC).unwrap();
        let c = &imported.collection;
        assert_eq!(c.name, "Pets");
        // One folder (the tag) and the operation without a tag at the top.
        let Item::Folder(pets) = &c.items[0] else {
            panic!("the folder of the tag");
        };
        assert_eq!(pets.name, "pets");
        let Item::Request(list) = &pets.items[0] else {
            panic!("a request");
        };
        assert_eq!(
            (list.name.as_str(), list.method),
            ("List pets", Method::Get)
        );
        assert_eq!(list.url, "{{baseUrl}}/pets");
        assert_eq!(
            list.params[0],
            Pair {
                enabled: true,
                key: "limit".into(),
                value: "10".into()
            }
        );
        assert!(!list.params[1].enabled, "an optional parameter starts off");
        assert_eq!(list.auth.kind, AuthKind::Bearer);
        let Item::Request(add) = &pets.items[1] else {
            panic!("a request");
        };
        assert_eq!(add.name, "addPet");
        assert_eq!(add.body.kind, BodyKind::Json);
        let body: Value = serde_json::from_str(&add.body.text).unwrap();
        assert_eq!(body["name"], "Rex");
        assert_eq!(body["kind"], "dog");
        assert_eq!(body["tags"], serde_json::json!(["string"]));
        let Item::Request(remove) = &c.items[1] else {
            panic!("a request");
        };
        assert_eq!(remove.url, "{{baseUrl}}/pets/{{petId}}");
        let value = |key: &str| {
            imported
                .variables
                .iter()
                .find(|v| v.key == key)
                .map(|v| v.value.clone())
        };
        assert_eq!(
            value("baseUrl").as_deref(),
            Some("https://api.example.com/v1")
        );
        assert_eq!(value("petId").as_deref(), Some("5"));
        assert!(value("token").is_some(), "the token of the sign-in");
    }

    #[test]
    fn a_swagger_2_description_gives_its_server_and_body() {
        let spec = r#"
swagger: "2.0"
info: {title: Old}
host: example.org
basePath: /api
schemes: [http]
paths:
  /items:
    post:
      parameters:
        - {name: item, in: body, schema: {type: object, properties: {n: {type: integer}}}}
"#;
        let imported = import(spec).unwrap();
        let Item::Request(r) = &imported.collection.items[0] else {
            panic!("a request");
        };
        assert_eq!(r.method, Method::Post);
        assert_eq!(r.body.kind, BodyKind::Json);
        assert!(r.body.text.contains("\"n\": 0"));
        assert_eq!(imported.variables[0].value, "http://example.org/api");
    }

    #[test]
    fn an_operation_security_replaces_the_global_one() {
        let spec = r#"{"openapi": "3.0.0", "security": [{"b": []}],
            "components": {"securitySchemes": {"b": {"type": "http", "scheme": "bearer"}}},
            "paths": {"/open": {"get": {"security": []}}, "/shut": {"get": {}}}}"#;
        let imported = import(spec).unwrap();
        let mut kinds = Vec::new();
        for item in &imported.collection.items {
            match item {
                Item::Request(r) => kinds.push(r.auth.kind),
                Item::Folder(f) => {
                    for i in &f.items {
                        if let Item::Request(r) = i {
                            kinds.push(r.auth.kind);
                        }
                    }
                }
            }
        }
        assert!(kinds.contains(&AuthKind::Bearer) && kinds.contains(&AuthKind::None));
    }

    #[test]
    fn a_relative_server_url_gets_a_host() {
        let spec = r#"{"openapi": "3.0.0", "servers": [{"url": "/v1"}], "paths": {}}"#;
        assert_eq!(base_url(&parse(spec).unwrap()), "http://localhost/v1");
    }

    #[test]
    fn a_reference_that_loops_does_not_hang() {
        let spec = r##"{"openapi": "3.0.0", "paths": {"/a": {"post": {"requestBody": {"content": {
            "application/json": {"schema": {"$ref": "#/components/schemas/Node"}}}}}}},
            "components": {"schemas": {"Node": {"type": "object", "properties": {
                "next": {"$ref": "#/components/schemas/Node"}}}}}}"##;
        let imported = import(spec).unwrap();
        let Item::Request(r) = &imported.collection.items[0] else {
            panic!("a request");
        };
        assert!(r.body.text.contains("next"));
    }

    #[test]
    fn a_wide_schema_that_contains_itself_stays_small() {
        let props: String = (0..20)
            .map(|i| format!("\"p{i}\": {{\"$ref\": \"#/components/schemas/Node\"}}"))
            .collect::<Vec<_>>()
            .join(",");
        let root: Value = serde_json::from_str(&format!(
            r##"{{"components": {{"schemas": {{"Node": {{"type": "object", "properties": {{{props}}}}}}}}}}}"##
        ))
        .unwrap();
        let value = example(
            &root,
            &serde_json::json!({"$ref": "#/components/schemas/Node"}),
            0,
        );
        assert!(value.to_string().len() < 2000);
    }
}

#[cfg(test)]
mod export_tests {
    use super::*;

    #[test]
    fn a_collection_is_written_as_a_description_and_read_back() {
        let mut list = Request::new("List pets");
        list.method = Method::Get;
        list.url = "https://pets.test/v1/pets/{{id}}?limit=2".into();
        list.params.push(Pair::new("limit", "2"));
        list.examples.push(Example {
            name: "ok".into(),
            status: 200,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: r#"{"id": 1, "name": "rex", "tags": ["a"]}"#.into(),
            time: String::new(),
        });
        let mut add = Request::new("Add pet");
        add.method = Method::Post;
        add.url = "https://pets.test/v1/pets".into();
        add.body = Body {
            kind: BodyKind::Json,
            text: r#"{"name": "rex", "age": 3}"#.into(),
            ..Body::default()
        };
        let collection = Collection {
            name: "Pets".into(),
            items: vec![Item::Request(list), Item::Request(add)],
            ..Collection::default()
        };
        let text = export(&collection);
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["openapi"], "3.0.3");
        assert_eq!(value["servers"][0]["url"], "https://pets.test");
        let get = &value["paths"]["/v1/pets/{id}"]["get"];
        assert_eq!(get["parameters"][0]["in"], "path");
        assert_eq!(get["parameters"][1]["name"], "limit");
        assert_eq!(
            get["responses"]["200"]["content"]["application/json"]["schema"]["properties"]["id"]
                ["type"],
            "integer"
        );
        let post = &value["paths"]["/v1/pets"]["post"];
        assert_eq!(
            post["requestBody"]["content"]["application/json"]["schema"]["properties"]["age"]
                ["type"],
            "integer"
        );
        // And our own reader takes it back.
        let back = import(&text).unwrap();
        assert_eq!(back.collection.count(), 2);
    }
}
