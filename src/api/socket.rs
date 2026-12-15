//! A WebSocket connection: opened with the headers of a request, messages
//! sent and received while it lasts, every one of them kept in a log.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

use super::model::Resolved;

/// A line of the log of a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Milliseconds since the connection was opened.
    pub at_ms: u64,
    /// `true`: received; `false`: sent (or an event of the connection).
    pub incoming: bool,
    pub text: String,
    pub binary: bool,
    /// An event of the connection itself (closed, error), not a message.
    pub event: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Open,
    Closed,
}

enum Outgoing {
    Text(String),
    Close,
}

/// What the tab holds of a connection.
pub struct Session {
    outgoing: tokio::sync::mpsc::UnboundedSender<Outgoing>,
    log: Arc<Mutex<Vec<Line>>>,
    status: Arc<Mutex<Status>>,
    task: tokio::task::AbortHandle,
    /// What the server answered to the handshake: its status (101) and headers.
    pub handshake: (u16, String, Vec<(String, String)>),
}

impl Drop for Session {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The most lines a log keeps.
const MAX_LINES: usize = 2000;

impl Session {
    pub fn lines(&self) -> Vec<Line> {
        self.log.lock().map(|l| l.clone()).unwrap_or_default()
    }

    pub fn status(&self) -> Status {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or(Status::Closed)
    }

    /// Sends a message; `false` when the connection is gone.
    pub fn send(&self, text: String) -> bool {
        self.outgoing.send(Outgoing::Text(text)).is_ok()
    }

    pub fn close(&self) {
        let _ = self.outgoing.send(Outgoing::Close);
    }
}

/// A server certificate that is trusted whatever it is (the request says not
/// to verify).
#[derive(Debug)]
struct NoVerify;

impl rustls::client::danger::ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::aws_lc_rs::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Whether an address is one of a WebSocket.
pub fn is_socket(url: &str) -> bool {
    let url = url.trim().to_ascii_lowercase();
    url.starts_with("ws://") || url.starts_with("wss://")
}

fn push(log: &Arc<Mutex<Vec<Line>>>, line: Line) {
    if let Ok(mut log) = log.lock() {
        log.push(line);
        if log.len() > MAX_LINES {
            let extra = log.len() - MAX_LINES;
            log.drain(..extra);
        }
    }
}

/// Opens the connection. `changed` is called each time the log or the
/// status changes (to draw it again).
pub async fn connect(
    request: &Resolved,
    changed: impl Fn() + Send + Sync + 'static,
) -> Result<Session, String> {
    let url = request.url.trim();
    if !is_socket(url) {
        return Err(t!("api.err_ws_scheme").to_string());
    }
    let mut handshake = url
        .into_client_request()
        .map_err(|e| t!("api.err_address_invalid", error = e).to_string())?;
    for (name, value) in &request.headers {
        // The ones the handshake sets itself are left to it.
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "host"
                | "connection"
                | "upgrade"
                | "sec-websocket-key"
                | "sec-websocket-version"
                | "content-length"
        ) {
            continue;
        }
        let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| t!("api.err_header_name", name = name).to_string())?;
        let value = reqwest::header::HeaderValue::from_str(value)
            .map_err(|_| t!("api.err_header_value", name = name.as_str()).to_string())?;
        handshake.headers_mut().insert(name, value);
    }
    let connector = if request.settings.verify_tls {
        None
    } else {
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NoVerify))
        .with_no_client_auth();
        Some(tokio_tungstenite::Connector::Rustls(Arc::new(config)))
    };
    let attempt =
        tokio_tungstenite::connect_async_tls_with_config(handshake, None, false, connector);
    let wait = if request.settings.timeout_secs > 0 {
        std::time::Duration::from_secs(request.settings.timeout_secs)
    } else {
        std::time::Duration::from_secs(3600)
    };
    let (socket, answer) = tokio::time::timeout(wait, attempt)
        .await
        .map_err(|_| t!("api.err_ws_timeout").to_string())?
        .map_err(|e| e.to_string())?;
    let handshake = (
        answer.status().as_u16(),
        answer.status().canonical_reason().unwrap_or("").to_string(),
        answer
            .headers()
            .iter()
            .map(|(k, v)| {
                (
                    k.to_string(),
                    String::from_utf8_lossy(v.as_bytes()).to_string(),
                )
            })
            .collect(),
    );
    let (mut write, mut read) = socket.split();
    let (outgoing, mut queue) = tokio::sync::mpsc::unbounded_channel::<Outgoing>();
    let log = Arc::new(Mutex::new(Vec::new()));
    let status = Arc::new(Mutex::new(Status::Open));
    let started = Instant::now();
    let changed = Arc::new(changed);
    let task = {
        let (log, status, changed) = (log.clone(), status.clone(), changed.clone());
        tokio::spawn(async move {
            let stamp = || started.elapsed().as_millis() as u64;
            loop {
                tokio::select! {
                    out = queue.recv() => match out {
                        Some(Outgoing::Text(text)) => {
                            let sent = write.send(Message::text(text.clone())).await;
                            push(&log, Line { at_ms: stamp(), incoming: false, text, binary: false, event: false });
                            if let Err(e) = sent {
                                push(&log, Line { at_ms: stamp(), incoming: true, text: e.to_string(), binary: false, event: true });
                                break;
                            }
                        }
                        Some(Outgoing::Close) | None => {
                            let _ = write.send(Message::Close(None)).await;
                            break;
                        }
                    },
                    incoming = read.next() => match incoming {
                        Some(Ok(Message::Text(text))) => push(&log, Line { at_ms: stamp(), incoming: true, text: text.to_string(), binary: false, event: false }),
                        Some(Ok(Message::Binary(bytes))) => push(&log, Line {
                            at_ms: stamp(), incoming: true, binary: true, event: false,
                            text: format!("{} bytes: {}", bytes.len(), String::from_utf8_lossy(&bytes[..bytes.len().min(2000)])),
                        }),
                        Some(Ok(Message::Close(frame))) => {
                            let why = frame.map(|f| format!("{} {}", u16::from(f.code), f.reason)).unwrap_or_default();
                            push(&log, Line { at_ms: stamp(), incoming: true, text: why.trim().to_string(), binary: false, event: true });
                            break;
                        }
                        Some(Ok(_)) => {}
                        Some(Err(e)) => {
                            push(&log, Line { at_ms: stamp(), incoming: true, text: e.to_string(), binary: false, event: true });
                            break;
                        }
                        None => break,
                    },
                }
                changed();
            }
            if let Ok(mut s) = status.lock() {
                *s = Status::Closed;
            }
            changed();
        })
        .abort_handle()
    };
    Ok(Session {
        outgoing,
        log,
        status,
        task,
        handshake,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::model::{Method, PostAuth, ResolvedBody, Settings};

    fn resolved(url: String) -> Resolved {
        Resolved {
            method: Method::Get,
            url,
            headers: vec![("X-Token".into(), "abc".into())],
            body: ResolvedBody::None,
            settings: Settings::default(),
            missing: vec![],
            post_auth: PostAuth::None,
            errors: vec![],
        }
    }

    #[test]
    fn a_socket_sends_and_receives_until_it_is_closed() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let token = Arc::new(Mutex::new(String::new()));
            let seen = token.clone();
            tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let callback =
                    |request: &tokio_tungstenite::tungstenite::handshake::server::Request,
                     response| {
                        *seen.lock().unwrap() = request
                            .headers()
                            .get("x-token")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_string();
                        Ok(response)
                    };
                let mut ws = tokio_tungstenite::accept_hdr_async(stream, callback)
                    .await
                    .unwrap();
                ws.send(Message::text("welcome")).await.unwrap();
                while let Some(Ok(message)) = ws.next().await {
                    if let Message::Text(t) = message {
                        ws.send(Message::text(format!("echo {t}"))).await.unwrap();
                    } else if message.is_close() {
                        break;
                    }
                }
            });
            let session = connect(&resolved(format!("ws://127.0.0.1:{port}/chat")), || {})
                .await
                .unwrap();
            // The welcome is read before the answer is asked for.
            for _ in 0..100 {
                if !session.lines().is_empty() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            assert!(session.send("hi".into()));
            for _ in 0..100 {
                if session.lines().len() >= 3 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            let lines = session.lines();
            let texts: Vec<(bool, &str)> = lines
                .iter()
                .map(|l| (l.incoming, l.text.as_str()))
                .collect();
            assert_eq!(
                texts,
                vec![(true, "welcome"), (false, "hi"), (true, "echo hi")]
            );
            assert_eq!(token.lock().unwrap().as_str(), "abc");
            assert_eq!(session.status(), Status::Open);
            session.close();
            for _ in 0..100 {
                if session.status() == Status::Closed {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            assert_eq!(session.status(), Status::Closed);
            assert!(connect(&resolved("http://x".into()), || {}).await.is_err());
        });
    }

    #[test]
    fn only_ws_addresses_are_sockets() {
        assert!(is_socket("ws://a") && is_socket(" WSS://a/b"));
        assert!(!is_socket("https://a") && !is_socket("{{base}}/ws"));
    }
}
