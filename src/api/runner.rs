//! Running requests one after the other: a collection, a folder, a request;
//! once, or once for each row of a data file; with the values each request
//! kept given to the next; and the report of it, for a person (lines) or
//! for a machine (JUnit, JSON).

use std::collections::HashMap;

use serde_json::{json, Value};

use super::pipeline::{self, Job};

/// A request of a run, with where it is.
#[derive(Debug, Clone)]
pub struct Step {
    pub name: String,
    /// The folders it is in, as `Shop / Admin`.
    pub path: String,
    pub job: Job,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// One run for each row (its columns are variables); none: one run.
    pub rows: Vec<HashMap<String, String>>,
    /// A pause between two requests, in milliseconds.
    pub delay_ms: u64,
    /// Stop at the first request that fails.
    pub stop_on_failure: bool,
}

/// How one request of a run went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunResult {
    pub name: String,
    pub path: String,
    /// The row of the data file (from 1; 1 when there is none).
    pub iteration: usize,
    pub status: Option<u16>,
    pub ms: u64,
    pub error: Option<String>,
    /// The tests that passed, and the labels of those that failed.
    pub passed: usize,
    pub failed: Vec<String>,
    pub logs: Vec<String>,
}

impl RunResult {
    pub fn ok(&self) -> bool {
        self.error.is_none() && self.failed.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub results: Vec<RunResult>,
    /// The values kept along the way (to put in the environment).
    pub kept: Vec<(String, String)>,
    /// The run was stopped by a failure.
    pub stopped: bool,
    /// More than one run (a data file).
    pub iterations: usize,
}

impl Report {
    pub fn succeeded(&self) -> usize {
        self.results.iter().filter(|r| r.ok()).count()
    }

    pub fn failed(&self) -> usize {
        self.results.len() - self.succeeded()
    }
}

/// Runs the steps.
pub async fn run(steps: Vec<Step>, base: HashMap<String, String>, options: &Options) -> Report {
    let rounds = options.rows.len().max(1);
    let mut report = Report {
        iterations: rounds,
        ..Report::default()
    };
    let mut first = true;
    'rounds: for round in 0..rounds {
        let mut vars = base.clone();
        if let Some(row) = options.rows.get(round) {
            vars.extend(row.clone());
        }
        for step in &steps {
            if !first && options.delay_ms > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(options.delay_ms)).await;
            }
            first = false;
            let mut job = step.job.clone();
            // What the folders give is the weakest; the environment, the row
            // and what was kept along the way go over it.
            job.vars.extend(vars.clone());
            let mut result = RunResult {
                name: step.name.clone(),
                path: step.path.clone(),
                iteration: round + 1,
                status: None,
                ms: 0,
                error: None,
                passed: 0,
                failed: Vec::new(),
                logs: Vec::new(),
            };
            match pipeline::send(job, None).await {
                Ok((response, sent)) => {
                    let judged = pipeline::judge(&sent, &response);
                    for (variable, value) in judged.kept {
                        if let Ok(value) = value {
                            vars.insert(variable.clone(), value.clone());
                            report.kept.retain(|(k, _)| *k != variable);
                            report.kept.push((variable, value));
                        }
                    }
                    result.status = Some(response.status);
                    result.ms = response.ms;
                    result.passed = judged.outcomes.iter().filter(|o| o.passed).count();
                    result.failed = judged
                        .outcomes
                        .iter()
                        .filter(|o| !o.passed)
                        .map(|o| {
                            if o.actual.is_empty() {
                                o.label.clone()
                            } else {
                                format!("{} ({})", o.label, o.actual)
                            }
                        })
                        .collect();
                    result.logs = judged.logs;
                }
                Err(error) => result.error = Some(error),
            }
            let bad = !result.ok();
            report.results.push(result);
            if bad && options.stop_on_failure {
                report.stopped = true;
                break 'rounds;
            }
        }
    }
    report
}

// ------------------------------------------------------------------ data

fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match (quoted, c) {
            (true, '"') => {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            }
            (true, c) => field.push(c),
            (false, '"') => quoted = true,
            (false, ',') => row.push(std::mem::take(&mut field)),
            (false, '\r') => {}
            (false, '\n') => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            (false, c) => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|r| !(r.len() == 1 && r[0].trim().is_empty()));
    rows
}

/// The rows of a data file: a CSV with its names on the first line, or a
/// JSON list of objects.
pub fn parse_data(text: &str) -> Result<Vec<HashMap<String, String>>, String> {
    if text.trim_start().starts_with('[') {
        let value: Value = serde_json::from_str(text)
            .map_err(|e| t!("api.err_not_json", error = e).to_string())?;
        let list = value.as_array().cloned().unwrap_or_default();
        return list
            .iter()
            .map(|item| {
                item.as_object()
                    .map(|map| {
                        map.iter()
                            .map(|(k, v)| {
                                (
                                    k.clone(),
                                    match v {
                                        Value::String(s) => s.clone(),
                                        other => other.to_string(),
                                    },
                                )
                            })
                            .collect()
                    })
                    .ok_or_else(|| t!("api.err_data_rows").to_string())
            })
            .collect();
    }
    let mut rows = csv_rows(text).into_iter();
    let Some(names) = rows.next() else {
        return Ok(Vec::new());
    };
    let names: Vec<String> = names.iter().map(|n| n.trim().to_string()).collect();
    Ok(rows
        .map(|row| {
            names
                .iter()
                .cloned()
                .zip(row)
                .filter(|(name, _)| !name.is_empty())
                .collect()
        })
        .collect())
}

// ---------------------------------------------------------------- reports

/// The report as lines of text: a title, then a line for each request.
pub fn lines(report: &Report, title: &str) -> Vec<String> {
    let mut lines = vec![t!(
        "api.run_summary",
        name = title,
        ok = report.succeeded(),
        bad = report.failed()
    )
    .to_string()];
    if report.stopped {
        lines.push(t!("api.run_stopped_on_failure").to_string());
    }
    for r in &report.results {
        let mark = if r.ok() { "✓" } else { "✗" };
        let how = match (&r.error, r.status) {
            (Some(e), _) => e.clone(),
            (None, Some(s)) => format!("{s} · {} ms · {}", r.ms, t!("api.run_tests", n = r.passed)),
            _ => String::new(),
        };
        let round = if report.iterations > 1 {
            format!("[{}] ", r.iteration)
        } else {
            String::new()
        };
        lines.push(format!("{mark} {round}{} — {how}", r.name));
        for f in &r.failed {
            lines.push(format!("      ✗ {f}"));
        }
        for log in &r.logs {
            lines.push(format!("      › {log}"));
        }
    }
    lines
}

fn xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\n' | '\r' | '\t') => {}
            c => out.push(c),
        }
    }
    out
}

/// The report as JUnit XML (what the tools of CI read): a suite for each
/// round, a test case for each request.
pub fn junit(report: &Report, title: &str) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let time = |ms: u64| format!("{:.3}", ms as f64 / 1000.0);
    let total: u64 = report.results.iter().map(|r| r.ms).sum();
    out.push_str(&format!(
        "<testsuites name=\"{}\" tests=\"{}\" failures=\"{}\" time=\"{}\">\n",
        xml(title),
        report.results.len(),
        report.failed(),
        time(total)
    ));
    for round in 1..=report.iterations.max(1) {
        let cases: Vec<&RunResult> = report
            .results
            .iter()
            .filter(|r| r.iteration == round)
            .collect();
        if cases.is_empty() {
            continue;
        }
        let name = if report.iterations > 1 {
            format!("{title} [{round}]")
        } else {
            title.to_string()
        };
        out.push_str(&format!(
            "  <testsuite name=\"{}\" tests=\"{}\" failures=\"{}\" time=\"{}\">\n",
            xml(&name),
            cases.len(),
            cases.iter().filter(|r| !r.ok()).count(),
            time(cases.iter().map(|r| r.ms).sum())
        ));
        for r in cases {
            out.push_str(&format!(
                "    <testcase classname=\"{}\" name=\"{}\" time=\"{}\"",
                xml(if r.path.is_empty() { title } else { &r.path }),
                xml(&r.name),
                time(r.ms)
            ));
            let mut inner = String::new();
            if let Some(e) = &r.error {
                inner.push_str(&format!("      <error message=\"{}\"/>\n", xml(e)));
            }
            if !r.failed.is_empty() {
                inner.push_str(&format!(
                    "      <failure message=\"{}\">{}</failure>\n",
                    xml(&r.failed[0]),
                    xml(&r.failed.join("\n"))
                ));
            }
            if !r.logs.is_empty() {
                inner.push_str(&format!(
                    "      <system-out>{}</system-out>\n",
                    xml(&r.logs.join("\n"))
                ));
            }
            if inner.is_empty() {
                out.push_str("/>\n");
            } else {
                out.push_str(&format!(">\n{inner}    </testcase>\n"));
            }
        }
        out.push_str("  </testsuite>\n");
    }
    out.push_str("</testsuites>\n");
    out
}

/// The report as JSON.
pub fn json(report: &Report, title: &str) -> String {
    let results: Vec<Value> = report
        .results
        .iter()
        .map(|r| {
            json!({
                "name": r.name, "folder": r.path, "iteration": r.iteration,
                "ok": r.ok(), "status": r.status, "ms": r.ms, "error": r.error,
                "passed": r.passed, "failed": r.failed, "logs": r.logs,
            })
        })
        .collect();
    serde_json::to_string_pretty(&json!({
        "name": title,
        "requests": report.results.len(),
        "succeeded": report.succeeded(),
        "failed": report.failed(),
        "stopped": report.stopped,
        "iterations": report.iterations,
        "results": results,
    }))
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::model::{Check, CheckSource, Extract, Request};

    fn run_it(steps: Vec<Step>, options: Options) -> Report {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(run(steps, HashMap::new(), &options))
    }

    fn json_answer(body: &str) -> Vec<u8> {
        crate::api::testing::answer("200 OK", &["Content-Type: application/json"], body)
    }

    fn step(name: &str, request: Request) -> Step {
        Step {
            name: name.into(),
            path: "Shop / Admin".into(),
            job: Job {
                request,
                ..Job::default()
            },
        }
    }

    #[test]
    fn what_the_folders_give_is_used_and_a_row_goes_over_it() {
        let _guard = crate::api::store::test_lock();
        let (port, seen) =
            crate::api::testing::serve(|_| vec![json_answer("{}"), json_answer("{}")]);
        let mut request = Request::new("r");
        request.url = format!("http://127.0.0.1:{port}/{{{{kind}}}}/{{{{who}}}}");
        let mut one = step("r", request);
        // `kind` comes from a folder, `who` too but a row of data replaces it.
        one.job.vars = HashMap::from([
            ("kind".to_string(), "folderkind".to_string()),
            ("who".to_string(), "folderwho".to_string()),
        ]);
        let options = Options {
            rows: vec![
                HashMap::from([("who".to_string(), "row1".to_string())]),
                HashMap::new(),
            ],
            ..Options::default()
        };
        run_it(vec![one], options);
        let lines: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.request_line.clone())
            .collect();
        assert!(lines[0].contains("/folderkind/row1"), "{lines:?}");
        assert!(lines[1].contains("/folderkind/folderwho"), "{lines:?}");
    }

    #[test]
    fn a_run_chains_the_requests_with_what_each_one_kept() {
        let _guard = crate::api::store::test_lock();
        // The first answer gives an id, the second one is asked for it.
        let (port, seen) = crate::api::testing::serve(|_| {
            vec![json_answer(r#"{"id": 42}"#), json_answer(r#"{"ok": true}"#)]
        });
        let mut first = Request::new("create");
        first.url = format!("http://127.0.0.1:{port}/create");
        first.extracts = vec![Extract {
            variable: "id".into(),
            path: "id".into(),
            ..Extract::default()
        }];
        let mut second = Request::new("read");
        second.url = format!("http://127.0.0.1:{port}/items/{{{{id}}}}");
        second.checks = vec![
            Check::default(),
            Check {
                source: CheckSource::Json,
                name: "ok".into(),
                expected: "false".into(),
                ..Check::default()
            },
        ];
        let report = run_it(
            vec![step("create", first), step("read", second)],
            Options::default(),
        );
        assert_eq!(report.kept, vec![("id".to_string(), "42".to_string())]);
        assert_eq!(report.results.len(), 2);
        assert_eq!(report.results[0].status, Some(200));
        assert_eq!(
            (report.results[1].passed, report.results[1].failed.len()),
            (1, 1)
        );
        assert!(
            seen.lock().unwrap()[1].request_line.contains("/items/42"),
            "{}",
            seen.lock().unwrap()[1].request_line
        );
        assert_eq!((report.succeeded(), report.failed()), (1, 1));
    }

    #[test]
    fn a_request_that_cannot_be_sent_is_a_result_and_the_run_goes_on() {
        let mut bad = Request::new("down");
        bad.url = "http://127.0.0.1:1/".into();
        let report = run_it(vec![step("down", bad)], Options::default());
        assert!(report.results[0].error.is_some() && report.kept.is_empty());
    }

    #[test]
    fn a_data_file_runs_it_once_for_each_row_and_a_failure_can_stop_it() {
        let _guard = crate::api::store::test_lock();
        let (port, seen) = crate::api::testing::serve(|_| {
            vec![
                crate::api::testing::answer("200 OK", &[], "a"),
                crate::api::testing::answer("500 Internal Server Error", &[], "b"),
                crate::api::testing::answer("200 OK", &[], "c"),
            ]
        });
        let mut request = Request::new("get");
        request.url = format!("http://127.0.0.1:{port}/users/{{{{user}}}}");
        request.checks = vec![Check::default()];
        let rows = parse_data("user,role\nann,admin\nbob,\"dev, lead\"\ncy,dev\n").unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1]["role"], "dev, lead");
        let report = run_it(
            vec![step("get", request.clone())],
            Options {
                rows: rows.clone(),
                ..Options::default()
            },
        );
        assert_eq!(report.results.len(), 3);
        assert_eq!(
            report
                .results
                .iter()
                .map(|r| r.iteration)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        let asked: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.request_line.clone())
            .collect();
        assert!(asked[0].contains("/users/ann") && asked[2].contains("/users/cy"));
        assert_eq!((report.succeeded(), report.failed()), (2, 1));
        // Stopped at the first failure: the third row is not run.
        let (port, seen) = crate::api::testing::serve(|_| {
            vec![
                crate::api::testing::answer("500 Internal Server Error", &[], "x"),
                crate::api::testing::answer("200 OK", &[], "y"),
            ]
        });
        request.url = format!("http://127.0.0.1:{port}/u/{{{{user}}}}");
        let report = run_it(
            vec![step("get", request)],
            Options {
                rows,
                stop_on_failure: true,
                delay_ms: 5,
            },
        );
        assert!(report.stopped && report.results.len() == 1);
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn data_files_are_read_as_csv_or_json() {
        assert!(parse_data("").unwrap().is_empty());
        let csv = parse_data("\u{feff}a,b\r\n1,\"x\"\"y\"\r\n\r\n2\r\n").unwrap();
        assert_eq!(csv.len(), 2);
        assert_eq!(csv[0]["b"], "x\"y");
        assert_eq!(csv[1].get("b"), None);
        let json = parse_data(r#"[{"a": 1, "b": "t", "c": true}, {"a": 2}]"#).unwrap();
        assert_eq!(json[0]["a"], "1");
        assert_eq!(json[0]["c"], "true");
        assert!(parse_data("[1, 2]").is_err());
        assert!(parse_data("[nope").is_err());
    }

    #[test]
    fn the_report_is_written_for_people_and_for_machines() {
        let report = Report {
            iterations: 1,
            stopped: false,
            kept: vec![],
            results: vec![
                RunResult {
                    name: "ok <1>".into(),
                    path: "Shop".into(),
                    iteration: 1,
                    status: Some(200),
                    ms: 1500,
                    error: None,
                    passed: 2,
                    failed: vec![],
                    logs: vec![],
                },
                RunResult {
                    name: "bad".into(),
                    path: "".into(),
                    iteration: 1,
                    status: Some(500),
                    ms: 20,
                    error: None,
                    passed: 0,
                    failed: vec!["status equals 200 (500)".into()],
                    logs: vec!["hello & bye".into()],
                },
                RunResult {
                    name: "down".into(),
                    path: "".into(),
                    iteration: 1,
                    status: None,
                    ms: 0,
                    error: Some("refused".into()),
                    passed: 0,
                    failed: vec![],
                    logs: vec![],
                },
            ],
        };
        let xml = junit(&report, "Shop");
        assert!(xml.starts_with("<?xml"));
        assert!(
            xml.contains("<testsuites name=\"Shop\" tests=\"3\" failures=\"2\" time=\"1.520\">")
        );
        assert!(xml.contains("name=\"ok &lt;1&gt;\"") && xml.contains("time=\"1.500\"/>"));
        assert!(xml.contains("<failure message=\"status equals 200 (500)\">"));
        assert!(xml.contains("<error message=\"refused\"/>"));
        assert!(xml.contains("<system-out>hello &amp; bye</system-out>"));
        let parsed: Value = serde_json::from_str(&json(&report, "Shop")).unwrap();
        assert_eq!(parsed["failed"], 2);
        assert_eq!(parsed["results"][1]["failed"][0], "status equals 200 (500)");
        let text = lines(&report, "Shop");
        assert!(text[0].contains("Shop") && text[1].starts_with('✓'));
        assert!(text.iter().any(|l| l.contains("› hello & bye")));
    }
}
