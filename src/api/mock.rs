//! A server on this machine that answers with the examples kept in a
//! collection: for each request that has one, its method and its path give
//! the answer.

use super::model::{Collection, Example, Item, Method};

/// A request of a collection that has an example to answer with.
#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    pub method: Method,
    /// The segments of the path; `:id`, `{id}` and `{{id}}` take any.
    pub segments: Vec<String>,
    pub example: Example,
    /// What the request is called (to tell what was served).
    pub name: String,
}

/// The server that runs.
pub struct Mock {
    pub port: u16,
    pub routes: usize,
    task: tokio::task::AbortHandle,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The path of an address: what follows the host, without the query. An
/// address that starts with a variable (`{{base}}/pets`) has the variable
/// taken for the host.
pub fn path_of(url: &str) -> String {
    let url = url.trim();
    let rest = match url.split_once("://") {
        Some((_, after)) => after.find('/').map_or("", |i| &after[i..]),
        None if url.starts_with("{{") => url.find("}}").map_or("", |i| &url[i + 2..]),
        None => url.find('/').map_or("", |i| &url[i..]),
    };
    let path = rest.split(['?', '#']).next().unwrap_or("");
    if path.is_empty() {
        "/".to_string()
    } else {
        path.to_string()
    }
}

fn segments(path: &str) -> Vec<String> {
    path.split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn is_parameter(segment: &str) -> bool {
    segment.starts_with(':') || (segment.starts_with('{') && segment.ends_with('}'))
}

/// The requests of a collection that have an example.
pub fn routes_of(collection: &Collection) -> Vec<Route> {
    fn walk(items: &[Item], out: &mut Vec<Route>) {
        for item in items {
            match item {
                Item::Request(r) => {
                    if let Some(example) = r.examples.first() {
                        out.push(Route {
                            method: r.method,
                            segments: segments(&path_of(&r.url)),
                            example: example.clone(),
                            name: r.title(),
                        });
                    }
                }
                Item::Folder(f) => walk(&f.items, out),
            }
        }
    }
    let mut routes = Vec::new();
    walk(&collection.items, &mut routes);
    routes
}

fn matches(route: &Route, method: &str, path: &[String]) -> bool {
    route.method.as_str() == method
        && route.segments.len() == path.len()
        && route
            .segments
            .iter()
            .zip(path)
            .all(|(r, p)| r == p || is_parameter(r))
}

/// How well a route fits: the more fixed segments, the better.
fn fixed(route: &Route) -> usize {
    route.segments.iter().filter(|s| !is_parameter(s)).count()
}

/// The answer to a request line: the bytes to send.
pub fn answer(routes: &[Route], method: &str, target: &str) -> Vec<u8> {
    let path = segments(target.split(['?', '#']).next().unwrap_or("/"));
    let found = routes
        .iter()
        .filter(|r| matches(r, method, &path))
        .max_by_key(|r| fixed(r));
    let (status, reason, headers, body) = match found {
        Some(route) => {
            let e = &route.example;
            let status = if e.status == 0 { 200 } else { e.status };
            let reason = reqwest::StatusCode::from_u16(status)
                .ok()
                .and_then(|s| s.canonical_reason())
                .unwrap_or("");
            (
                status,
                reason.to_string(),
                e.headers.clone(),
                e.body.clone(),
            )
        }
        None if method == "OPTIONS" => (204, "No Content".to_string(), vec![], String::new()),
        None => (
            404,
            "Not Found".to_string(),
            vec![("Content-Type".into(), "application/json".into())],
            serde_json::json!({"error": format!("no example for {method} {target}")}).to_string(),
        ),
    };
    let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
    for (name, value) in &headers {
        // The length, the way the body goes and the connection are ours.
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "content-length" | "transfer-encoding" | "connection" | "content-encoding"
        ) {
            continue;
        }
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("Access-Control-Allow-Origin: *\r\n");
    if method == "OPTIONS" {
        out.push_str("Access-Control-Allow-Methods: *\r\nAccess-Control-Allow-Headers: *\r\n");
    }
    out.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    ));
    let mut bytes = out.into_bytes();
    if method != "HEAD" {
        bytes.extend_from_slice(body.as_bytes());
    }
    bytes
}

/// Starts the server on this machine (port 0: any free one).
pub async fn start(routes: Vec<Route>, port: u16) -> Result<Mock, String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let count = routes.len();
    let routes = std::sync::Arc::new(routes);
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let routes = routes.clone();
            tokio::spawn(async move {
                let mut data = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let Ok(n) = stream.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    data.extend_from_slice(&buf[..n]);
                    if data.windows(4).any(|w| w == b"\r\n\r\n") || data.len() > 64 * 1024 {
                        break;
                    }
                }
                let head = String::from_utf8_lossy(&data);
                let mut words = head.lines().next().unwrap_or("").split_whitespace();
                let (method, target) = (
                    words.next().unwrap_or("GET").to_ascii_uppercase(),
                    words.next().unwrap_or("/").to_string(),
                );
                let _ = stream.write_all(&answer(&routes, &method, &target)).await;
                let _ = stream.shutdown().await;
            });
        }
    })
    .abort_handle();
    Ok(Mock {
        port,
        routes: count,
        task,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::model::{Folder, Request};

    fn example(status: u16, body: &str) -> Example {
        Example {
            name: "ok".into(),
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: body.into(),
            time: String::new(),
        }
    }

    fn request(method: Method, url: &str, example: Example) -> Item {
        let mut r = Request::new(url);
        r.method = method;
        r.url = url.into();
        r.examples = vec![example];
        Item::Request(r)
    }

    #[test]
    fn the_path_of_an_address_is_what_follows_the_host() {
        assert_eq!(path_of("https://api.test/pets/1?x=2#f"), "/pets/1");
        assert_eq!(path_of("{{base}}/pets/{id}"), "/pets/{id}");
        assert_eq!(path_of("http://localhost:3000"), "/");
        assert_eq!(path_of("localhost:3000/a"), "/a");
        assert_eq!(path_of(""), "/");
    }

    #[test]
    fn a_route_is_chosen_by_method_and_path_and_the_fixed_one_wins() {
        let collection = Collection {
            items: vec![
                request(
                    Method::Get,
                    "{{base}}/pets/{id}",
                    example(200, "{\"any\":1}"),
                ),
                Item::Folder(Folder {
                    items: vec![
                        request(
                            Method::Get,
                            "{{base}}/pets/new",
                            example(201, "{\"new\":1}"),
                        ),
                        request(Method::Post, "{{base}}/pets", example(0, "{}")),
                    ],
                    ..Folder::default()
                }),
                Item::Request(Request::new("no example")),
            ],
            ..Collection::default()
        };
        let routes = routes_of(&collection);
        assert_eq!(routes.len(), 3);
        let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
        let one = text(answer(&routes, "GET", "/pets/7?x=1"));
        assert!(
            one.starts_with("HTTP/1.1 200 OK") && one.ends_with("{\"any\":1}"),
            "{one}"
        );
        assert!(
            one.contains("Content-Length: 9") && one.contains("Access-Control-Allow-Origin: *")
        );
        let new = text(answer(&routes, "GET", "/pets/new"));
        assert!(new.starts_with("HTTP/1.1 201 Created") && new.ends_with("{\"new\":1}"));
        // An example without a status says 200.
        assert!(text(answer(&routes, "POST", "/pets")).starts_with("HTTP/1.1 200 OK"));
        let none = text(answer(&routes, "DELETE", "/pets/1"));
        assert!(none.starts_with("HTTP/1.1 404") && none.contains("no example for DELETE /pets/1"));
        assert!(text(answer(&routes, "OPTIONS", "/x")).starts_with("HTTP/1.1 204"));
        assert!(!text(answer(&routes, "HEAD", "/pets/1")).contains("any"));
    }

    #[test]
    fn the_server_answers_a_real_request_and_stops_when_dropped() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let collection = Collection {
                items: vec![request(
                    Method::Get,
                    "{{base}}/hello",
                    example(200, "world"),
                )],
                ..Collection::default()
            };
            let mock = start(routes_of(&collection), 0).await.unwrap();
            assert_eq!(mock.routes, 1);
            let answer = reqwest::get(format!("http://127.0.0.1:{}/hello", mock.port))
                .await
                .unwrap();
            assert_eq!(answer.status(), 200);
            assert_eq!(answer.text().await.unwrap(), "world");
            let port = mock.port;
            drop(mock);
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            assert!(reqwest::get(format!("http://127.0.0.1:{port}/hello"))
                .await
                .is_err());
        });
    }
}
