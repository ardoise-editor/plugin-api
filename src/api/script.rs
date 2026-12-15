//! Scripts that run before a request is made ready and on its answer.
//!
//! The language is Rhai (a small one, safe to run: no files, no network, a
//! cap on what a script may do). A script sees `env` (the variables), and
//! `request` before the request goes or `response` after it came back.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use rhai::{Dynamic, Engine, EvalAltResult, Scope};
use serde_json::Value;

use super::auth::{hmac_sha256, md5_hex, sha256_hex};
use super::checks::Outcome;
use super::http::Response;
use super::model::{percent_encode, BodyKind, Method, Pair, Request};

/// What the scripts did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Output {
    /// The variables that were set, in order (to keep in the environment).
    pub vars: Vec<(String, String)>,
    pub tests: Vec<Outcome>,
    pub logs: Vec<String>,
}

#[derive(Default)]
struct State {
    vars: HashMap<String, String>,
    set: Vec<(String, String)>,
    tests: Vec<Outcome>,
    logs: Vec<String>,
    request: Option<Request>,
}

type Shared = Arc<Mutex<State>>;

fn state(shared: &Shared) -> std::sync::MutexGuard<'_, State> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone)]
struct Env(Shared);

#[derive(Clone)]
struct Req(Shared);

#[derive(Clone)]
struct Resp(Arc<Response>);

fn to_text(value: &Dynamic) -> String {
    if value.is_unit() {
        String::new()
    } else if let Some(s) = value.read_lock::<rhai::ImmutableString>() {
        s.to_string()
    } else {
        match from_dynamic(value) {
            Value::String(s) => s,
            other => other.to_string(),
        }
    }
}

fn to_dynamic(value: &Value) -> Dynamic {
    match value {
        Value::Null => Dynamic::UNIT,
        Value::Bool(b) => Dynamic::from(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Dynamic::from(i),
            None => Dynamic::from(n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => Dynamic::from(s.clone()),
        Value::Array(list) => Dynamic::from(list.iter().map(to_dynamic).collect::<rhai::Array>()),
        Value::Object(map) => Dynamic::from(
            map.iter()
                .map(|(k, v)| (k.as_str().into(), to_dynamic(v)))
                .collect::<rhai::Map>(),
        ),
    }
}

fn from_dynamic(value: &Dynamic) -> Value {
    if value.is_unit() {
        Value::Null
    } else if let Ok(b) = value.as_bool() {
        Value::Bool(b)
    } else if let Ok(i) = value.as_int() {
        Value::from(i)
    } else if let Ok(f) = value.as_float() {
        serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number)
    } else if let Some(list) = value.read_lock::<rhai::Array>() {
        Value::Array(list.iter().map(from_dynamic).collect())
    } else if let Some(map) = value.read_lock::<rhai::Map>() {
        Value::Object(
            map.iter()
                .map(|(k, v)| (k.to_string(), from_dynamic(v)))
                .collect(),
        )
    } else {
        Value::String(value.to_string())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn fail(message: impl Into<String>) -> Box<EvalAltResult> {
    message.into().into()
}

fn engine(shared: &Shared) -> Engine {
    let mut engine = Engine::new();
    engine.set_max_operations(1_000_000);
    engine.set_max_call_levels(48);
    engine.set_max_expr_depths(64, 32);
    engine.set_max_string_size(8 * 1024 * 1024);
    engine.set_max_array_size(100_000);
    engine.set_max_map_size(100_000);
    engine.disable_symbol("eval");
    let started = std::time::Instant::now();
    engine.on_progress(move |_| {
        (started.elapsed() > std::time::Duration::from_secs(10))
            .then(|| Dynamic::from("the script took more than 10 seconds"))
    });
    let log = shared.clone();
    engine.on_print(move |text| state(&log).logs.push(text.to_string()));
    let log = shared.clone();
    engine.on_debug(move |text, _, _| state(&log).logs.push(text.to_string()));

    // The variables.
    engine.register_type_with_name::<Env>("Env");
    engine.register_fn("get", |env: &mut Env, name: &str| -> Dynamic {
        state(&env.0)
            .vars
            .get(name)
            .map_or(Dynamic::UNIT, |v| Dynamic::from(v.clone()))
    });
    engine.register_fn("has", |env: &mut Env, name: &str| {
        state(&env.0).vars.contains_key(name)
    });
    engine.register_fn("set", |env: &mut Env, name: &str, value: Dynamic| {
        let value = to_text(&value);
        let mut s = state(&env.0);
        s.vars.insert(name.to_string(), value.clone());
        s.set.retain(|(k, _)| k != name);
        s.set.push((name.to_string(), value));
    });

    // The request (before it goes).
    engine.register_type_with_name::<Req>("Request");
    engine.register_get_set(
        "url",
        |r: &mut Req| {
            state(&r.0)
                .request
                .as_ref()
                .map(|q| q.url.clone())
                .unwrap_or_default()
        },
        |r: &mut Req, v: String| {
            if let Some(q) = state(&r.0).request.as_mut() {
                q.url = v;
            }
        },
    );
    engine.register_get_set(
        "method",
        |r: &mut Req| {
            state(&r.0)
                .request
                .as_ref()
                .map(|q| q.method.as_str().to_string())
                .unwrap_or_default()
        },
        |r: &mut Req, v: String| {
            if let (Some(q), Some(m)) = (state(&r.0).request.as_mut(), Method::parse(&v)) {
                q.method = m;
            }
        },
    );
    engine.register_get_set(
        "body",
        |r: &mut Req| {
            state(&r.0)
                .request
                .as_ref()
                .map(|q| q.body.text.clone())
                .unwrap_or_default()
        },
        |r: &mut Req, v: String| {
            if let Some(q) = state(&r.0).request.as_mut() {
                q.body.text = v;
                if matches!(
                    q.body.kind,
                    BodyKind::None | BodyKind::Form | BodyKind::Multipart | BodyKind::File
                ) {
                    q.body.kind = BodyKind::Text;
                }
            }
        },
    );
    engine.register_fn("set_json", |r: &mut Req, value: Dynamic| {
        if let Some(q) = state(&r.0).request.as_mut() {
            q.body.text = from_dynamic(&value).to_string();
            q.body.kind = BodyKind::Json;
        }
    });
    engine.register_fn("header", |r: &mut Req, name: &str| -> Dynamic {
        state(&r.0)
            .request
            .as_ref()
            .and_then(|q| {
                q.headers
                    .iter()
                    .find(|h| h.enabled && h.key.trim().eq_ignore_ascii_case(name))
                    .map(|h| Dynamic::from(h.value.clone()))
            })
            .unwrap_or(Dynamic::UNIT)
    });
    engine.register_fn("set_header", |r: &mut Req, name: &str, value: Dynamic| {
        if let Some(q) = state(&r.0).request.as_mut() {
            q.headers
                .retain(|h| !h.key.trim().eq_ignore_ascii_case(name));
            q.headers.push(Pair::new(name, &to_text(&value)));
        }
    });
    engine.register_fn("remove_header", |r: &mut Req, name: &str| {
        if let Some(q) = state(&r.0).request.as_mut() {
            q.headers
                .retain(|h| !h.key.trim().eq_ignore_ascii_case(name));
        }
    });
    engine.register_fn("set_param", |r: &mut Req, name: &str, value: Dynamic| {
        if let Some(q) = state(&r.0).request.as_mut() {
            q.params.retain(|p| p.key.trim() != name);
            q.params.push(Pair::new(name, &to_text(&value)));
        }
    });

    // The answer.
    engine.register_type_with_name::<Resp>("Response");
    engine.register_get("status", |r: &mut Resp| r.0.status as i64);
    engine.register_get("reason", |r: &mut Resp| r.0.reason.clone());
    engine.register_get("ms", |r: &mut Resp| r.0.ms as i64);
    engine.register_get("url", |r: &mut Resp| r.0.url.clone());
    engine.register_get("body", |r: &mut Resp| r.0.text());
    engine.register_fn("text", |r: &mut Resp| r.0.text());
    engine.register_fn("header", |r: &mut Resp, name: &str| -> Dynamic {
        r.0.header(name)
            .map_or(Dynamic::UNIT, |v| Dynamic::from(v.to_string()))
    });
    engine.register_fn(
        "json",
        |r: &mut Resp| -> Result<Dynamic, Box<EvalAltResult>> {
            serde_json::from_slice::<Value>(&r.0.body)
                .map(|v| to_dynamic(&v))
                .map_err(|e| fail(format!("the body is not JSON: {e}")))
        },
    );

    // Tests and checks.
    let tests = shared.clone();
    engine.register_fn("test", move |name: &str, ok: bool| {
        state(&tests).tests.push(Outcome {
            passed: ok,
            label: name.to_string(),
            actual: String::new(),
        });
    });
    engine.register_fn(
        "assert",
        |ok: bool, message: &str| -> Result<(), Box<EvalAltResult>> {
            if ok {
                Ok(())
            } else {
                Err(fail(message))
            }
        },
    );

    // What scripts need to sign and to build values.
    engine.register_fn("md5", |t: &str| md5_hex(t.as_bytes()));
    engine.register_fn("sha256", |t: &str| sha256_hex(t.as_bytes()));
    engine.register_fn("hmac_sha256", |key: &str, t: &str| {
        hex(&hmac_sha256(key.as_bytes(), t.as_bytes()))
    });
    engine.register_fn("hmac_sha256_b64", |key: &str, t: &str| {
        STANDARD.encode(hmac_sha256(key.as_bytes(), t.as_bytes()))
    });
    engine.register_fn("base64_encode", |t: &str| STANDARD.encode(t.as_bytes()));
    engine.register_fn(
        "base64_decode",
        |t: &str| -> Result<String, Box<EvalAltResult>> {
            STANDARD
                .decode(t.trim())
                .or_else(|_| URL_SAFE_NO_PAD.decode(t.trim().trim_end_matches('=')))
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .map_err(|e| fail(format!("base64: {e}")))
        },
    );
    engine.register_fn("base64url_encode", |t: &str| {
        URL_SAFE_NO_PAD.encode(t.as_bytes())
    });
    engine.register_fn("hex_encode", |t: &str| hex(t.as_bytes()));
    engine.register_fn("url_encode", |t: &str| percent_encode(t, false));
    engine.register_fn("uuid", || {
        super::model::substitute("{{$guid}}", &HashMap::new(), &mut Vec::new())
    });
    engine.register_fn("timestamp", || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    });
    engine.register_fn("timestamp_ms", || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    });
    engine.register_fn("now_iso", || {
        chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
    });
    engine.register_fn("random_int", |low: i64, high: i64| {
        let (low, high) = (low.min(high), low.max(high));
        let span = (high - low + 1) as u64;
        low + (super::model::random_u64() % span.max(1)) as i64
    });
    engine.register_fn(
        "json_parse",
        |t: &str| -> Result<Dynamic, Box<EvalAltResult>> {
            serde_json::from_str::<Value>(t)
                .map(|v| to_dynamic(&v))
                .map_err(|e| fail(format!("JSON: {e}")))
        },
    );
    engine.register_fn("json_stringify", |v: Dynamic| from_dynamic(&v).to_string());
    engine
}

fn run(scripts: &[&str], shared: &Shared, scope_vars: impl Fn(&mut Scope)) -> Result<(), String> {
    let engine = engine(shared);
    for (n, script) in scripts
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.trim().is_empty())
    {
        let mut scope = Scope::new();
        scope.push_constant("env", Env(shared.clone()));
        scope_vars(&mut scope);
        engine
            .run_with_scope(&mut scope, script)
            .map_err(|e| t!("api.err_script", n = n + 1, error = e).to_string())?;
    }
    Ok(())
}

fn finish(shared: Shared) -> Output {
    let mut s = state(&shared);
    Output {
        vars: std::mem::take(&mut s.set),
        tests: std::mem::take(&mut s.tests),
        logs: std::mem::take(&mut s.logs),
    }
}

/// Runs the scripts that come before the request (the collection's, the
/// folders', then the request's): they may change the request and the
/// variables. An error stops the request.
pub fn run_pre(
    scripts: &[&str],
    request: &mut Request,
    vars: &mut HashMap<String, String>,
) -> Result<Output, String> {
    if scripts.iter().all(|s| s.trim().is_empty()) {
        return Ok(Output::default());
    }
    let shared: Shared = Arc::new(Mutex::new(State {
        vars: vars.clone(),
        request: Some(request.clone()),
        ..State::default()
    }));
    let result = run(scripts, &shared, |scope| {
        scope.push("request", Req(shared.clone()));
    });
    {
        let s = state(&shared);
        // What was done before an error stays done, like in the editor.
        if let Some(changed) = &s.request {
            *request = changed.clone();
        }
        *vars = s.vars.clone();
    }
    let output = finish(shared);
    result.map(|_| output)
}

/// Runs the scripts that come after the answer. An error is a test that
/// failed (the answer is there; the scripts are not what made it).
pub fn run_post(
    scripts: &[&str],
    response: &Response,
    vars: &mut HashMap<String, String>,
) -> Output {
    if scripts.iter().all(|s| s.trim().is_empty()) {
        return Output::default();
    }
    let shared: Shared = Arc::new(Mutex::new(State {
        vars: vars.clone(),
        ..State::default()
    }));
    let answer = Arc::new(response.clone());
    let result = run(scripts, &shared, |scope| {
        scope.push_constant("response", Resp(answer.clone()));
    });
    *vars = state(&shared).vars.clone();
    let mut output = finish(shared);
    if let Err(error) = result {
        output.tests.push(Outcome {
            passed: false,
            label: t!("api.script").to_string(),
            actual: error,
        });
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: u16, body: &str) -> Response {
        Response {
            status,
            body: body.as_bytes().to_vec(),
            headers: vec![("X-Id".into(), "7".into())],
            ms: 12,
            ..Response::default()
        }
    }

    #[test]
    fn a_script_before_the_request_changes_it_and_the_variables() {
        let mut request = Request::new("r");
        request.url = "https://x.test/a".into();
        let mut vars = HashMap::from([("secret".to_string(), "k".to_string())]);
        let output = run_pre(
            &[
                r#"request.set_header("X-Sig", hmac_sha256(env.get("secret"), "payload"));
                   request.url = request.url + "/b";
                   env.set("nonce", 42);
                   request.method = "post";
                   request.set_json(#{ a: 1, b: [true, "x"] });
                   print("signed");"#,
                r#"env.set("later", env.get("nonce") + "!");"#,
            ],
            &mut request,
            &mut vars,
        )
        .unwrap();
        assert_eq!(request.url, "https://x.test/a/b");
        assert_eq!(request.method, Method::Post);
        assert_eq!(request.body.kind, BodyKind::Json);
        let body: Value = serde_json::from_str(&request.body.text).unwrap();
        assert_eq!(body, serde_json::json!({"a": 1, "b": [true, "x"]}));
        let sig = request.headers.iter().find(|h| h.key == "X-Sig").unwrap();
        assert_eq!(
            sig.value,
            hex(&hmac_sha256(b"k", b"payload")),
            "the signature is the HMAC-SHA256 of the payload"
        );
        assert_eq!(vars["nonce"], "42");
        assert_eq!(vars["later"], "42!");
        assert_eq!(
            output.vars,
            vec![
                ("nonce".into(), "42".into()),
                ("later".into(), "42!".into())
            ]
        );
        assert_eq!(output.logs, vec!["signed"]);
    }

    #[test]
    fn a_script_after_the_answer_tests_it_and_keeps_values() {
        let mut vars = HashMap::new();
        let output = run_post(
            &[r#"
                let data = response.json();
                test("status is 200", response.status == 200);
                test("two items", data.items.len() == 2);
                test("header", response.header("x-id") == "7");
                env.set("first", data.items[0].id);
                env.set("name", data["items"][1]["name"]);
                test("this one fails", data.total > 10);
            "#],
            &answer(
                200,
                r#"{"items":[{"id":5,"name":"a"},{"id":6,"name":"b"}],"total":2}"#,
            ),
            &mut vars,
        );
        let passed: Vec<(&str, bool)> = output
            .tests
            .iter()
            .map(|t| (t.label.as_str(), t.passed))
            .collect();
        assert_eq!(
            passed,
            vec![
                ("status is 200", true),
                ("two items", true),
                ("header", true),
                ("this one fails", false)
            ]
        );
        assert_eq!(vars["first"], "5");
        assert_eq!(vars["name"], "b");
    }

    #[test]
    fn a_script_that_fails_is_told_and_one_that_never_ends_is_stopped() {
        let mut request = Request::new("r");
        let mut vars = HashMap::new();
        let error = run_pre(&["let x = ;"], &mut request, &mut vars).unwrap_err();
        assert!(error.contains('1'), "{error}");
        let error = run_pre(&["loop { }"], &mut request, &mut vars).unwrap_err();
        assert!(error.to_lowercase().contains("operations"), "{error}");
        // An error after the answer is a failed test, not a lost answer.
        let output = run_post(&["assert(false, \"nope\")"], &answer(200, ""), &mut vars);
        assert_eq!(output.tests.len(), 1);
        assert!(!output.tests[0].passed && output.tests[0].actual.contains("nope"));
        // The body is not JSON: said as it is.
        let output = run_post(&["response.json()"], &answer(200, "plain"), &mut vars);
        assert!(output.tests[0].actual.contains("not JSON"));
        // No `eval`, no way out of the sandbox.
        assert!(run_pre(&[r#"eval("1")"#], &mut request, &mut vars).is_err());
    }

    #[test]
    fn the_helpers_of_scripts_work() {
        let mut vars = HashMap::new();
        let output = run_post(
            &[r#"
                test("md5", md5("a") == "0cc175b9c0f1b6a831c399e269772661");
                test("sha256", sha256("") == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
                test("b64", base64_decode(base64_encode("héllo")) == "héllo");
                test("b64 url", base64url_encode("??>>") == "Pz8-Pg");
                test("url", url_encode("a b&c") == "a%20b%26c");
                test("uuid", uuid().len() == 36);
                test("time", timestamp() > 1600000000 && timestamp_ms() > 1600000000000);
                test("iso", now_iso().len() == 20);
                test("random", random_int(3, 3) == 3);
                let o = json_parse("{\"a\":[1,2.5,null]}");
                test("json", json_stringify(o) == "{\"a\":[1,2.5,null]}");
                test("none", env.get("nothing") == ());
                test("has", !env.has("nothing"));
            "#],
            &answer(200, ""),
            &mut vars,
        );
        let failed: Vec<&str> = output
            .tests
            .iter()
            .filter(|t| !t.passed)
            .map(|t| t.label.as_str())
            .collect();
        assert!(failed.is_empty(), "{failed:?} {:?}", output.tests);
        assert_eq!(output.tests.len(), 12);
    }
}
