//! `api run`: the runner without the editor, for a build server or a shell.
//!
//! ```text
//! api run <collection> [--env NAME|FILE] [--var k=v] [--data FILE]
//!         [--delay MS] [--bail] [--folder NAME] [--request NAME]
//!         [--junit FILE] [--json FILE] [--data-dir DIR] [--insecure]
//! ```
//!
//! `<collection>` is a file (Postman, OpenAPI, HAR, Insomnia, `.bru`), a
//! folder of Bruno or, with `--data-dir`, the name of a collection of the
//! plugin. The exit code is 0 when everything passed, 1 when a request
//! or a test failed, 2 when the command was wrong.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::api::model::{Collection, Item};
use crate::api::{bruno, har, http, insomnia, openapi, pipeline, postman, runner};

#[derive(Debug, Default, PartialEq)]
pub struct Args {
    pub source: String,
    pub env: Option<String>,
    pub vars: Vec<(String, String)>,
    pub data: Option<PathBuf>,
    pub delay_ms: u64,
    pub bail: bool,
    pub folder: Option<String>,
    pub request: Option<String>,
    pub junit: Option<PathBuf>,
    pub json: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub insecure: bool,
}

pub fn parse(args: &[String]) -> Result<Args, String> {
    let mut out = Args::default();
    let mut it = args.iter();
    let value = |name: &str, it: &mut std::slice::Iter<String>| {
        it.next()
            .cloned()
            .ok_or_else(|| t!("api.cli_needs_value", name = name).to_string())
    };
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--env" => out.env = Some(value("--env", &mut it)?),
            "--var" => {
                let v = value("--var", &mut it)?;
                let (k, v) = v
                    .split_once('=')
                    .ok_or_else(|| t!("api.cli_var_form", value = v.as_str()).to_string())?;
                out.vars.push((k.to_string(), v.to_string()));
            }
            "--data" => out.data = Some(value("--data", &mut it)?.into()),
            "--delay" => {
                let v = value("--delay", &mut it)?;
                out.delay_ms = v.parse().map_err(|_| {
                    t!("api.cli_number", name = "--delay", value = v.as_str()).to_string()
                })?;
            }
            "--bail" => out.bail = true,
            "--folder" => out.folder = Some(value("--folder", &mut it)?),
            "--request" => out.request = Some(value("--request", &mut it)?),
            "--junit" => out.junit = Some(value("--junit", &mut it)?.into()),
            "--json" => out.json = Some(value("--json", &mut it)?.into()),
            "--data-dir" => out.data_dir = Some(value("--data-dir", &mut it)?.into()),
            "--insecure" => out.insecure = true,
            other if other.starts_with("--") => {
                return Err(t!("api.cli_unknown", name = other).to_string())
            }
            other => {
                if !out.source.is_empty() {
                    return Err(t!("api.cli_unknown", name = other).to_string());
                }
                out.source = other.to_string();
            }
        }
    }
    if out.source.is_empty() {
        return Err(t!("api.cli_usage").to_string());
    }
    Ok(out)
}

fn read_collection(
    source: &str,
    stored: &[Collection],
) -> Result<(Collection, HashMap<String, String>), String> {
    let own = |i: crate::api::postman::Imported| {
        let vars = i
            .variables
            .into_iter()
            .filter(|v| v.enabled)
            .map(|v| (v.key, v.value))
            .collect();
        (i.collection, vars)
    };
    let path = Path::new(source);
    if path.is_dir() {
        return Ok(own(bruno::import_dir(path)?));
    }
    if path.is_file() {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{source}: {e}"))?;
        let imported = match openapi::import_if_openapi(&text) {
            Some(read) => read,
            None if har::is_har(&text) => har::import(&text),
            None if insomnia::is_insomnia(&text) => insomnia::import(&text),
            None if path.extension().is_some_and(|e| e == "bru") => bruno::import_file(&text),
            None => postman::import_collection(&text),
        }?;
        return Ok(own(imported));
    }
    stored
        .iter()
        .find(|c| c.name == source)
        .cloned()
        .map(|c| (c, HashMap::new()))
        .ok_or_else(|| t!("api.cli_not_found", name = source).to_string())
}

fn find(items: &[Item], name: &str, folder: bool) -> Option<u64> {
    items.iter().find_map(|i| match i {
        Item::Folder(f) if folder && f.name == name => Some(f.id),
        Item::Folder(f) => find(&f.items, name, folder),
        Item::Request(r) if !folder && (r.name == name || r.title() == name) => Some(r.id),
        Item::Request(_) => None,
    })
}

/// Runs the command; the text to print and the exit code.
pub fn run(args: &[String]) -> (String, i32) {
    let args = match parse(args) {
        Ok(a) => a,
        Err(e) => return (e, 2),
    };
    match execute(&args) {
        Ok((text, ok)) => (text, if ok { 0 } else { 1 }),
        Err(e) => (e, 2),
    }
}

fn execute(args: &Args) -> Result<(String, bool), String> {
    let mut stored = Vec::new();
    let mut env_vars: HashMap<String, String> = HashMap::new();
    if let Some(dir) = &args.data_dir {
        crate::fsutil::set_data_dir(dir.clone());
        let mut api = crate::state::Api::load();
        stored = std::mem::take(&mut api.collections);
        if let Some(name) = &args.env {
            if let Some(env) = api.environments.iter().find(|e| &e.name == name) {
                api.active_env = Some(env.id);
            }
        }
        env_vars = api.variables();
    }
    if let Some(env) = &args.env {
        // A file of Postman, when it is not the name of an environment kept.
        if env_vars.is_empty() && Path::new(env).is_file() {
            let text = std::fs::read_to_string(env).map_err(|e| format!("{env}: {e}"))?;
            let environment = postman::import_environment(&text)?;
            env_vars = environment
                .vars
                .into_iter()
                .filter(|v| v.enabled)
                .map(|v| (v.key, v.value))
                .collect();
        } else if env_vars.is_empty() {
            return Err(t!("api.cli_env_not_found", name = env.as_str()).to_string());
        }
    }
    let (mut collection, file_vars) = read_collection(&args.source, &stored)?;
    // What the file carries is the weakest: the environment and --var win.
    for (k, v) in file_vars {
        env_vars.entry(k).or_insert(v);
    }
    env_vars.extend(args.vars.iter().cloned());
    let mut next = 0;
    collection.id = 1;
    next += 1;
    collection.number(&mut next);
    let target = match (&args.folder, &args.request) {
        (Some(name), _) => Some(
            find(&collection.items, name, true)
                .ok_or_else(|| t!("api.cli_not_found", name = name.as_str()).to_string())?,
        ),
        (None, Some(name)) => Some(
            find(&collection.items, name, false)
                .ok_or_else(|| t!("api.cli_not_found", name = name.as_str()).to_string())?,
        ),
        _ => None,
    };
    let steps: Vec<runner::Step> = collection
        .steps(target)
        .into_iter()
        .map(|(path, request)| {
            let inherited = collection.inherited(request.id);
            let mut vars = inherited.vars.clone();
            vars.extend(env_vars.clone());
            runner::Step {
                name: request.title(),
                path,
                job: pipeline::Job {
                    request: request.with_scope(&inherited),
                    vars,
                    pre: inherited.pre_scripts,
                    post: inherited.post_scripts,
                },
            }
        })
        .collect();
    if steps.is_empty() {
        return Err(t!("api.cli_nothing").to_string());
    }
    let rows = match &args.data {
        Some(path) => {
            let text =
                std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
            runner::parse_data(&text)?
        }
        None => Vec::new(),
    };
    if args.insecure {
        http::set_network(http::Network {
            verify_tls: false,
            timeout_secs: 30,
            follow_redirects: true,
            ..http::Network::default()
        });
    }
    let options = runner::Options {
        rows,
        delay_ms: args.delay_ms,
        stop_on_failure: args.bail,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let report = runtime.block_on(runner::run(steps, env_vars, &options));
    let title = collection.name.clone();
    if let Some(path) = &args.junit {
        std::fs::write(path, runner::junit(&report, &title))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    if let Some(path) = &args.json {
        std::fs::write(path, runner::json(&report, &title))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok((
        runner::lines(&report, &title).join("\n"),
        report.failed() == 0 && !report.stopped,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::testing::serve;

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_arguments_are_read_and_the_wrong_ones_refused() {
        let a = parse(&strings(&[
            "c.json",
            "--env",
            "dev",
            "--var",
            "a=b=c",
            "--delay",
            "50",
            "--bail",
            "--junit",
            "o.xml",
            "--insecure",
        ]))
        .unwrap();
        assert_eq!(a.source, "c.json");
        assert_eq!(a.env.as_deref(), Some("dev"));
        assert_eq!(a.vars, vec![("a".to_string(), "b=c".to_string())]);
        assert_eq!((a.delay_ms, a.bail, a.insecure), (50, true, true));
        assert_eq!(a.junit, Some("o.xml".into()));
        for wrong in [
            vec![],
            vec!["c", "--nope"],
            vec!["c", "d"],
            vec!["c", "--delay", "x"],
            vec!["c", "--var", "novalue"],
            vec!["c", "--env"],
        ] {
            assert!(parse(&strings(&wrong)).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn a_collection_file_is_run_and_the_exit_code_tells_how_it_went() {
        let dir = tempfile::tempdir().unwrap();
        let (port, seen) = serve(|_| {
            let ok = |body: &str| {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes()
            };
            vec![ok(r#"{"id": 7}"#), ok("bad")]
        });
        let collection = serde_json::json!({
            "info": {"name": "Shop", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
            "variable": [{"key": "base", "value": format!("http://127.0.0.1:{port}")}],
            "item": [
                {"name": "first", "request": {"method": "GET", "url": "{{base}}/one"}},
                {"name": "second", "request": {"method": "GET", "url": "{{base}}/two?id={{id}}"}}
            ]
        });
        let file = dir.path().join("c.postman_collection.json");
        std::fs::write(&file, collection.to_string()).unwrap();
        let junit = dir.path().join("out.xml");
        let json = dir.path().join("out.json");
        let (text, code) = run(&strings(&[
            file.to_str().unwrap(),
            "--var",
            &format!("base=http://127.0.0.1:{port}"),
            "--var",
            "id=3",
            "--junit",
            junit.to_str().unwrap(),
            "--json",
            json.to_str().unwrap(),
        ]));
        assert_eq!(code, 0, "{text}");
        assert!(text.contains("first") && text.contains("second"), "{text}");
        assert!(seen.lock().unwrap()[1].request_line.contains("/two?id=3"));
        assert!(std::fs::read_to_string(&junit)
            .unwrap()
            .contains("<testsuite"));
        assert!(std::fs::read_to_string(&json)
            .unwrap()
            .contains("\"results\""));
        // The variable of the file itself is used when none is given.
        let (text, code) = run(&strings(&[
            file.to_str().unwrap(),
            "--var",
            "id=1",
            "--request",
            "first",
        ]));
        assert_eq!(code, 1, "{text}"); // the server only had two answers: this one is refused
        assert!(!text.contains("not valid"), "{text}");
        // A request that fails (nothing listens) makes the code 1.
        let (_, code) = run(&strings(&[
            file.to_str().unwrap(),
            "--var",
            "base=http://127.0.0.1:1",
            "--request",
            "first",
        ]));
        assert_eq!(code, 1);
        // What does not exist is a mistake of the command: 2.
        for wrong in [
            vec!["/no/such/file.json"],
            vec![file.to_str().unwrap(), "--folder", "nothing"],
            vec![file.to_str().unwrap(), "--env", "nope"],
        ] {
            assert_eq!(run(&strings(&wrong)).1, 2, "{wrong:?}");
        }
    }
}
