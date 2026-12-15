//! Insomnia exports (the JSON of version 4, and the YAML of version 5):
//! workspaces, folders, requests and environments, read as a collection.

use serde_json::Value;

use super::model::{
    Auth, AuthKind, Body, BodyKind, Collection, Folder, Item, Method, OAuthFlow, Pair, Request,
    Variable,
};
use super::postman::Imported;

/// Whether a text is an export of Insomnia (JSON or YAML).
pub fn is_insomnia(text: &str) -> bool {
    parse(text).is_some()
}

fn parse(text: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(text)
        .ok()
        .or_else(|| serde_norway::from_str(text).ok())?;
    let v4 = value["_type"] == "export" && value["resources"].is_array();
    let v5 = value["type"]
        .as_str()
        .is_some_and(|t| t.contains("insomnia.rest"));
    (v4 || v5).then_some(value)
}

fn s(v: &Value) -> String {
    match v {
        Value::String(t) => t.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// `{{ _.name }}` is Insomnia's way to say `{{name}}`.
fn template(text: &str, warnings: &mut Vec<String>) -> String {
    // `{% uuid 'v4' %}`, `{% response … %}`: tags that only Insomnia runs.
    let mut rest_tags = text;
    while let Some(start) = rest_tags.find("{%") {
        let after = &rest_tags[start + 2..];
        let end = after.find("%}").unwrap_or(after.len());
        let w = t!("api.warn_insomnia_tag", tag = after[..end].trim()).to_string();
        if !warnings.contains(&w) {
            warnings.push(w);
        }
        rest_tags = &after[(end + 2).min(after.len())..];
    }
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = after[..end].trim();
        match name.strip_prefix("_.") {
            Some(var) => out.push_str(&format!("{{{{{}}}}}", var.trim())),
            None => {
                if name.contains('(') || name.contains("response") {
                    let w = t!("api.warn_insomnia_tag", tag = name).to_string();
                    if !warnings.contains(&w) {
                        warnings.push(w);
                    }
                }
                out.push_str(&format!("{{{{{name}}}}}"));
            }
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

fn pairs(list: &Value, warnings: &mut Vec<String>) -> Vec<Pair> {
    list.as_array()
        .into_iter()
        .flatten()
        .map(|p| Pair {
            enabled: !p["disabled"].as_bool().unwrap_or(false),
            key: template(&s(&p["name"]), warnings),
            value: template(&s(&p["value"]), warnings),
        })
        .collect()
}

fn auth(a: &Value, warnings: &mut Vec<String>) -> Auth {
    if a["disabled"].as_bool().unwrap_or(false) {
        return Auth::default();
    }
    let mut t = |v: &Value| template(&s(v), warnings);
    match a["type"].as_str().unwrap_or("") {
        "bearer" => Auth {
            kind: AuthKind::Bearer,
            token: t(&a["token"]),
            ..Auth::default()
        },
        "basic" => Auth {
            kind: AuthKind::Basic,
            username: t(&a["username"]),
            password: t(&a["password"]),
            ..Auth::default()
        },
        "digest" => Auth {
            kind: AuthKind::Digest,
            username: t(&a["username"]),
            password: t(&a["password"]),
            ..Auth::default()
        },
        "apikey" => Auth {
            kind: AuthKind::ApiKey,
            key_name: t(&a["key"]),
            key_value: t(&a["value"]),
            key_in_header: a["addTo"].as_str() != Some("queryParams"),
            ..Auth::default()
        },
        "iam" | "awsiam" => Auth {
            kind: AuthKind::AwsSigV4,
            access_key: t(&a["accessKeyId"]),
            secret_key: t(&a["secretAccessKey"]),
            session_token: t(&a["sessionToken"]),
            region: t(&a["region"]),
            service: t(&a["service"]),
            ..Auth::default()
        },
        "oauth2" => Auth {
            kind: AuthKind::OAuth2,
            oauth_flow: match a["grantType"].as_str().unwrap_or("") {
                "authorization_code" => OAuthFlow::AuthorizationCode,
                "password" => OAuthFlow::Password,
                _ => OAuthFlow::ClientCredentials,
            },
            token_url: t(&a["accessTokenUrl"]),
            auth_url: t(&a["authorizationUrl"]),
            redirect_uri: t(&a["redirectUrl"]),
            client_id: t(&a["clientId"]),
            client_secret: t(&a["clientSecret"]),
            scope: t(&a["scope"]),
            username: t(&a["username"]),
            password: t(&a["password"]),
            ..Auth::default()
        },
        _ => Auth::default(),
    }
}

fn request(r: &Value, warnings: &mut Vec<String>) -> Request {
    let mut out = Request::new(&template(&s(&r["name"]), warnings));
    out.method = Method::parse(r["method"].as_str().unwrap_or("GET")).unwrap_or_default();
    out.url = template(&s(&r["url"]), warnings);
    out.params = pairs(&r["parameters"], warnings);
    out.headers = pairs(&r["headers"], warnings);
    out.auth = auth(&r["authentication"], warnings);
    let body = &r["body"];
    let mime = s(&body["mimeType"]).to_ascii_lowercase();
    if mime.contains("graphql") {
        let parsed: Value = serde_json::from_str(&s(&body["text"])).unwrap_or(Value::Null);
        out.body = Body {
            kind: BodyKind::GraphQl,
            text: template(&s(&parsed["query"]), warnings),
            variables: if parsed["variables"].is_null() {
                String::new()
            } else {
                template(&parsed["variables"].to_string(), warnings)
            },
            ..Body::default()
        };
        out.headers
            .retain(|h| !h.key.eq_ignore_ascii_case("content-type"));
    } else if mime.contains("x-www-form-urlencoded") {
        out.body = Body {
            kind: BodyKind::Form,
            form: pairs(&body["params"], warnings),
            ..Body::default()
        };
    } else if mime.contains("multipart") {
        let fields = body["params"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                let name = template(&s(&p["name"]), warnings);
                if s(&p["type"]) == "file" {
                    Pair::new(&name, &format!("@{}", s(&p["fileName"])))
                } else {
                    Pair::new(&name, &template(&s(&p["value"]), warnings))
                }
            })
            .collect();
        out.body = Body {
            kind: BodyKind::Multipart,
            form: fields,
            ..Body::default()
        };
    } else if !s(&body["text"]).is_empty() {
        out.body = Body {
            kind: if mime.contains("json") {
                BodyKind::Json
            } else {
                BodyKind::Text
            },
            text: template(&s(&body["text"]), warnings),
            ..Body::default()
        };
    } else if body["fileName"].is_string() {
        out.body = Body {
            kind: BodyKind::File,
            file: s(&body["fileName"]),
            ..Body::default()
        };
    }
    out
}

fn variables(data: &Value) -> Vec<Variable> {
    data.as_object()
        .into_iter()
        .flatten()
        .filter(|(_, v)| !v.is_object() && !v.is_array())
        .map(|(k, v)| Variable {
            key: k.clone(),
            value: s(v),
            ..Variable::default()
        })
        .collect()
}

fn read_v4(value: &Value, warnings: &mut Vec<String>) -> (Collection, Vec<Variable>) {
    let resources = value["resources"].as_array().cloned().unwrap_or_default();
    let name = resources
        .iter()
        .find(|r| r["_type"] == "workspace")
        .map(|w| s(&w["name"]))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Insomnia".to_string());
    let root_id = resources
        .iter()
        .find(|r| r["_type"] == "workspace")
        .map(|w| s(&w["_id"]))
        .unwrap_or_default();
    fn children(
        resources: &[Value],
        parent: &str,
        warnings: &mut Vec<String>,
        depth: usize,
    ) -> Vec<Item> {
        let mut own: Vec<&Value> = resources
            .iter()
            .filter(|r| {
                s(&r["parentId"]) == parent
                    && matches!(
                        s(&r["_type"]).as_str(),
                        "request" | "request_group" | "grpc_request"
                    )
            })
            .collect();
        // Insomnia keeps its own order.
        own.sort_by(|a, b| {
            a["metaSortKey"]
                .as_f64()
                .partial_cmp(&b["metaSortKey"].as_f64())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        own.into_iter()
            .filter_map(|r| match s(&r["_type"]).as_str() {
                "request" => Some(Item::Request(request(r, warnings))),
                "request_group" if depth < 32 => Some(Item::Folder(Folder {
                    name: template(&s(&r["name"]), warnings),
                    items: children(resources, &s(&r["_id"]), warnings, depth + 1),
                    ..Folder::default()
                })),
                _ => None,
            })
            .collect()
    }
    let items = children(&resources, &root_id, warnings, 0);
    let vars = resources
        .iter()
        .filter(|r| r["_type"] == "environment" && s(&r["parentId"]) == root_id)
        .flat_map(|r| variables(&r["data"]))
        .collect();
    (
        Collection {
            name,
            items,
            ..Collection::default()
        },
        vars,
    )
}

fn read_v5(value: &Value, warnings: &mut Vec<String>) -> (Collection, Vec<Variable>) {
    fn items(list: &Value, warnings: &mut Vec<String>, depth: usize) -> Vec<Item> {
        list.as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| {
                if r["children"].is_array() && depth < 32 {
                    Some(Item::Folder(Folder {
                        name: template(&s(&r["name"]), warnings),
                        items: items(&r["children"], warnings, depth + 1),
                        ..Folder::default()
                    }))
                } else if r["url"].is_string() || r["method"].is_string() {
                    Some(Item::Request(request(r, warnings)))
                } else {
                    None
                }
            })
            .collect()
    }
    (
        Collection {
            name: s(&value["name"])
                .trim()
                .to_string()
                .chars()
                .collect::<String>(),
            items: items(&value["collection"], warnings, 0),
            ..Collection::default()
        },
        variables(&value["environments"]["data"]),
    )
}

/// Reads an export of Insomnia.
pub fn import(text: &str) -> Result<Imported, String> {
    let value = parse(text).ok_or_else(|| t!("api.err_not_insomnia").to_string())?;
    let mut warnings = Vec::new();
    let (mut collection, variables) = if value["_type"] == "export" {
        read_v4(&value, &mut warnings)
    } else {
        read_v5(&value, &mut warnings)
    };
    if collection.name.is_empty() {
        collection.name = "Insomnia".into();
    }
    Ok(Imported {
        collection,
        variables,
        warnings,
        ..Imported::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const V4: &str = r#"{"_type": "export", "__export_format": 4, "resources": [
      {"_id": "wrk_1", "_type": "workspace", "name": "Shop", "parentId": null},
      {"_id": "env_1", "_type": "environment", "parentId": "wrk_1", "name": "Base", "data": {"base": "https://shop.test", "nested": {"a": 1}, "n": 3}},
      {"_id": "fld_1", "_type": "request_group", "parentId": "wrk_1", "name": "Users", "metaSortKey": 2},
      {"_id": "req_2", "_type": "request", "parentId": "fld_1", "name": "Create", "method": "POST",
       "url": "{{ _.base }}/users", "metaSortKey": 1,
       "headers": [{"name": "X-A", "value": "{{ _.token }}", "disabled": true}],
       "parameters": [{"name": "dry", "value": "1"}],
       "body": {"mimeType": "application/json", "text": "{\"a\": 1}"},
       "authentication": {"type": "bearer", "token": "{{ _.token }}"}},
      {"_id": "req_1", "_type": "request", "parentId": "wrk_1", "name": "Ping", "method": "GET",
       "url": "{{ _.base }}/ping?x={% uuid 'v4' %}", "metaSortKey": 1,
       "authentication": {"type": "basic", "username": "u", "password": "p"}},
      {"_id": "req_3", "_type": "request", "parentId": "wrk_1", "name": "Graph", "method": "POST", "url": "{{ _.base }}/graphql", "metaSortKey": 3,
       "body": {"mimeType": "application/graphql", "text": "{\"query\": \"{ me }\", \"variables\": {\"a\": 1}}"},
       "authentication": {"type": "oauth2", "grantType": "authorization_code", "accessTokenUrl": "https://t", "clientId": "c"}},
      {"_id": "req_4", "_type": "request", "parentId": "wrk_1", "name": "Upload", "method": "POST", "url": "u", "metaSortKey": 4,
       "body": {"mimeType": "multipart/form-data", "params": [{"name": "f", "type": "file", "fileName": "/a.png"}, {"name": "t", "value": "x"}]},
       "authentication": {"type": "apikey", "key": "K", "value": "V", "addTo": "queryParams"}}
    ]}"#;

    #[test]
    fn an_export_of_version_4_is_read_with_its_folders_and_variables() {
        assert!(is_insomnia(V4) && !is_insomnia("{}") && !is_insomnia("text"));
        let got = import(V4).unwrap();
        assert_eq!(got.collection.name, "Shop");
        let names: Vec<String> = got
            .collection
            .items
            .iter()
            .map(|i| match i {
                Item::Folder(f) => format!("folder {}", f.name),
                Item::Request(r) => r.name.clone(),
            })
            .collect();
        assert_eq!(names, vec!["Ping", "folder Users", "Graph", "Upload"]);
        let Item::Request(ping) = &got.collection.items[0] else {
            panic!()
        };
        assert!(ping.url.starts_with("{{base}}/ping"), "{}", ping.url);
        assert_eq!(ping.auth.kind, AuthKind::Basic);
        let Item::Folder(users) = &got.collection.items[1] else {
            panic!()
        };
        let Item::Request(create) = &users.items[0] else {
            panic!()
        };
        assert_eq!(create.url, "{{base}}/users");
        assert_eq!(create.auth.token, "{{token}}");
        assert!(!create.headers[0].enabled && create.headers[0].value == "{{token}}");
        assert_eq!(create.params, vec![Pair::new("dry", "1")]);
        assert_eq!(create.body.kind, BodyKind::Json);
        let Item::Request(graph) = &got.collection.items[2] else {
            panic!()
        };
        assert_eq!(graph.body.kind, BodyKind::GraphQl);
        assert_eq!(
            (graph.body.text.as_str(), graph.body.variables.as_str()),
            ("{ me }", "{\"a\":1}")
        );
        assert_eq!(graph.auth.oauth_flow, OAuthFlow::AuthorizationCode);
        let Item::Request(up) = &got.collection.items[3] else {
            panic!()
        };
        assert_eq!(up.body.form[0], Pair::new("f", "@/a.png"));
        assert_eq!(
            (up.auth.kind, up.auth.key_in_header),
            (AuthKind::ApiKey, false)
        );
        let vars: Vec<(&str, &str)> = got
            .variables
            .iter()
            .map(|v| (v.key.as_str(), v.value.as_str()))
            .collect();
        assert_eq!(vars, vec![("base", "https://shop.test"), ("n", "3")]);
        assert!(got.warnings.iter().any(|w| w.contains("uuid")));
    }

    #[test]
    fn an_export_of_version_5_in_yaml_is_read_too() {
        let yaml = "type: collection.insomnia.rest/5.0\nname: Pets\ncollection:\n  - name: Admin\n    children:\n      - name: List\n        method: GET\n        url: '{{ _.host }}/pets'\n        headers:\n          - name: Accept\n            value: application/json\n  - name: Root\n    method: DELETE\n    url: https://x/y\nenvironments:\n  data:\n    host: https://pets.test\n";
        assert!(is_insomnia(yaml));
        let got = import(yaml).unwrap();
        assert_eq!(got.collection.name, "Pets");
        assert_eq!(got.collection.items.len(), 2);
        let Item::Folder(admin) = &got.collection.items[0] else {
            panic!()
        };
        let Item::Request(list) = &admin.items[0] else {
            panic!()
        };
        assert_eq!(
            (list.url.as_str(), list.headers.len()),
            ("{{host}}/pets", 1)
        );
        assert_eq!(got.variables[0].key, "host");
        assert!(import("nothing").is_err());
    }
}
