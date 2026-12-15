//! What happens to a request from "send" to its verdict: the scripts that
//! come first, the sign-in that needs the network (OAuth 2.0), the request
//! itself, then the tests, the values kept and the scripts on the answer.

use std::collections::HashMap;

use super::checks::{self, Outcome};
use super::http::{self, OnLive, Response};
use super::model::{Auth, AuthKind, Request};
use super::script;

/// A request to send, with what it is sent with.
#[derive(Debug, Clone, Default)]
pub struct Job {
    /// The request as it is, its folders' headers and sign-in already in.
    pub request: Request,
    pub vars: HashMap<String, String>,
    /// The scripts of the collection and the folders (the request's own is
    /// in the request).
    pub pre: Vec<String>,
    pub post: Vec<String>,
}

/// What a sent request needs to be judged.
#[derive(Debug, Clone)]
pub struct Sent {
    pub request: Request,
    pub vars: HashMap<String, String>,
    pub post: Vec<String>,
    /// What the scripts before it did.
    pub before: script::Output,
}

/// The verdict on an answer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Judged {
    /// The tests, those of the request and those of its scripts.
    pub outcomes: Vec<Outcome>,
    /// The values to keep: the variable, and the value or why there is none.
    pub kept: Vec<(String, Result<String, String>)>,
    pub logs: Vec<String>,
}

/// Makes the request ready and sends it.
pub async fn send(job: Job, live: Option<OnLive>) -> Result<(Response, Sent), String> {
    let Job {
        mut request,
        mut vars,
        pre,
        post,
    } = job;
    let own = request.pre_script.clone();
    let scripts: Vec<&str> = pre
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(own.as_str()))
        .collect();
    let before = script::run_pre(&scripts, &mut request, &mut vars)?;
    if request.auth.kind == AuthKind::OAuth2 {
        let token = super::auth::access_token(&request.auth.substituted(&vars)).await?;
        request.auth = Auth {
            kind: AuthKind::Bearer,
            token,
            ..Auth::default()
        };
    }
    let resolved = request.resolve(&vars);
    let response = http::send_live(resolved, live).await?;
    Ok((
        response,
        Sent {
            request,
            vars,
            post,
            before,
        },
    ))
}

/// Tests an answer, keeps what the request asked to keep, runs the scripts
/// on it.
pub fn judge(sent: &Sent, response: &Response) -> Judged {
    let json = if sent.request.checks.iter().any(|c| c.enabled)
        || sent.request.extracts.iter().any(|e| e.enabled)
    {
        checks::parse(response)
    } else {
        None
    };
    let mut outcomes = checks::evaluate_with(&sent.request.checks, response, &sent.vars, &json);
    let mut kept = checks::extract_with(&sent.request.extracts, response, &json);
    let mut vars = sent.vars.clone();
    // What the scripts before set was kept too.
    for (name, value) in &sent.before.vars {
        kept.push((name.clone(), Ok(value.clone())));
    }
    let own = sent.request.post_script.clone();
    let scripts: Vec<&str> = sent
        .post
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(own.as_str()))
        .collect();
    let after = script::run_post(&scripts, response, &mut vars);
    outcomes.extend(after.tests);
    for (name, value) in after.vars {
        kept.push((name, Ok(value)));
    }
    let mut logs = sent.before.logs.clone();
    logs.extend(after.logs);
    Judged {
        outcomes,
        kept,
        logs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::model::{Check, CheckSource, Extract};

    fn run<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn scripts_tests_and_values_go_together() {
        let _guard = crate::api::store::test_lock();
        let (port, seen) = crate::api::testing::serve(|_| {
            vec![crate::api::testing::answer(
                "200 OK",
                &["Content-Type: application/json"],
                r#"{"id": 9, "ok": true}"#,
            )]
        });
        let mut request = Request::new("r");
        request.url = format!("http://127.0.0.1:{port}/items/{{{{id}}}}");
        request.pre_script =
            r#"env.set("id", 5); request.set_header("X-Sig", "s" + env.get("id"));"#.into();
        request.post_script =
            r#"test("own", response.json().ok); env.set("seen", response.json().id);"#.into();
        request.checks = vec![Check {
            source: CheckSource::Status,
            ..Check::default()
        }];
        request.extracts = vec![Extract {
            variable: "id2".into(),
            path: "id".into(),
            ..Extract::default()
        }];
        let job = Job {
            request,
            vars: HashMap::new(),
            pre: vec![r#"env.set("first", 1)"#.into()],
            post: vec![r#"test("from the folder", response.status == 200)"#.into()],
        };
        let (response, sent) = run(send(job, None)).unwrap();
        let asked = seen.lock().unwrap();
        assert!(
            asked[0].request_line.contains("/items/5"),
            "{}",
            asked[0].request_line
        );
        assert_eq!(asked[0].header("x-sig"), Some("s5"));
        drop(asked);
        let judged = judge(&sent, &response);
        let labels: Vec<(&str, bool)> = judged
            .outcomes
            .iter()
            .map(|o| (o.label.as_str(), o.passed))
            .collect();
        assert_eq!(labels.len(), 3);
        assert!(labels.iter().all(|(_, ok)| *ok), "{labels:?}");
        let kept: Vec<(String, String)> = judged
            .kept
            .iter()
            .filter_map(|(k, v)| v.clone().ok().map(|v| (k.clone(), v)))
            .collect();
        for expected in [("id2", "9"), ("first", "1"), ("id", "5"), ("seen", "9")] {
            assert!(
                kept.contains(&(expected.0.to_string(), expected.1.to_string())),
                "{expected:?} in {kept:?}"
            );
        }
    }

    #[test]
    fn a_failing_script_before_stops_the_request_and_oauth_gives_its_token() {
        let _guard = crate::api::store::test_lock();
        let mut bad = Request::new("bad");
        bad.url = "http://127.0.0.1:1/".into();
        bad.pre_script = "let x = ;".into();
        assert!(run(send(
            Job {
                request: bad,
                ..Job::default()
            },
            None
        ))
        .is_err());
        // The token comes from the server of tokens, then goes as a Bearer.
        let (token_port, _) = crate::api::testing::serve(|_| {
            vec![crate::api::testing::answer(
                "200 OK",
                &["Content-Type: application/json"],
                r#"{"access_token":"tok-1","expires_in":3600}"#,
            )]
        });
        let (port, seen) = crate::api::testing::serve(|_| {
            vec![crate::api::testing::answer("200 OK", &[], "fine")]
        });
        let mut request = Request::new("o");
        request.url = format!("http://127.0.0.1:{port}/");
        request.auth = Auth {
            kind: AuthKind::OAuth2,
            token_url: "http://127.0.0.1:{{p}}/token".into(),
            client_id: "pipeline-test".into(),
            ..Auth::default()
        };
        crate::api::auth::forget_token(
            &request
                .auth
                .substituted(&HashMap::from([("p".to_string(), token_port.to_string())])),
        );
        let job = Job {
            request,
            vars: HashMap::from([("p".to_string(), token_port.to_string())]),
            ..Job::default()
        };
        let (response, _) = run(send(job, None)).unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(
            seen.lock().unwrap()[0].header("authorization"),
            Some("Bearer tok-1")
        );
    }
}
