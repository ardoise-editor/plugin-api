//! The sign-ins that are more than a header: a signed token (JWT), the
//! challenge of a server (Digest), a signature of the whole request (AWS
//! Signature V4) and OAuth 2.0 (tokens asked for, kept and renewed).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256, Sha384, Sha512};

use super::model::{percent_encode, Auth, OAuthFlow, PostAuth, Resolved, ResolvedBody};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hmac_with<M: Mac + KeyInit>(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = <M as KeyInit>::new_from_slice(key).expect("HMAC takes any key size");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    hmac_with::<Hmac<Sha256>>(key, data)
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

pub fn md5_hex(data: &[u8]) -> String {
    hex(&md5::Md5::digest(data))
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ------------------------------------------------------------------- JWT

/// A token signed with a shared secret: `alg` is `HS256`, `HS384` or
/// `HS512`; `payload` the claims as JSON. `iat` and `exp` (an hour later)
/// are put in when the claims have none.
pub fn jwt(alg: &str, secret: &str, payload: &str) -> Result<String, String> {
    jwt_at(alg, secret, payload, now_secs())
}

pub fn jwt_at(alg: &str, secret: &str, payload: &str, now: u64) -> Result<String, String> {
    let alg = if alg.trim().is_empty() {
        "HS256"
    } else {
        alg.trim()
    };
    let claims: Value = if payload.trim().is_empty() {
        Value::Object(Default::default())
    } else {
        serde_json::from_str(payload)
            .map_err(|e| t!("api.err_jwt_payload", error = e).to_string())?
    };
    let Value::Object(mut claims) = claims else {
        return Err(t!("api.err_jwt_object").to_string());
    };
    if !claims.contains_key("iat") {
        claims.insert("iat".into(), Value::from(now));
    }
    if !claims.contains_key("exp") {
        claims.insert("exp".into(), Value::from(now + 3600));
    }
    let header = serde_json::json!({"alg": alg, "typ": "JWT"}).to_string();
    let signing = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header),
        URL_SAFE_NO_PAD.encode(Value::Object(claims).to_string())
    );
    let signature = match alg {
        "HS256" => hmac_with::<Hmac<Sha256>>(secret.as_bytes(), signing.as_bytes()),
        "HS384" => hmac_with::<Hmac<Sha384>>(secret.as_bytes(), signing.as_bytes()),
        "HS512" => hmac_with::<Hmac<Sha512>>(secret.as_bytes(), signing.as_bytes()),
        other => return Err(t!("api.err_jwt_alg", alg = other).to_string()),
    };
    Ok(format!("{signing}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

// ---------------------------------------------------------------- Digest

/// The parts of a `WWW-Authenticate: Digest …` challenge.
fn challenge_fields(header: &str) -> HashMap<String, String> {
    let rest = header.trim();
    let rest = rest
        .get(..6)
        .filter(|w| w.eq_ignore_ascii_case("digest"))
        .map(|_| &rest[6..])
        .unwrap_or("");
    let mut out = HashMap::new();
    let mut chars = rest.trim().chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| *c == ',' || c.is_whitespace()) {
            chars.next();
        }
        let mut key = String::new();
        while let Some(c) = chars.peek().copied() {
            if c == '=' {
                break;
            }
            key.push(c);
            chars.next();
        }
        if chars.next().is_none() {
            break;
        }
        let mut value = String::new();
        if chars.peek() == Some(&'"') {
            chars.next();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => {
                        if let Some(n) = chars.next() {
                            value.push(n);
                        }
                    }
                    '"' => break,
                    c => value.push(c),
                }
            }
        } else {
            while let Some(c) = chars.peek().copied() {
                if c == ',' {
                    break;
                }
                value.push(c);
                chars.next();
            }
        }
        out.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
    }
    out
}

/// Whether one of the headers of an answer is a Digest challenge, and which.
pub fn digest_challenge(headers: &[(String, String)]) -> Option<String> {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("www-authenticate"))
        .find(|(_, v)| v.trim_start().to_ascii_lowercase().starts_with("digest"))
        .map(|(_, v)| v.clone())
}

fn digest_hash(algorithm: &str, text: &str) -> String {
    if algorithm.to_ascii_uppercase().starts_with("SHA-256") {
        sha256_hex(text.as_bytes())
    } else {
        md5_hex(text.as_bytes())
    }
}

/// The `Authorization` header that answers a Digest challenge.
pub fn digest_header(
    challenge: &str,
    username: &str,
    password: &str,
    method: &str,
    uri: &str,
    body: &[u8],
    cnonce: &str,
) -> Option<String> {
    let f = challenge_fields(challenge);
    let realm = f.get("realm").cloned().unwrap_or_default();
    let nonce = f.get("nonce")?.clone();
    let algorithm = f.get("algorithm").cloned().unwrap_or_else(|| "MD5".into());
    let h = |text: &str| digest_hash(&algorithm, text);
    let mut ha1 = h(&format!("{username}:{realm}:{password}"));
    if algorithm.to_ascii_lowercase().ends_with("-sess") {
        ha1 = h(&format!("{ha1}:{nonce}:{cnonce}"));
    }
    let offered: Vec<&str> = f
        .get("qop")
        .map(|q| q.split(',').map(str::trim).collect())
        .unwrap_or_default();
    let qop = if offered.contains(&"auth") {
        Some("auth")
    } else if offered.contains(&"auth-int") {
        Some("auth-int")
    } else {
        None
    };
    let ha2 = match qop {
        Some("auth-int") => h(&format!(
            "{method}:{uri}:{}",
            digest_hash(&algorithm, &String::from_utf8_lossy(body))
        )),
        _ => h(&format!("{method}:{uri}")),
    };
    let nc = "00000001";
    let response = match qop {
        Some(q) => h(&format!("{ha1}:{nonce}:{nc}:{cnonce}:{q}:{ha2}")),
        None => h(&format!("{ha1}:{nonce}:{ha2}")),
    };
    let mut out = format!(
        "Digest username=\"{username}\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{uri}\", response=\"{response}\""
    );
    if let Some(q) = qop {
        out.push_str(&format!(", qop={q}, nc={nc}, cnonce=\"{cnonce}\""));
    }
    if f.contains_key("algorithm") {
        out.push_str(&format!(", algorithm={algorithm}"));
    }
    if let Some(opaque) = f.get("opaque") {
        out.push_str(&format!(", opaque=\"{opaque}\""));
    }
    Some(out)
}

// ------------------------------------------------------------ AWS SigV4

fn aws_encode(text: &str) -> String {
    percent_encode(text, false)
}

/// Signs a request with AWS Signature Version 4 (`now` as the clock).
pub fn sign_aws(request: &mut Resolved, now: chrono::DateTime<chrono::Utc>) -> Result<(), String> {
    let PostAuth::Aws {
        access_key,
        secret_key,
        session_token,
        region,
        service,
    } = request.post_auth.clone()
    else {
        return Ok(());
    };
    if access_key.is_empty() || secret_key.is_empty() {
        return Err(t!("api.err_aws_keys").to_string());
    }
    let url = reqwest::Url::parse(&request.url).map_err(|e| e.to_string())?;
    let host_name = url.host_str().unwrap_or("").to_string();
    let host = match url.port() {
        Some(port) => format!("{host_name}:{port}"),
        None => host_name.clone(),
    };
    // `service.region.amazonaws.com`, when the fields are left empty.
    let guessed: Vec<&str> = host_name.split('.').collect();
    let service = if service.is_empty() {
        guessed.first().copied().unwrap_or("").to_string()
    } else {
        service
    };
    let region = if region.is_empty() {
        if guessed.len() >= 4 && guessed[guessed.len() - 2] == "amazonaws" {
            guessed[guessed.len() - 3].to_string()
        } else {
            "us-east-1".to_string()
        }
    } else {
        region
    };
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let day = now.format("%Y%m%d").to_string();
    let payload_hash = match &request.body {
        ResolvedBody::None => sha256_hex(b""),
        ResolvedBody::Bytes(bytes) => sha256_hex(bytes),
        _ => "UNSIGNED-PAYLOAD".to_string(),
    };
    let mut signed: Vec<(String, String)> = vec![
        ("host".into(), host),
        ("x-amz-date".into(), amz_date.clone()),
    ];
    if service == "s3" {
        signed.push(("x-amz-content-sha256".into(), payload_hash.clone()));
    }
    if !session_token.is_empty() {
        signed.push(("x-amz-security-token".into(), session_token.clone()));
    }
    for (name, value) in &request.headers {
        if name.eq_ignore_ascii_case("content-type") {
            signed.push(("content-type".into(), value.trim().to_string()));
        }
    }
    signed.sort();
    let canonical_headers: String = signed.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed_names: Vec<&str> = signed.iter().map(|(k, _)| k.as_str()).collect();
    let signed_names = signed_names.join(";");
    // Every service but S3 encodes the path a second time.
    let path = if service == "s3" {
        url.path().to_string()
    } else {
        url.path()
            .split('/')
            .map(aws_encode)
            .collect::<Vec<_>>()
            .join("/")
    };
    let path = if path.is_empty() {
        "/".to_string()
    } else {
        path
    };
    let mut query: Vec<(String, String)> = url
        .query_pairs()
        .map(|(k, v)| (aws_encode(&k), aws_encode(&v)))
        .collect();
    query.sort();
    let query = query
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let canonical = format!(
        "{}\n{path}\n{query}\n{canonical_headers}\n{signed_names}\n{payload_hash}",
        request.method.as_str()
    );
    let scope = format!("{day}/{region}/{service}/aws4_request");
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        sha256_hex(canonical.as_bytes())
    );
    let k_date = hmac_sha256(format!("AWS4{secret_key}").as_bytes(), day.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex(&hmac_sha256(&k_signing, to_sign.as_bytes()));
    request.headers.retain(|(n, _)| {
        !n.eq_ignore_ascii_case("authorization") && !n.eq_ignore_ascii_case("x-amz-date")
    });
    request.headers.push(("X-Amz-Date".into(), amz_date));
    if service == "s3" {
        request
            .headers
            .push(("X-Amz-Content-Sha256".into(), payload_hash));
    }
    if !session_token.is_empty() {
        request
            .headers
            .push(("X-Amz-Security-Token".into(), session_token));
    }
    request.headers.push((
        "Authorization".into(),
        format!(
            "AWS4-HMAC-SHA256 Credential={access_key}/{scope}, SignedHeaders={signed_names}, Signature={signature}"
        ),
    ));
    Ok(())
}

// ---------------------------------------------------------------- OAuth 2

/// What an authorization server gave.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenSet {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// When the access token stops being good (seconds since 1970).
    #[serde(default)]
    pub expires_at: Option<u64>,
}

impl TokenSet {
    fn fresh(&self) -> bool {
        self.expires_at.is_none_or(|at| now_secs() + 30 < at)
    }
}

fn tokens() -> &'static Mutex<HashMap<String, TokenSet>> {
    static TOKENS: LazyLock<Mutex<HashMap<String, TokenSet>>> = LazyLock::new(Default::default);
    &TOKENS
}

/// What a token is kept under: the server, the client, what it is for.
fn token_key(auth: &Auth) -> String {
    format!(
        "{:?}|{}|{}|{}|{}",
        auth.oauth_flow,
        auth.token_url.trim(),
        auth.client_id.trim(),
        auth.scope.trim(),
        if auth.oauth_flow == OAuthFlow::Password {
            auth.username.trim()
        } else {
            ""
        }
    )
}

fn remember(key: &str, set: TokenSet) {
    if let Ok(json) = serde_json::to_string(&set) {
        crate::api::store::token_save(key, &json);
    }
    if let Ok(mut all) = tokens().lock() {
        all.insert(key.to_string(), set);
    }
}

fn recall(key: &str) -> Option<TokenSet> {
    if let Some(set) = tokens().lock().ok().and_then(|all| all.get(key).cloned()) {
        return Some(set);
    }
    let set: TokenSet = serde_json::from_str(&crate::api::store::token_load(key)?).ok()?;
    if let Ok(mut all) = tokens().lock() {
        all.insert(key.to_string(), set.clone());
    }
    Some(set)
}

/// Forgets the token of a sign-in (to ask for a new one).
pub fn forget_token(auth: &Auth) {
    let key = token_key(auth);
    if let Ok(mut all) = tokens().lock() {
        all.remove(&key);
    }
    crate::api::store::token_save(&key, "");
}

/// The state of the token of a sign-in, for the words under the fields.
pub fn token_state(auth: &Auth) -> Option<TokenSet> {
    recall(&token_key(auth))
}

async fn token_request(auth: &Auth, form: Vec<(String, String)>) -> Result<TokenSet, String> {
    if auth.token_url.trim().is_empty() {
        return Err(t!("api.err_token_url").to_string());
    }
    let client = super::http::with_network(reqwest::Client::builder())?
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let mut form = form;
    let mut request = client
        .post(auth.token_url.trim())
        .header("Accept", "application/json");
    if !auth.client_secret.is_empty() {
        request = request.basic_auth(auth.client_id.trim(), Some(&auth.client_secret));
    } else if !auth.client_id.trim().is_empty() {
        form.push(("client_id".into(), auth.client_id.trim().to_string()));
    }
    let answer = request
        .form(&form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = answer.status();
    let text = answer.text().await.map_err(|e| e.to_string())?;
    let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if !status.is_success() {
        let why = json
            .get("error_description")
            .or_else(|| json.get("error"))
            .and_then(Value::as_str)
            .unwrap_or(text.trim());
        return Err(t!("api.err_token", status = status.as_u16(), why = why).to_string());
    }
    let access = json
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or_else(|| t!("api.err_token_none").to_string())?;
    Ok(TokenSet {
        access_token: access.to_string(),
        refresh_token: json
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::to_string),
        expires_at: json
            .get("expires_in")
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
            })
            .map(|secs| now_secs() + secs),
    })
}

fn scope_field(auth: &Auth) -> Vec<(String, String)> {
    if auth.scope.trim().is_empty() {
        Vec::new()
    } else {
        vec![("scope".into(), auth.scope.trim().to_string())]
    }
}

/// The access token for a sign-in: the one kept, renewed with its refresh
/// token when it ran out, or asked for again. The browser flow cannot ask by
/// itself (it needs the user): see `authorize`.
pub async fn access_token(auth: &Auth) -> Result<String, String> {
    let key = token_key(auth);
    let kept = recall(&key);
    if let Some(set) = &kept {
        if set.fresh() {
            return Ok(set.access_token.clone());
        }
    }
    if let Some(refresh) = kept.as_ref().and_then(|s| s.refresh_token.clone()) {
        let mut form = vec![
            ("grant_type".to_string(), "refresh_token".to_string()),
            ("refresh_token".to_string(), refresh.clone()),
        ];
        form.extend(scope_field(auth));
        if let Ok(mut set) = token_request(auth, form).await {
            // A server that does not give a new refresh token keeps the old one.
            set.refresh_token.get_or_insert(refresh);
            let access = set.access_token.clone();
            remember(&key, set);
            return Ok(access);
        }
    }
    let mut form = match auth.oauth_flow {
        OAuthFlow::ClientCredentials => {
            vec![("grant_type".to_string(), "client_credentials".to_string())]
        }
        OAuthFlow::Password => vec![
            ("grant_type".to_string(), "password".to_string()),
            ("username".to_string(), auth.username.clone()),
            ("password".to_string(), auth.password.clone()),
        ],
        OAuthFlow::AuthorizationCode => return Err(t!("api.err_token_browser").to_string()),
    };
    form.extend(scope_field(auth));
    let set = token_request(auth, form).await?;
    let access = set.access_token.clone();
    remember(&key, set);
    Ok(access)
}

pub fn redirect_uri(auth: &Auth) -> String {
    if auth.redirect_uri.trim().is_empty() {
        "http://127.0.0.1:8484/callback".to_string()
    } else {
        auth.redirect_uri.trim().to_string()
    }
}

/// A random text of letters and digits, for the `state` and the PKCE verifier.
fn random_text(len: usize) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._";
    let mut out = String::new();
    while out.len() < len {
        let mut n = super::model::random_u64();
        for _ in 0..8 {
            if out.len() < len {
                out.push(CHARS[(n % CHARS.len() as u64) as usize] as char);
            }
            n /= CHARS.len() as u64;
        }
    }
    out
}

/// The address the browser is sent to, with the verifier to keep.
pub fn authorize_url(auth: &Auth) -> Result<(String, String, String), String> {
    if auth.auth_url.trim().is_empty() {
        return Err(t!("api.err_auth_url").to_string());
    }
    let verifier = random_text(64);
    let state = random_text(24);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = reqwest::Url::parse(auth.auth_url.trim()).map_err(|e| e.to_string())?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", auth.client_id.trim())
            .append_pair("redirect_uri", &redirect_uri(auth))
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");
        if !auth.scope.trim().is_empty() {
            q.append_pair("scope", auth.scope.trim());
        }
    }
    Ok((url.to_string(), verifier, state))
}

/// Waits for the browser to come back to the redirect address: the code.
async fn wait_for_code(
    listener: tokio::net::TcpListener,
    auth: &Auth,
    state: &str,
) -> Result<String, String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let redirect = reqwest::Url::parse(&redirect_uri(auth)).map_err(|e| e.to_string())?;
    let wait = async {
        loop {
            let (mut stream, _) = listener.accept().await.map_err(|e| e.to_string())?;
            let mut buf = vec![0u8; 8192];
            let n = stream.read(&mut buf).await.map_err(|e| e.to_string())?;
            let head = String::from_utf8_lossy(&buf[..n]).into_owned();
            let target = head
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("/")
                .to_string();
            let url = reqwest::Url::parse(&format!("http://127.0.0.1{target}"))
                .map_err(|e| e.to_string())?;
            if url.path() != redirect.path() {
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
                continue;
            }
            let params: HashMap<String, String> = url
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            let page = t!("api.oauth_done").to_string();
            let _ = stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                        page.len()
                    )
                    .as_bytes(),
                )
                .await;
            if let Some(error) = params.get("error") {
                return Err(error.clone());
            }
            if params.get("state").map(String::as_str) != Some(state) {
                return Err(t!("api.err_oauth_state").to_string());
            }
            return params
                .get("code")
                .cloned()
                .ok_or_else(|| t!("api.err_oauth_code").to_string());
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(300), wait)
        .await
        .map_err(|_| t!("api.err_oauth_timeout").to_string())?
}

/// The sign-in in the browser (authorization code with PKCE): `open` shows
/// the address to the user; the token is kept.
pub async fn authorize(auth: &Auth, open: impl FnOnce(String)) -> Result<(), String> {
    let (url, verifier, state) = authorize_url(auth)?;
    // The door is open before the browser is sent through it.
    let redirect = reqwest::Url::parse(&redirect_uri(auth)).map_err(|e| e.to_string())?;
    let port = redirect.port_or_known_default().unwrap_or(80);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
    open(url);
    let code = wait_for_code(listener, auth, &state).await?;
    let form = vec![
        ("grant_type".to_string(), "authorization_code".to_string()),
        ("code".to_string(), code),
        ("redirect_uri".to_string(), redirect_uri(auth)),
        ("code_verifier".to_string(), verifier),
    ];
    let set = token_request(auth, form).await?;
    remember(&token_key(auth), set);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::model::{Method, Settings};

    #[test]
    fn a_jwt_is_signed_with_the_secret_and_gets_its_dates() {
        // The example of jwt.io (HS256, "your-256-bit-secret").
        let token = jwt_at(
            "HS256",
            "your-256-bit-secret",
            r#"{"sub":"1234567890","name":"John Doe","iat":1516239022,"exp":1516242622}"#,
            0,
        )
        .unwrap();
        let parts: Vec<&str> = token.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header = URL_SAFE_NO_PAD.decode(parts[0]).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&header).unwrap(),
            serde_json::json!({"alg": "HS256", "typ": "JWT"})
        );
        // Checked against an independent computation of the signature.
        let signing = format!("{}.{}", parts[0], parts[1]);
        let expected =
            URL_SAFE_NO_PAD.encode(hmac_sha256(b"your-256-bit-secret", signing.as_bytes()));
        assert_eq!(parts[2], expected);
        let bare = jwt_at("HS512", "k", "", 100).unwrap();
        let body = URL_SAFE_NO_PAD
            .decode(bare.split('.').nth(1).unwrap())
            .unwrap();
        let claims: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            (claims["iat"].as_u64(), claims["exp"].as_u64()),
            (Some(100), Some(3700))
        );
        assert!(jwt_at("RS256", "k", "{}", 0).is_err());
        assert!(jwt_at("HS256", "k", "[1]", 0).is_err());
        assert!(jwt_at("HS256", "k", "{nope", 0).is_err());
    }

    #[test]
    fn a_digest_challenge_is_answered_as_the_rfc_does() {
        // The example of RFC 2617: Mufasa, "Circle Of Life", /dir/index.html.
        let challenge = r#"Digest realm="testrealm@host.com", qop="auth,auth-int", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", opaque="5ccc069c403ebaf9f0171e9517f40e41""#;
        let header = digest_header(
            challenge,
            "Mufasa",
            "Circle Of Life",
            "GET",
            "/dir/index.html",
            b"",
            "0a4f113b",
        )
        .unwrap();
        assert!(
            header.contains(r#"response="6629fae49393a05397450978507c4ef1""#),
            "{header}"
        );
        assert!(header.contains("qop=auth") && header.contains("nc=00000001"));
        assert!(header.contains(r#"opaque="5ccc069c403ebaf9f0171e9517f40e41""#));
        assert_eq!(
            digest_challenge(&[("WWW-Authenticate".into(), challenge.into())]).as_deref(),
            Some(challenge)
        );
        assert_eq!(
            digest_challenge(&[("www-authenticate".into(), "Basic realm=x".into())]),
            None
        );
        assert!(digest_header("Digest realm=\"x\"", "u", "p", "GET", "/", b"", "c").is_none());
    }

    #[test]
    fn a_request_is_signed_as_aws_documents() {
        // `get-vanilla` of the test suite of AWS Signature Version 4.
        let mut request = Resolved {
            method: Method::Get,
            url: "https://example.amazonaws.com/".into(),
            headers: vec![],
            body: ResolvedBody::None,
            settings: Settings::default(),
            missing: vec![],
            post_auth: PostAuth::Aws {
                access_key: "AKIDEXAMPLE".into(),
                secret_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
                session_token: String::new(),
                region: "us-east-1".into(),
                service: "service".into(),
            },
            errors: vec![],
        };
        let now = chrono::DateTime::parse_from_rfc3339("2015-08-30T12:36:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        sign_aws(&mut request, now).unwrap();
        let auth = request
            .headers
            .iter()
            .find(|(n, _)| n == "Authorization")
            .unwrap()
            .1
            .clone();
        assert_eq!(
            auth,
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, SignedHeaders=host;x-amz-date, Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
        assert!(request
            .headers
            .iter()
            .any(|(n, v)| n == "X-Amz-Date" && v == "20150830T123600Z"));
    }

    #[test]
    fn the_browser_address_has_a_challenge_for_the_code() {
        let auth = Auth {
            auth_url: "https://idp.test/authorize".into(),
            client_id: "me".into(),
            scope: "read write".into(),
            ..Auth::default()
        };
        let (url, verifier, state) = authorize_url(&auth).unwrap();
        assert!(url.contains("code_challenge_method=S256") && url.contains("client_id=me"));
        assert!(url.contains("scope=read+write"), "{url}");
        assert!(url.contains(&format!("state={state}")), "{url} {state}");
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        assert!(url.contains(&format!("code_challenge={challenge}")));
        assert_eq!(verifier.len(), 64);
        assert!(authorize_url(&Auth::default()).is_err());
    }

    fn json_answer(body: &str) -> Vec<u8> {
        crate::api::testing::answer("200 OK", &["Content-Type: application/json"], body)
    }

    #[test]
    fn a_token_is_asked_for_kept_and_renewed_with_its_refresh_token() {
        let _guard = crate::api::store::test_lock();
        let (port, seen) = crate::api::testing::serve(|_| {
            vec![
                json_answer(r#"{"access_token":"first","refresh_token":"r1","expires_in":1}"#),
                json_answer(r#"{"access_token":"second","expires_in":3600}"#),
            ]
        });
        let auth = Auth {
            oauth_flow: OAuthFlow::ClientCredentials,
            token_url: format!("http://127.0.0.1:{port}/token"),
            client_id: "me".into(),
            client_secret: "s3cret".into(),
            scope: "read".into(),
            ..Auth::default()
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        forget_token(&auth);
        assert_eq!(runtime.block_on(access_token(&auth)).unwrap(), "first");
        // It lives one second (less than the margin): the next call renews it.
        assert_eq!(runtime.block_on(access_token(&auth)).unwrap(), "second");
        // And now it is kept: no third call to the server.
        assert_eq!(runtime.block_on(access_token(&auth)).unwrap(), "second");
        let asked = seen.lock().unwrap();
        assert_eq!(asked.len(), 2);
        let first = String::from_utf8_lossy(&asked[0].body).into_owned();
        assert!(first.contains("grant_type=client_credentials") && first.contains("scope=read"));
        assert!(asked[0]
            .header("authorization")
            .unwrap()
            .starts_with("Basic "));
        let second = String::from_utf8_lossy(&asked[1].body).into_owned();
        assert!(second.contains("grant_type=refresh_token") && second.contains("refresh_token=r1"));
        drop(asked);
        forget_token(&auth);
    }

    #[test]
    fn a_refused_token_says_why() {
        let _guard = crate::api::store::test_lock();
        let (port, _) = crate::api::testing::serve(|_| {
            vec![crate::api::testing::answer(
                "400 Bad Request",
                &["Content-Type: application/json"],
                r#"{"error":"invalid_client","error_description":"bad secret"}"#,
            )]
        });
        let auth = Auth {
            token_url: format!("http://127.0.0.1:{port}/token"),
            client_id: "refused-client".into(),
            ..Auth::default()
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        forget_token(&auth);
        let error = runtime.block_on(access_token(&auth)).unwrap_err();
        assert!(error.contains("bad secret"), "{error}");
        let browser = Auth {
            oauth_flow: OAuthFlow::AuthorizationCode,
            ..auth
        };
        assert!(runtime.block_on(access_token(&browser)).is_err());
    }
}
