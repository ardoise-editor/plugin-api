//! Bruno collections: the `.bru` files of a folder (a request each, a folder
//! of the disk for a folder), read as a collection.

use std::path::Path;

use super::model::{
    Auth, AuthKind, Body, BodyKind, Check, CheckOp, CheckSource, Collection, Environment, Extract,
    ExtractSource, Folder, Item, Method, OAuthFlow, Pair, Request, Scope, Variable,
};
use super::postman::Imported;

/// A block of a `.bru` file: its name and its lines (without their indent).
struct Block {
    name: String,
    lines: Vec<String>,
}

fn blocks(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut current: Option<Block> = None;
    for line in text.lines() {
        match &mut current {
            None => {
                let head = line.trim_end();
                if let Some(name) = head.strip_suffix('{') {
                    let name = name.trim();
                    if !name.is_empty() && !name.contains(' ') {
                        current = Some(Block {
                            name: name.to_string(),
                            lines: Vec::new(),
                        });
                    }
                } else if let Some(name) = head.strip_suffix('[') {
                    // `vars:secret [` … `]`
                    let name = name.trim();
                    if !name.is_empty() {
                        current = Some(Block {
                            name: name.to_string(),
                            lines: vec!["[".into()],
                        });
                    }
                }
            }
            Some(block) => {
                let closes =
                    line == "}" || (line == "]" && block.lines.first().is_some_and(|l| l == "["));
                if closes {
                    out.extend(current.take());
                } else {
                    block
                        .lines
                        .push(line.strip_prefix("  ").unwrap_or(line).to_string());
                }
            }
        }
    }
    out
}

/// The `key: value` lines of a block; a key that starts with `~` is off.
fn entries(block: &Block) -> Vec<(bool, String, String)> {
    block
        .lines
        .iter()
        .filter_map(|l| {
            let (key, value) = l.split_once(':')?;
            let key = key.trim();
            let (on, key) = match key.strip_prefix('~') {
                Some(k) => (false, k.trim()),
                None => (true, key),
            };
            (!key.is_empty()).then(|| (on, key.to_string(), value.trim().to_string()))
        })
        .collect()
}

fn pairs(block: &Block) -> Vec<Pair> {
    entries(block)
        .into_iter()
        .map(|(enabled, key, value)| Pair {
            enabled,
            key,
            value,
        })
        .collect()
}

fn get(block: &Block, key: &str) -> String {
    entries(block)
        .into_iter()
        .find(|(_, k, _)| k == key)
        .map(|(_, _, v)| v)
        .unwrap_or_default()
}

fn text_of(block: &Block) -> String {
    block.lines.join("\n")
}

/// The check an assertion of Bruno (`res.status: eq 200`) comes to.
fn assertion(key: &str, value: &str) -> Option<Check> {
    let (source, name) = if key == "res.status" {
        (CheckSource::Status, String::new())
    } else if key == "res.responseTime" {
        (CheckSource::Time, String::new())
    } else if let Some(h) = key.strip_prefix("res.headers.") {
        (CheckSource::Header, h.to_string())
    } else if key == "res.body" {
        (CheckSource::Body, String::new())
    } else if let Some(p) = key.strip_prefix("res.body.") {
        (CheckSource::Json, p.to_string())
    } else {
        let p = key.strip_prefix("res.body[")?;
        (CheckSource::Json, format!("[{p}"))
    };
    let (op, expected) = value.split_once(' ').unwrap_or((value, ""));
    let expected = expected
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .to_string();
    let op = match op {
        "eq" => CheckOp::Equals,
        "neq" => CheckOp::NotEquals,
        "gt" | "gte" => CheckOp::Greater,
        "lt" | "lte" => CheckOp::Less,
        "contains" => CheckOp::Contains,
        "notContains" => CheckOp::NotContains,
        "matches" => CheckOp::Matches,
        "isDefined" => CheckOp::Exists,
        "in" => CheckOp::In,
        "isString" | "isNumber" | "isBoolean" | "isArray" | "isJson" => {
            let kind = match op {
                "isString" => "string",
                "isNumber" => "number",
                "isBoolean" => "boolean",
                "isArray" => "array",
                _ => "object",
            };
            return Some(Check {
                enabled: true,
                source,
                name,
                op: CheckOp::TypeIs,
                expected: kind.into(),
            });
        }
        _ => return None,
    };
    Some(Check {
        enabled: true,
        source,
        name,
        op,
        expected,
    })
}

/// Reads one `.bru` file of a request: the request, its place in the
/// folder (`seq`), what could not be kept.
pub fn parse_request(text: &str, warnings: &mut Vec<String>) -> Option<(Request, u64)> {
    let all = blocks(text);
    let meta = all.iter().find(|b| b.name == "meta")?;
    let name = get(meta, "name");
    let seq = get(meta, "seq").parse().unwrap_or(0);
    let mut request = Request::new(&name);
    request.auth.kind = AuthKind::Inherit;
    let verb = all
        .iter()
        .find(|b| Method::parse(&b.name).is_some() && !b.name.contains(':'))?;
    request.method = Method::parse(&verb.name)?;
    request.url = get(verb, "url");
    let body_mode = get(verb, "body");
    let auth_mode = get(verb, "auth");
    let mut scripts = false;
    for block in &all {
        match block.name.as_str() {
            "params:query" => request.params.extend(pairs(block)),
            "headers" => request.headers.extend(pairs(block)),
            "body:json" => {
                request.body = Body {
                    kind: BodyKind::Json,
                    text: text_of(block),
                    ..Body::default()
                }
            }
            "body:text" | "body:xml" => {
                request.body = Body {
                    kind: BodyKind::Text,
                    text: text_of(block),
                    ..Body::default()
                }
            }
            "body:graphql" => {
                request.body.kind = BodyKind::GraphQl;
                request.body.text = text_of(block);
            }
            "body:graphql:vars" => {
                request.body.kind = BodyKind::GraphQl;
                request.body.variables = text_of(block);
            }
            "body:form-urlencoded" => {
                request.body = Body {
                    kind: BodyKind::Form,
                    form: pairs(block),
                    ..Body::default()
                }
            }
            "body:multipart-form" => {
                let fields = pairs(block)
                    .into_iter()
                    .map(|mut p| {
                        if let Some(path) = p
                            .value
                            .strip_prefix("@file(")
                            .and_then(|v| v.strip_suffix(')'))
                        {
                            p.value = format!("@{path}");
                        }
                        p
                    })
                    .collect();
                request.body = Body {
                    kind: BodyKind::Multipart,
                    form: fields,
                    ..Body::default()
                }
            }
            "auth:bearer" if auth_mode == "bearer" => {
                request.auth = Auth {
                    kind: AuthKind::Bearer,
                    token: get(block, "token"),
                    ..Auth::default()
                }
            }
            "auth:basic" if auth_mode == "basic" => {
                request.auth = Auth {
                    kind: AuthKind::Basic,
                    username: get(block, "username"),
                    password: get(block, "password"),
                    ..Auth::default()
                }
            }
            "auth:digest" if auth_mode == "digest" => {
                request.auth = Auth {
                    kind: AuthKind::Digest,
                    username: get(block, "username"),
                    password: get(block, "password"),
                    ..Auth::default()
                }
            }
            "auth:awsv4" if auth_mode == "awsv4" => {
                request.auth = Auth {
                    kind: AuthKind::AwsSigV4,
                    access_key: get(block, "accessKeyId"),
                    secret_key: get(block, "secretAccessKey"),
                    session_token: get(block, "sessionToken"),
                    service: get(block, "service"),
                    region: get(block, "region"),
                    ..Auth::default()
                }
            }
            "auth:apikey" if auth_mode == "apikey" => {
                request.auth = Auth {
                    kind: AuthKind::ApiKey,
                    key_name: get(block, "key"),
                    key_value: get(block, "value"),
                    key_in_header: get(block, "placement") != "queryparams",
                    ..Auth::default()
                }
            }
            name if name.starts_with("auth:oauth2") && auth_mode == "oauth2" => {
                request.auth = Auth {
                    kind: AuthKind::OAuth2,
                    oauth_flow: match get(block, "grant_type").as_str() {
                        "authorization_code" => OAuthFlow::AuthorizationCode,
                        "password" => OAuthFlow::Password,
                        _ => OAuthFlow::ClientCredentials,
                    },
                    token_url: get(block, "access_token_url"),
                    auth_url: get(block, "authorization_url"),
                    redirect_uri: get(block, "callback_url"),
                    client_id: get(block, "client_id"),
                    client_secret: get(block, "client_secret"),
                    scope: get(block, "scope"),
                    username: get(block, "username"),
                    password: get(block, "password"),
                    ..Auth::default()
                }
            }
            "vars:post-response" => {
                for (on, variable, path) in entries(block) {
                    let path = path
                        .strip_prefix("res.body.")
                        .map(str::to_string)
                        .or_else(|| path.strip_prefix("res.body").map(str::to_string));
                    if let Some(path) = path {
                        request.extracts.push(Extract {
                            enabled: on,
                            variable,
                            source: ExtractSource::Json,
                            path,
                        });
                    } else {
                        scripts = true;
                    }
                }
            }
            "assert" => {
                for (on, key, value) in entries(block) {
                    match assertion(&key, &value) {
                        Some(mut check) => {
                            check.enabled = on;
                            request.checks.push(check);
                        }
                        None => scripts = true,
                    }
                }
            }
            "script:pre-request" | "script:post-response" | "tests" => scripts = true,
            _ => {}
        }
    }
    if matches!(body_mode.as_str(), "none") {
        request.body = Body::default();
    }
    if auth_mode == "none" {
        request.auth = Auth::default();
    }
    if scripts {
        warnings.push(t!("api.warn_bruno_scripts", name = name.as_str()).to_string());
    }
    Some((request, seq))
}

/// A `.bru` file of a collection or a folder: what it gives to what it holds.
fn parse_scope(text: &str) -> (Scope, String) {
    let all = blocks(text);
    let name = all
        .iter()
        .find(|b| b.name == "meta")
        .map(|b| get(b, "name"))
        .unwrap_or_default();
    let mut scope = Scope::default();
    let mut mode = String::new();
    for block in &all {
        match block.name.as_str() {
            "headers" => scope.headers = pairs(block),
            "vars:pre-request" => scope.vars = pairs(block),
            "auth" => mode = get(block, "mode"),
            _ => {}
        }
    }
    for block in &all {
        scope.auth = match (block.name.as_str(), mode.as_str()) {
            ("auth:bearer", "bearer") => Auth {
                kind: AuthKind::Bearer,
                token: get(block, "token"),
                ..Auth::default()
            },
            ("auth:basic", "basic") => Auth {
                kind: AuthKind::Basic,
                username: get(block, "username"),
                password: get(block, "password"),
                ..Auth::default()
            },
            _ => continue,
        };
    }
    if mode == "none" {
        scope.auth = Auth::default();
    }
    (scope, name)
}

fn read_folder(dir: &Path, warnings: &mut Vec<String>, depth: usize) -> Vec<Item> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<std::path::PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    let mut requests: Vec<(u64, String, Item)> = Vec::new();
    for path in paths {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if path.is_dir() {
            if matches!(file_name.as_str(), "environments" | "node_modules")
                || file_name.starts_with('.')
                || depth > 32
            {
                continue;
            }
            let (scope, meta_name) = std::fs::read_to_string(path.join("folder.bru"))
                .map(|t| parse_scope(&t))
                .unwrap_or_default();
            requests.push((
                u64::MAX / 2,
                file_name.clone(),
                Item::Folder(Folder {
                    name: if meta_name.is_empty() {
                        file_name
                    } else {
                        meta_name
                    },
                    items: read_folder(&path, warnings, depth + 1),
                    scope,
                    ..Folder::default()
                }),
            ));
        } else if file_name.ends_with(".bru")
            && !matches!(file_name.as_str(), "folder.bru" | "collection.bru")
        {
            if let Some((request, seq)) = std::fs::read_to_string(&path)
                .ok()
                .and_then(|t| parse_request(&t, warnings))
            {
                requests.push((seq, file_name, Item::Request(request)));
            }
        }
    }
    requests.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    requests.into_iter().map(|(_, _, i)| i).collect()
}

fn environment(text: &str, name: &str) -> Environment {
    let all = blocks(text);
    let secrets: Vec<String> = all
        .iter()
        .filter(|b| b.name == "vars:secret")
        .flat_map(|b| b.lines.iter())
        .map(|l| l.trim().trim_end_matches(',').to_string())
        .filter(|l| !l.is_empty() && l != "[" && l != "]")
        .collect();
    let mut vars: Vec<Variable> = all
        .iter()
        .filter(|b| b.name == "vars")
        .flat_map(pairs)
        .map(|p| Variable {
            enabled: p.enabled,
            key: p.key,
            value: p.value,
            secret: false,
        })
        .collect();
    for name in secrets {
        vars.push(Variable {
            key: name,
            secret: true,
            ..Variable::default()
        });
    }
    Environment {
        id: 0,
        name: name.to_string(),
        vars,
    }
}

/// Whether a folder is a collection of Bruno.
pub fn is_collection(dir: &Path) -> bool {
    dir.join("bruno.json").is_file()
        || std::fs::read_dir(dir)
            .map(|e| {
                e.flatten()
                    .any(|f| f.path().extension().is_some_and(|x| x == "bru"))
            })
            .unwrap_or(false)
}

/// Reads a folder of Bruno.
pub fn import_dir(dir: &Path) -> Result<Imported, String> {
    if !is_collection(dir) {
        return Err(t!("api.err_not_bruno").to_string());
    }
    let mut warnings = Vec::new();
    let name = std::fs::read_to_string(dir.join("bruno.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["name"].as_str().map(str::to_string))
        .or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "Bruno".into());
    let scope = std::fs::read_to_string(dir.join("collection.bru"))
        .map(|t| parse_scope(&t).0)
        .unwrap_or_default();
    let items = read_folder(dir, &mut warnings, 0);
    let mut environments = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir.join("environments")) {
        let mut files: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        files.sort();
        for file in files {
            if file.extension().is_some_and(|e| e == "bru") {
                if let (Ok(text), Some(stem)) = (std::fs::read_to_string(&file), file.file_stem()) {
                    environments.push(environment(&text, &stem.to_string_lossy()));
                }
            }
        }
    }
    Ok(Imported {
        collection: Collection {
            name,
            items,
            scope,
            ..Collection::default()
        },
        variables: Vec::new(),
        warnings,
        environments,
    })
}

/// Reads a single `.bru` file as a collection of one request.
pub fn import_file(text: &str) -> Result<Imported, String> {
    let mut warnings = Vec::new();
    let (request, _) =
        parse_request(text, &mut warnings).ok_or_else(|| t!("api.err_not_bruno").to_string())?;
    Ok(Imported {
        collection: Collection {
            name: request.name.clone(),
            items: vec![Item::Request(request)],
            ..Collection::default()
        },
        warnings,
        ..Imported::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const REQUEST: &str = "meta {\n  name: Create user\n  type: http\n  seq: 2\n}\n\npost {\n  url: {{base}}/users\n  body: json\n  auth: bearer\n}\n\nparams:query {\n  page: 1\n  ~debug: true\n}\n\nheaders {\n  Accept: application/json\n}\n\nauth:bearer {\n  token: {{token}}\n}\n\nbody:json {\n  {\n    \"name\": \"ann\"\n  }\n}\n\nvars:post-response {\n  id: res.body.data.id\n  odd: bru.getEnvVar('x')\n}\n\nassert {\n  res.status: eq 201\n  res.body.name: isString\n  ~res.headers.x-id: isDefined\n  res.responseTime: lt 800\n  res.body.n: gt 1\n}\n\nscript:post-response {\n  bru.setVar('a', 1)\n}\n";

    #[test]
    fn a_request_file_is_read_with_its_tests_and_values() {
        let mut warnings = Vec::new();
        let (r, seq) = parse_request(REQUEST, &mut warnings).unwrap();
        assert_eq!(
            (r.name.as_str(), seq, r.method),
            ("Create user", 2, Method::Post)
        );
        assert_eq!(r.url, "{{base}}/users");
        assert_eq!(
            r.params,
            vec![
                Pair::new("page", "1"),
                Pair {
                    enabled: false,
                    key: "debug".into(),
                    value: "true".into()
                }
            ]
        );
        assert_eq!(r.headers, vec![Pair::new("Accept", "application/json")]);
        assert_eq!(
            (r.auth.kind, r.auth.token.as_str()),
            (AuthKind::Bearer, "{{token}}")
        );
        assert_eq!(r.body.kind, BodyKind::Json);
        let json: serde_json::Value = serde_json::from_str(&r.body.text).unwrap();
        assert_eq!(json["name"], "ann");
        assert_eq!(r.extracts.len(), 1);
        assert_eq!(
            (r.extracts[0].variable.as_str(), r.extracts[0].path.as_str()),
            ("id", "data.id")
        );
        let ops: Vec<(CheckSource, CheckOp, bool)> = r
            .checks
            .iter()
            .map(|c| (c.source, c.op, c.enabled))
            .collect();
        assert_eq!(
            ops,
            vec![
                (CheckSource::Status, CheckOp::Equals, true),
                (CheckSource::Json, CheckOp::TypeIs, true),
                (CheckSource::Header, CheckOp::Exists, false),
                (CheckSource::Time, CheckOp::Less, true),
                (CheckSource::Json, CheckOp::Greater, true),
            ]
        );
        assert_eq!(r.checks[0].expected, "201");
        // The scripts are in another language: they are said, not kept.
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("Create user"));
    }

    #[test]
    fn other_kinds_of_body_and_sign_in_are_read() {
        let gql = "meta {\n  name: G\n  seq: 1\n}\nget {\n  url: u\n  body: graphql\n  auth: none\n}\nbody:graphql {\n  { me { id } }\n}\nbody:graphql:vars {\n  {\"a\": 1}\n}\n";
        let (r, _) = parse_request(gql, &mut Vec::new()).unwrap();
        assert_eq!(r.body.kind, BodyKind::GraphQl);
        assert_eq!(
            (r.body.text.trim(), r.body.variables.trim()),
            ("{ me { id } }", "{\"a\": 1}")
        );
        assert_eq!(r.auth.kind, AuthKind::None);
        let form = "meta {\n  name: F\n}\nput {\n  url: u\n  body: multipartForm\n  auth: inherit\n}\nbody:multipart-form {\n  a: 1\n  f: @file(/tmp/x.png)\n}\n";
        let (r, _) = parse_request(form, &mut Vec::new()).unwrap();
        assert_eq!(r.body.kind, BodyKind::Multipart);
        assert_eq!(r.body.form[1], Pair::new("f", "@/tmp/x.png"));
        assert_eq!(r.auth.kind, AuthKind::Inherit);
        assert!(parse_request("nothing", &mut Vec::new()).is_none());
        assert!(import_file("nothing").is_err());
        assert_eq!(import_file(REQUEST).unwrap().collection.count(), 1);
    }

    #[test]
    fn a_folder_of_files_is_a_collection_with_folders_environments_and_scope() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("bruno.json"),
            r#"{"name": "Shop", "version": "1"}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("collection.bru"),
            "headers {\n  X-App: shop\n}\nauth {\n  mode: bearer\n}\nauth:bearer {\n  token: {{token}}\n}\nvars:pre-request {\n  base: https://shop.test\n}\n",
        )
        .unwrap();
        std::fs::write(
            root.join("b.bru"),
            "meta {\n  name: Second\n  seq: 2\n}\nget {\n  url: u2\n}\n",
        )
        .unwrap();
        std::fs::write(
            root.join("a.bru"),
            "meta {\n  name: First\n  seq: 1\n}\nget {\n  url: u1\n}\n",
        )
        .unwrap();
        std::fs::create_dir(root.join("Admin")).unwrap();
        std::fs::write(
            root.join("Admin/folder.bru"),
            "meta {\n  name: Admin area\n}\nheaders {\n  X-Admin: 1\n}\n",
        )
        .unwrap();
        std::fs::write(
            root.join("Admin/c.bru"),
            "meta {\n  name: Deep\n  seq: 1\n}\ndelete {\n  url: u3\n}\n",
        )
        .unwrap();
        std::fs::create_dir(root.join("environments")).unwrap();
        std::fs::write(
            root.join("environments/Local.bru"),
            "vars {\n  host: localhost\n  ~off: 1\n}\nvars:secret [\n  api_key,\n  other\n]\n",
        )
        .unwrap();
        let got = import_dir(root).unwrap();
        assert_eq!(got.collection.name, "Shop");
        assert_eq!(
            got.collection.scope.headers,
            vec![Pair::new("X-App", "shop")]
        );
        assert_eq!(got.collection.scope.auth.kind, AuthKind::Bearer);
        assert_eq!(
            got.collection.scope.vars,
            vec![Pair::new("base", "https://shop.test")]
        );
        let names: Vec<String> = got
            .collection
            .items
            .iter()
            .map(|i| match i {
                Item::Folder(f) => format!("[{}]", f.name),
                Item::Request(r) => r.name.clone(),
            })
            .collect();
        assert_eq!(names, vec!["First", "Second", "[Admin area]"]);
        let Item::Folder(admin) = &got.collection.items[2] else {
            panic!()
        };
        assert_eq!(admin.scope.headers[0].key, "X-Admin");
        assert_eq!(admin.items.len(), 1);
        assert_eq!(got.environments.len(), 1);
        let env = &got.environments[0];
        assert_eq!(env.name, "Local");
        assert_eq!(
            env.vars
                .iter()
                .map(|v| (v.key.as_str(), v.secret, v.enabled))
                .collect::<Vec<_>>(),
            vec![
                ("host", false, true),
                ("off", false, false),
                ("api_key", true, true),
                ("other", true, true)
            ]
        );
        assert!(import_dir(tempfile::tempdir().unwrap().path()).is_err());
    }
}
