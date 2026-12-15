//! What an API request is made of, the collections that keep them, and how a
//! request is made ready to send: the `{{variables}}` filled in, the
//! parameters in the address, the sign-in in the headers.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Method {
    #[default]
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
    Options,
}

impl Method {
    pub const ALL: [Method; 7] = [
        Method::Get,
        Method::Post,
        Method::Put,
        Method::Patch,
        Method::Delete,
        Method::Head,
        Method::Options,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
            Method::Head => "HEAD",
            Method::Options => "OPTIONS",
        }
    }

    pub fn parse(text: &str) -> Option<Method> {
        Method::ALL
            .into_iter()
            .find(|m| m.as_str().eq_ignore_ascii_case(text.trim()))
    }

    /// The methods that usually carry a body.
    pub fn has_body(self) -> bool {
        matches!(
            self,
            Method::Post | Method::Put | Method::Patch | Method::Delete
        )
    }
}

impl std::fmt::Display for Method {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A line of a table of keys and values (parameters, headers, a form).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pair {
    pub enabled: bool,
    pub key: String,
    pub value: String,
}

impl Default for Pair {
    fn default() -> Self {
        Pair {
            enabled: true,
            key: String::new(),
            value: String::new(),
        }
    }
}

impl Pair {
    pub fn new(key: &str, value: &str) -> Pair {
        Pair {
            enabled: true,
            key: key.to_string(),
            value: value.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyKind {
    #[default]
    None,
    Json,
    Text,
    Form,
    /// `multipart/form-data`: the fields of `form`, a value that starts
    /// with `@` being a file to send.
    Multipart,
    File,
    /// A GraphQL query (`text`) and its variables (`variables`), sent as JSON.
    GraphQl,
}

impl BodyKind {
    pub const ALL: [BodyKind; 7] = [
        BodyKind::None,
        BodyKind::Json,
        BodyKind::GraphQl,
        BodyKind::Text,
        BodyKind::Form,
        BodyKind::Multipart,
        BodyKind::File,
    ];
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Body {
    pub kind: BodyKind,
    /// The text of a JSON or a plain body.
    pub text: String,
    /// The fields of a form.
    pub form: Vec<Pair>,
    /// The file sent as it is.
    pub file: String,
    /// The variables of a GraphQL query, as JSON.
    pub variables: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    #[default]
    None,
    Bearer,
    Basic,
    ApiKey,
    /// The sign-in of the folder or the collection the request is in.
    Inherit,
    OAuth2,
    Digest,
    AwsSigV4,
    /// A token signed with a secret (HS256, HS384 or HS512).
    Jwt,
}

impl AuthKind {
    pub const ALL: [AuthKind; 9] = [
        AuthKind::None,
        AuthKind::Inherit,
        AuthKind::Bearer,
        AuthKind::Basic,
        AuthKind::ApiKey,
        AuthKind::OAuth2,
        AuthKind::Digest,
        AuthKind::AwsSigV4,
        AuthKind::Jwt,
    ];
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OAuthFlow {
    #[default]
    ClientCredentials,
    /// The browser asks the user, the code is exchanged with PKCE.
    AuthorizationCode,
    Password,
}

impl OAuthFlow {
    pub const ALL: [OAuthFlow; 3] = [
        OAuthFlow::ClientCredentials,
        OAuthFlow::AuthorizationCode,
        OAuthFlow::Password,
    ];
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Auth {
    pub kind: AuthKind,
    pub token: String,
    pub username: String,
    pub password: String,
    pub key_name: String,
    pub key_value: String,
    /// An API key goes in a header (`true`) or in the address.
    pub key_in_header: bool,
    pub oauth_flow: OAuthFlow,
    pub token_url: String,
    pub auth_url: String,
    /// Where the browser comes back after the sign-in (a local address).
    pub redirect_uri: String,
    pub client_id: String,
    pub client_secret: String,
    pub scope: String,
    pub access_key: String,
    pub secret_key: String,
    pub session_token: String,
    pub region: String,
    pub service: String,
    /// The algorithm of a JWT: `HS256`, `HS384` or `HS512`.
    pub jwt_alg: String,
    pub jwt_secret: String,
    /// The claims of a JWT, as JSON (`exp` and `iat` are added when absent).
    pub jwt_payload: String,
}

impl Default for Auth {
    fn default() -> Self {
        Auth {
            kind: AuthKind::None,
            token: String::new(),
            username: String::new(),
            password: String::new(),
            key_name: String::new(),
            key_value: String::new(),
            key_in_header: true,
            oauth_flow: OAuthFlow::ClientCredentials,
            token_url: String::new(),
            auth_url: String::new(),
            redirect_uri: String::new(),
            client_id: String::new(),
            client_secret: String::new(),
            scope: String::new(),
            access_key: String::new(),
            secret_key: String::new(),
            session_token: String::new(),
            region: String::new(),
            service: String::new(),
            jwt_alg: "HS256".to_string(),
            jwt_secret: String::new(),
            jwt_payload: String::new(),
        }
    }
}

impl Auth {
    /// The fields of an OAuth 2.0 sign-in with their `{{variables}}` filled in.
    pub fn substituted(&self, vars: &HashMap<String, String>) -> Auth {
        let sub = |text: &str| substitute(text.trim(), vars, &mut Vec::new());
        Auth {
            token_url: sub(&self.token_url),
            auth_url: sub(&self.auth_url),
            redirect_uri: sub(&self.redirect_uri),
            client_id: sub(&self.client_id),
            client_secret: substitute(&self.client_secret, vars, &mut Vec::new()),
            scope: sub(&self.scope),
            username: substitute(&self.username, vars, &mut Vec::new()),
            password: substitute(&self.password, vars, &mut Vec::new()),
            ..self.clone()
        }
    }

    /// The credentials, by the name they have in the keychain.
    pub fn secrets_mut(&mut self) -> [(&'static str, &mut String); 7] {
        [
            ("apiauth:token", &mut self.token),
            ("apiauth:password", &mut self.password),
            ("apiauth:key", &mut self.key_value),
            ("apiauth:client_secret", &mut self.client_secret),
            ("apiauth:secret_key", &mut self.secret_key),
            ("apiauth:session_token", &mut self.session_token),
            ("apiauth:jwt_secret", &mut self.jwt_secret),
        ]
    }
}

/// How a request is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Seconds before it gives up (0: no limit).
    pub timeout_secs: u64,
    pub follow_redirects: bool,
    /// The certificate of the server is checked.
    pub verify_tls: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            timeout_secs: 30,
            follow_redirects: true,
            verify_tls: true,
        }
    }
}

/// What a check looks at in the answer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckSource {
    #[default]
    Status,
    /// A header, named.
    Header,
    Body,
    /// A place of the JSON body, as `data.items[0].id`.
    Json,
    /// How long it took, in milliseconds.
    Time,
}

impl CheckSource {
    pub const ALL: [CheckSource; 5] = [
        CheckSource::Status,
        CheckSource::Header,
        CheckSource::Body,
        CheckSource::Json,
        CheckSource::Time,
    ];
}

impl std::fmt::Display for CheckSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&match self {
            CheckSource::Status => t!("api.check_status"),
            CheckSource::Header => t!("api.check_header"),
            CheckSource::Body => t!("api.check_body"),
            CheckSource::Json => t!("api.check_json"),
            CheckSource::Time => t!("api.check_time"),
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckOp {
    #[default]
    Equals,
    NotEquals,
    Contains,
    NotContains,
    Less,
    Greater,
    Exists,
    /// A regular expression.
    Matches,
    /// One of a list (`a, b, c` or a JSON list).
    In,
    /// The type of a JSON value: `string`, `number`, `integer`, `boolean`,
    /// `null`, `array`, `object`.
    TypeIs,
    /// A JSON value that follows a JSON Schema.
    Schema,
}

impl CheckOp {
    pub const ALL: [CheckOp; 11] = [
        CheckOp::Equals,
        CheckOp::NotEquals,
        CheckOp::Contains,
        CheckOp::NotContains,
        CheckOp::Less,
        CheckOp::Greater,
        CheckOp::Exists,
        CheckOp::Matches,
        CheckOp::In,
        CheckOp::TypeIs,
        CheckOp::Schema,
    ];
}

impl std::fmt::Display for CheckOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&match self {
            CheckOp::Equals => t!("api.op_equals"),
            CheckOp::NotEquals => t!("api.op_not_equals"),
            CheckOp::Contains => t!("api.op_contains"),
            CheckOp::NotContains => t!("api.op_not_contains"),
            CheckOp::Less => t!("api.op_less"),
            CheckOp::Greater => t!("api.op_greater"),
            CheckOp::Exists => t!("api.op_exists"),
            CheckOp::Matches => t!("api.op_matches"),
            CheckOp::In => t!("api.op_in"),
            CheckOp::TypeIs => t!("api.op_type"),
            CheckOp::Schema => t!("api.op_schema"),
        })
    }
}

/// A test of the answer: what it looks at, how, and what it expects (the
/// `{{variables}}` are filled in).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Check {
    pub enabled: bool,
    pub source: CheckSource,
    /// The header or the place in the JSON.
    pub name: String,
    pub op: CheckOp,
    pub expected: String,
}

impl Default for Check {
    fn default() -> Self {
        Check {
            enabled: true,
            source: CheckSource::Status,
            name: String::new(),
            op: CheckOp::Equals,
            expected: "200".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractSource {
    #[default]
    Json,
    Header,
    /// A regular expression on the body: its first group, or all of it.
    Body,
}

impl ExtractSource {
    pub const ALL: [ExtractSource; 3] = [
        ExtractSource::Json,
        ExtractSource::Header,
        ExtractSource::Body,
    ];
}

impl std::fmt::Display for ExtractSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&match self {
            ExtractSource::Json => t!("api.check_json"),
            ExtractSource::Header => t!("api.check_header"),
            ExtractSource::Body => t!("api.extract_regex"),
        })
    }
}

/// A value of the answer kept in a variable of the environment, for the
/// requests that follow (a token, an id).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Extract {
    pub enabled: bool,
    pub variable: String,
    pub source: ExtractSource,
    pub path: String,
}

impl Default for Extract {
    fn default() -> Self {
        Extract {
            enabled: true,
            variable: String::new(),
            source: ExtractSource::Json,
            path: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Request {
    pub id: u64,
    pub name: String,
    pub method: Method,
    pub url: String,
    pub params: Vec<Pair>,
    pub headers: Vec<Pair>,
    pub body: Body,
    pub auth: Auth,
    pub settings: Settings,
    /// Tests of the answer.
    pub checks: Vec<Check>,
    /// Values of the answer kept for the next requests.
    pub extracts: Vec<Extract>,
    /// A script that runs before the request is made ready.
    pub pre_script: String,
    /// A script that runs on the answer.
    pub post_script: String,
    /// Answers kept as examples (they are what the mock server says).
    pub examples: Vec<Example>,
    /// `GET /pets/{id}` for a request made from an OpenAPI description.
    pub sync_key: String,
    /// The request as the description last made it, to merge a new one.
    pub sync_base: Option<Box<Request>>,
}

/// An answer kept with its request.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Example {
    pub name: String,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub time: String,
}

impl Request {
    pub fn new(name: &str) -> Request {
        Request {
            name: name.to_string(),
            ..Request::default()
        }
    }

    /// The request with what its folders and its collection give it: their
    /// headers (unless it sets the same) and their sign-in (when it says to
    /// inherit it).
    pub fn with_scope(&self, inherited: &Inherited) -> Request {
        let mut out = self.clone();
        let mut headers: Vec<Pair> = inherited
            .headers
            .iter()
            .filter(|h| {
                !self
                    .headers
                    .iter()
                    .any(|own| own.enabled && own.key.trim().eq_ignore_ascii_case(h.key.trim()))
            })
            .cloned()
            .collect();
        headers.extend(self.headers.iter().cloned());
        out.headers = headers;
        if self.auth.kind == AuthKind::Inherit {
            out.auth = inherited.auth.clone().unwrap_or_default();
        }
        out
    }

    /// What the request is called in a list: its name, or else its address.
    pub fn title(&self) -> String {
        if !self.name.trim().is_empty() {
            self.name.trim().to_string()
        } else if !self.url.trim().is_empty() {
            self.url.trim().to_string()
        } else {
            String::new()
        }
    }
}

/// A folder of requests, in a collection or in another folder.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folder {
    pub id: u64,
    pub name: String,
    pub items: Vec<Item>,
    #[serde(skip_serializing_if = "Scope::is_empty")]
    pub scope: Scope,
}

/// What a collection or a folder gives to the requests under it: variables,
/// headers, a sign-in, scripts. A request can set its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scope {
    pub vars: Vec<Pair>,
    pub headers: Vec<Pair>,
    /// `Inherit` (the default): nothing is said here.
    pub auth: Auth,
    pub pre_script: String,
    pub post_script: String,
}

impl Default for Scope {
    fn default() -> Self {
        Scope {
            vars: Vec::new(),
            headers: Vec::new(),
            auth: Auth {
                kind: AuthKind::Inherit,
                ..Auth::default()
            },
            pre_script: String::new(),
            post_script: String::new(),
        }
    }
}

impl Scope {
    pub fn is_empty(&self) -> bool {
        *self == Scope::default()
    }
}

/// What the scopes above a request give it, the nearest winning.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Inherited {
    pub vars: HashMap<String, String>,
    pub headers: Vec<Pair>,
    pub auth: Option<Auth>,
    /// The scripts, the collection's first.
    pub pre_scripts: Vec<String>,
    pub post_scripts: Vec<String>,
}

impl Inherited {
    /// `scopes` goes from the collection down to the folder of the request.
    pub fn of(scopes: &[&Scope]) -> Inherited {
        let mut out = Inherited::default();
        for scope in scopes {
            for v in scope
                .vars
                .iter()
                .filter(|v| v.enabled && !v.key.trim().is_empty())
            {
                out.vars.insert(v.key.trim().to_string(), v.value.clone());
            }
            for h in scope
                .headers
                .iter()
                .filter(|h| h.enabled && !h.key.trim().is_empty())
            {
                // A nearer scope sets a header again: it replaces the one above.
                out.headers
                    .retain(|o| !o.key.trim().eq_ignore_ascii_case(h.key.trim()));
                out.headers.push(h.clone());
            }
            if scope.auth.kind != AuthKind::Inherit {
                out.auth = Some(scope.auth.clone());
            }
            if !scope.pre_script.trim().is_empty() {
                out.pre_scripts.push(scope.pre_script.clone());
            }
            if !scope.post_script.trim().is_empty() {
                out.post_scripts.push(scope.post_script.clone());
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum Item {
    Folder(Folder),
    Request(Request),
}

impl Item {
    pub fn id(&self) -> u64 {
        match self {
            Item::Folder(f) => f.id,
            Item::Request(r) => r.id,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Collection {
    pub id: u64,
    pub name: String,
    pub items: Vec<Item>,
    #[serde(skip_serializing_if = "Scope::is_empty")]
    pub scope: Scope,
    /// The OpenAPI description the collection was made from.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
}

impl Collection {
    /// A folder or a request of the collection, by its id.
    pub fn find_item(&self, id: u64) -> Option<&Item> {
        fn walk(items: &[Item], id: u64) -> Option<&Item> {
            for item in items {
                if item.id() == id {
                    return Some(item);
                }
                if let Item::Folder(f) = item {
                    if let Some(found) = walk(&f.items, id) {
                        return Some(found);
                    }
                }
            }
            None
        }
        walk(&self.items, id)
    }

    /// The requests to run, in order, each with the folders it is in
    /// (`Shop / Admin`): all of them, or those of a folder or one request.
    pub fn steps(&self, target: Option<u64>) -> Vec<(String, Request)> {
        fn walk(
            items: &[Item],
            path: &str,
            all: bool,
            target: u64,
            out: &mut Vec<(String, Request)>,
        ) {
            for item in items {
                match item {
                    Item::Request(r) if all || r.id == target => {
                        out.push((path.to_string(), r.clone()))
                    }
                    Item::Request(_) => {}
                    Item::Folder(f) => {
                        let here = if path.is_empty() {
                            f.name.clone()
                        } else {
                            format!("{path} / {}", f.name)
                        };
                        walk(&f.items, &here, all || f.id == target, target, out);
                    }
                }
            }
        }
        let mut out = Vec::new();
        walk(
            &self.items,
            "",
            target.is_none(),
            target.unwrap_or(0),
            &mut out,
        );
        out
    }

    /// The scopes from the collection down to what holds `id` (a request, or
    /// a folder, which is then the last), the collection's first.
    pub fn scopes_to(&self, id: u64) -> Vec<&Scope> {
        fn walk<'a>(items: &'a [Item], id: u64, path: &mut Vec<&'a Scope>) -> bool {
            for item in items {
                match item {
                    Item::Request(r) if r.id == id => return true,
                    Item::Folder(f) => {
                        path.push(&f.scope);
                        if f.id == id || walk(&f.items, id, path) {
                            return true;
                        }
                        path.pop();
                    }
                    _ => {}
                }
            }
            false
        }
        let mut path = vec![&self.scope];
        if id != 0 {
            walk(&self.items, id, &mut path);
        }
        path
    }

    /// What a request or a folder gets from above.
    pub fn inherited(&self, id: u64) -> Inherited {
        Inherited::of(&self.scopes_to(id))
    }

    /// The scope of a folder (id 0: the collection's).
    pub fn scope_mut(&mut self, id: u64) -> Option<&mut Scope> {
        fn find(items: &mut [Item], id: u64) -> Option<&mut Scope> {
            for item in items {
                if let Item::Folder(f) = item {
                    if f.id == id {
                        return Some(&mut f.scope);
                    }
                    if let Some(found) = find(&mut f.items, id) {
                        return Some(found);
                    }
                }
            }
            None
        }
        if id == 0 {
            Some(&mut self.scope)
        } else {
            find(&mut self.items, id)
        }
    }

    /// The scope of a folder (id 0: the collection's).
    pub fn scope(&self, id: u64) -> Option<&Scope> {
        if id == 0 {
            return Some(&self.scope);
        }
        fn find(items: &[Item], id: u64) -> Option<&Scope> {
            items.iter().find_map(|item| match item {
                Item::Folder(f) if f.id == id => Some(&f.scope),
                Item::Folder(f) => find(&f.items, id),
                _ => None,
            })
        }
        find(&self.items, id)
    }

    /// The request with this id, wherever it is.
    pub fn request(&self, id: u64) -> Option<&Request> {
        fn find(items: &[Item], id: u64) -> Option<&Request> {
            items.iter().find_map(|item| match item {
                Item::Request(r) if r.id == id => Some(r),
                Item::Folder(f) => find(&f.items, id),
                _ => None,
            })
        }
        find(&self.items, id)
    }

    pub fn request_mut(&mut self, id: u64) -> Option<&mut Request> {
        fn find(items: &mut [Item], id: u64) -> Option<&mut Request> {
            for item in items {
                match item {
                    Item::Request(r) if r.id == id => return Some(r),
                    Item::Folder(f) => {
                        if let Some(found) = find(&mut f.items, id) {
                            return Some(found);
                        }
                    }
                    _ => {}
                }
            }
            None
        }
        find(&mut self.items, id)
    }

    /// The list of items a folder (or the collection, for id 0) holds.
    pub fn items_of(&mut self, folder: u64) -> Option<&mut Vec<Item>> {
        fn has(items: &[Item], id: u64) -> bool {
            items.iter().any(|i| match i {
                Item::Folder(f) => f.id == id || has(&f.items, id),
                _ => false,
            })
        }
        #[allow(clippy::ptr_arg)]
        fn find(items: &mut Vec<Item>, id: u64) -> Option<&mut Vec<Item>> {
            let at = items.iter().position(|i| match i {
                Item::Folder(f) => f.id == id || has(&f.items, id),
                _ => false,
            })?;
            let Item::Folder(f) = &mut items[at] else {
                return None;
            };
            if f.id == id {
                Some(&mut f.items)
            } else {
                find(&mut f.items, id)
            }
        }
        if folder == 0 {
            Some(&mut self.items)
        } else {
            find(&mut self.items, folder)
        }
    }

    /// Takes an item out, wherever it is.
    pub fn remove(&mut self, id: u64) -> Option<Item> {
        fn take(items: &mut Vec<Item>, id: u64) -> Option<Item> {
            if let Some(at) = items.iter().position(|i| i.id() == id) {
                return Some(items.remove(at));
            }
            for item in items.iter_mut() {
                if let Item::Folder(f) = item {
                    if let Some(found) = take(&mut f.items, id) {
                        return Some(found);
                    }
                }
            }
            None
        }
        take(&mut self.items, id)
    }

    /// Puts a copy of a request after it, under a new id; the id of the copy.
    pub fn duplicate(&mut self, id: u64, new_id: u64, suffix: &str) -> Option<u64> {
        fn go(items: &mut Vec<Item>, id: u64, new_id: u64, suffix: &str) -> bool {
            if let Some(at) = items
                .iter()
                .position(|i| matches!(i, Item::Request(r) if r.id == id))
            {
                if let Item::Request(r) = &items[at] {
                    let mut copy = r.clone();
                    copy.id = new_id;
                    copy.name = format!("{} {suffix}", r.title());
                    items.insert(at + 1, Item::Request(copy));
                    return true;
                }
            }
            items.iter_mut().any(|i| match i {
                Item::Folder(f) => go(&mut f.items, id, new_id, suffix),
                _ => false,
            })
        }
        go(&mut self.items, id, new_id, suffix).then_some(new_id)
    }

    /// Renames a request or a folder.
    pub fn rename(&mut self, id: u64, name: &str) -> bool {
        fn go(items: &mut [Item], id: u64, name: &str) -> bool {
            for item in items {
                match item {
                    Item::Request(r) if r.id == id => {
                        r.name = name.to_string();
                        return true;
                    }
                    Item::Folder(f) => {
                        if f.id == id {
                            f.name = name.to_string();
                            return true;
                        }
                        if go(&mut f.items, id, name) {
                            return true;
                        }
                    }
                    _ => {}
                }
            }
            false
        }
        go(&mut self.items, id, name)
    }

    /// How many requests there are, in all the folders.
    pub fn count(&self) -> usize {
        fn count(items: &[Item]) -> usize {
            items
                .iter()
                .map(|i| match i {
                    Item::Request(_) => 1,
                    Item::Folder(f) => count(&f.items),
                })
                .sum()
        }
        count(&self.items)
    }

    /// The biggest id used, to give the next ones.
    pub fn max_id(&self) -> u64 {
        fn max(items: &[Item]) -> u64 {
            items
                .iter()
                .map(|i| match i {
                    Item::Request(r) => r.id,
                    Item::Folder(f) => f.id.max(max(&f.items)),
                })
                .max()
                .unwrap_or(0)
        }
        max(&self.items).max(self.id)
    }

    /// Gives each request and folder that has none an id of its own.
    pub fn number(&mut self, next: &mut u64) {
        fn go(items: &mut [Item], next: &mut u64) {
            for item in items {
                match item {
                    Item::Request(r) => {
                        if r.id == 0 {
                            *next += 1;
                            r.id = *next;
                        }
                    }
                    Item::Folder(f) => {
                        if f.id == 0 {
                            *next += 1;
                            f.id = *next;
                        }
                        go(&mut f.items, next);
                    }
                }
            }
        }
        go(&mut self.items, next);
    }
}

/// A variable of an environment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Variable {
    pub enabled: bool,
    pub key: String,
    pub value: String,
    /// Kept in the keychain, not in the file.
    pub secret: bool,
}

impl Default for Variable {
    fn default() -> Self {
        Variable {
            enabled: true,
            key: String::new(),
            value: String::new(),
            secret: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Environment {
    pub id: u64,
    pub name: String,
    pub vars: Vec<Variable>,
}

impl Environment {
    /// The variables that are on, by name.
    pub fn values(&self) -> HashMap<String, String> {
        self.vars
            .iter()
            .filter(|v| v.enabled && !v.key.trim().is_empty())
            .map(|v| (v.key.trim().to_string(), v.value.clone()))
            .collect()
    }
}

// ----------------------------------------------------------------- sending

/// What is sent: the request with everything filled in.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: ResolvedBody,
    pub settings: Settings,
    /// Variables the text asks for that nobody defined.
    pub missing: Vec<String>,
    /// What is done once the request is known (a signature) or the server
    /// has asked (a challenge).
    pub post_auth: PostAuth,
    /// Why a part of the sign-in could not be made.
    pub errors: Vec<String>,
}

/// The sign-ins that need the finished request or an answer of the server.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum PostAuth {
    #[default]
    None,
    Digest {
        username: String,
        password: String,
    },
    Aws {
        access_key: String,
        secret_key: String,
        session_token: String,
        region: String,
        service: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ResolvedBody {
    None,
    Bytes(Vec<u8>),
    /// A file, read when the request goes.
    File(String),
    /// The fields of a `multipart/form-data` body; a value that starts with
    /// `@` is the path of a file, read when the request goes.
    Multipart(Vec<(String, String)>),
}

/// A random 64-bit number (the standard library's per-hasher random keys).
pub fn random_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

/// The dynamic variables Postman knows, worked out when the request goes
/// (a variable the user defined under that name wins).
fn dynamic_variable(name: &str) -> Option<String> {
    match name {
        "$guid" | "$randomUUID" => {
            let (a, b) = (random_u64(), random_u64());
            let (hi, lo) = (
                (a & !0xF000) | 0x4000,
                (b & 0x3FFF_FFFF_FFFF_FFFF) | (1 << 63),
            );
            Some(format!(
                "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
                (hi >> 32) as u32,
                (hi >> 16) as u16,
                hi as u16,
                (lo >> 48) as u16,
                lo & 0xFFFF_FFFF_FFFF
            ))
        }
        "$timestamp" => std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs().to_string()),
        "$randomInt" => Some((random_u64() % 1001).to_string()),
        _ => None,
    }
}

/// Fills in the `{{name}}` of a text. What is not defined stays as it was,
/// and is noted in `missing`.
pub fn substitute(text: &str, vars: &HashMap<String, String>, missing: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = after[..end].trim();
        match vars.get(name).cloned().or_else(|| dynamic_variable(name)) {
            Some(value) => out.push_str(&value),
            None => {
                out.push_str(&rest[start..start + 2 + end + 2]);
                if !name.is_empty() && !missing.iter().any(|m| m == name) {
                    missing.push(name.to_string());
                }
            }
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// Notes the variables a text asks for that nobody defined, without
/// building the filled text.
fn note_missing(text: &str, vars: &HashMap<String, String>, missing: &mut Vec<String>) {
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            return;
        };
        let name = after[..end].trim();
        if !vars.contains_key(name)
            && dynamic_variable(name).is_none()
            && !name.is_empty()
            && !missing.iter().any(|m| m == name)
        {
            missing.push(name.to_string());
        }
        rest = &after[end + 2..];
    }
}

/// A text for an address: only what cannot be mistaken is left as it is.
pub fn percent_encode(text: &str, plus_for_space: bool) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' if plus_for_space => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(BASE64[(n >> 18) as usize & 63] as char);
        out.push(BASE64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            BASE64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            BASE64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn has_header(headers: &[(String, String)], name: &str) -> bool {
    headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name))
}

/// The address with the parameters after it (before a `#`).
pub fn with_query(url: &str, query: &[(String, String)]) -> String {
    if query.is_empty() {
        return url.to_string();
    }
    let (base, fragment) = match url.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (url, None),
    };
    let encoded: Vec<String> = query
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k, false), percent_encode(v, false)))
        .collect();
    let joiner = if base.contains('?') {
        if base.ends_with('?') || base.ends_with('&') {
            ""
        } else {
            "&"
        }
    } else {
        "?"
    };
    let mut out = format!("{base}{joiner}{}", encoded.join("&"));
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    out
}

impl Request {
    /// The request as it goes: variables filled in, parameters in the address,
    /// the sign-in and the type of the body in the headers.
    /// What `resolve(vars).missing` gives, without copying the whole request
    /// (it is asked for at every frame).
    pub fn missing(&self, vars: &HashMap<String, String>) -> Vec<String> {
        let mut missing = Vec::new();
        let mut note = |text: &str| note_missing(text, vars, &mut missing);
        note(self.url.trim());
        for p in self
            .params
            .iter()
            .filter(|p| p.enabled && !p.key.trim().is_empty())
        {
            note(p.key.trim());
            note(&p.value);
        }
        for h in self
            .headers
            .iter()
            .filter(|h| h.enabled && !h.key.trim().is_empty())
        {
            note(h.key.trim());
            note(&h.value);
        }
        let a = &self.auth;
        match a.kind {
            AuthKind::None | AuthKind::Inherit => {}
            AuthKind::Bearer => note(a.token.trim()),
            AuthKind::Basic | AuthKind::Digest => {
                note(&a.username);
                note(&a.password);
            }
            AuthKind::ApiKey => {
                note(a.key_name.trim());
                note(&a.key_value);
            }
            AuthKind::OAuth2 => {
                for text in [
                    &a.token_url,
                    &a.auth_url,
                    &a.client_id,
                    &a.client_secret,
                    &a.scope,
                    &a.username,
                    &a.password,
                ] {
                    note(text.trim());
                }
            }
            AuthKind::AwsSigV4 => {
                for text in [
                    &a.access_key,
                    &a.secret_key,
                    &a.session_token,
                    &a.region,
                    &a.service,
                ] {
                    note(text.trim());
                }
            }
            AuthKind::Jwt => {
                note(&a.jwt_secret);
                note(&a.jwt_payload);
            }
        }
        match self.body.kind {
            BodyKind::None => {}
            BodyKind::Json | BodyKind::Text => note(&self.body.text),
            BodyKind::GraphQl => {
                note(&self.body.text);
                note(&self.body.variables);
            }
            BodyKind::Form | BodyKind::Multipart => {
                for f in self
                    .body
                    .form
                    .iter()
                    .filter(|f| f.enabled && !f.key.trim().is_empty())
                {
                    note(f.key.trim());
                    note(&f.value);
                }
            }
            BodyKind::File => note(self.body.file.trim()),
        }
        missing
    }

    pub fn resolve(&self, vars: &HashMap<String, String>) -> Resolved {
        let mut missing = Vec::new();
        let mut sub = |text: &str| substitute(text, vars, &mut missing);
        let mut url = sub(self.url.trim());
        let mut query: Vec<(String, String)> = self
            .params
            .iter()
            .filter(|p| p.enabled && !p.key.trim().is_empty())
            .map(|p| (sub(p.key.trim()), sub(&p.value)))
            .collect();
        let mut headers: Vec<(String, String)> = self
            .headers
            .iter()
            .filter(|h| h.enabled && !h.key.trim().is_empty())
            .map(|h| (sub(h.key.trim()), sub(&h.value)))
            .collect();
        // The sign-in, unless a header already says it.
        let mut post_auth = PostAuth::None;
        let mut errors = Vec::new();
        match self.auth.kind {
            AuthKind::None | AuthKind::Inherit | AuthKind::OAuth2 => {}
            AuthKind::Bearer => {
                let token = sub(self.auth.token.trim());
                if !token.is_empty() && !has_header(&headers, "Authorization") {
                    headers.push(("Authorization".into(), format!("Bearer {token}")));
                }
            }
            AuthKind::Basic => {
                let (user, password) = (sub(&self.auth.username), sub(&self.auth.password));
                let nobody = user.is_empty() && password.is_empty();
                if !has_header(&headers, "Authorization") && !nobody {
                    headers.push((
                        "Authorization".into(),
                        format!("Basic {}", base64(format!("{user}:{password}").as_bytes())),
                    ));
                }
            }
            AuthKind::ApiKey => {
                let (name, value) = (sub(self.auth.key_name.trim()), sub(&self.auth.key_value));
                if !name.is_empty() {
                    if self.auth.key_in_header {
                        if !has_header(&headers, &name) {
                            headers.push((name, value));
                        }
                    } else {
                        query.push((name, value));
                    }
                }
            }
            AuthKind::Digest => {
                post_auth = PostAuth::Digest {
                    username: sub(&self.auth.username),
                    password: sub(&self.auth.password),
                };
            }
            AuthKind::AwsSigV4 => {
                post_auth = PostAuth::Aws {
                    access_key: sub(self.auth.access_key.trim()),
                    secret_key: sub(self.auth.secret_key.trim()),
                    session_token: sub(self.auth.session_token.trim()),
                    region: sub(self.auth.region.trim()),
                    service: sub(self.auth.service.trim()),
                };
            }
            AuthKind::Jwt => {
                let (secret, payload) = (sub(&self.auth.jwt_secret), sub(&self.auth.jwt_payload));
                match super::auth::jwt(&self.auth.jwt_alg, &secret, &payload) {
                    Ok(token) => {
                        if !has_header(&headers, "Authorization") {
                            headers.push(("Authorization".into(), format!("Bearer {token}")));
                        }
                    }
                    Err(e) => errors.push(e),
                }
            }
        }
        // No scheme: it is a local address, most of the time.
        if !url.is_empty() && !url.contains("://") && !url.starts_with("{{") {
            url = format!("http://{url}");
        }
        let url = with_query(&url, &query);
        let (body, content_type) = match self.body.kind {
            BodyKind::None => (ResolvedBody::None, None),
            BodyKind::Json => (
                ResolvedBody::Bytes(sub(&self.body.text).into_bytes()),
                Some("application/json"),
            ),
            BodyKind::Text => (
                ResolvedBody::Bytes(sub(&self.body.text).into_bytes()),
                Some("text/plain; charset=utf-8"),
            ),
            BodyKind::GraphQl => {
                let variables = sub(&self.body.variables);
                let mut object = serde_json::Map::new();
                object.insert(
                    "query".into(),
                    serde_json::Value::String(sub(&self.body.text)),
                );
                if !variables.trim().is_empty() {
                    match serde_json::from_str::<serde_json::Value>(&variables) {
                        Ok(value) => {
                            object.insert("variables".into(), value);
                        }
                        Err(e) => {
                            errors.push(t!("api.err_graphql_variables", error = e).to_string())
                        }
                    }
                }
                (
                    ResolvedBody::Bytes(serde_json::Value::Object(object).to_string().into_bytes()),
                    Some("application/json"),
                )
            }
            BodyKind::Form => {
                let fields: Vec<String> = self
                    .body
                    .form
                    .iter()
                    .filter(|f| f.enabled && !f.key.trim().is_empty())
                    .map(|f| {
                        format!(
                            "{}={}",
                            percent_encode(&sub(f.key.trim()), true),
                            percent_encode(&sub(&f.value), true)
                        )
                    })
                    .collect();
                (
                    ResolvedBody::Bytes(fields.join("&").into_bytes()),
                    Some("application/x-www-form-urlencoded"),
                )
            }
            BodyKind::Multipart => (
                ResolvedBody::Multipart(
                    self.body
                        .form
                        .iter()
                        .filter(|f| f.enabled && !f.key.trim().is_empty())
                        .map(|f| (sub(f.key.trim()), sub(&f.value)))
                        .collect(),
                ),
                // The boundary goes with the type: the client says both.
                None,
            ),
            BodyKind::File => (
                ResolvedBody::File(sub(self.body.file.trim())),
                Some("application/octet-stream"),
            ),
        };
        if let Some(kind) = content_type {
            if !has_header(&headers, "Content-Type") {
                headers.push(("Content-Type".into(), kind.into()));
            }
        }
        if !has_header(&headers, "User-Agent") {
            headers.push((
                "User-Agent".into(),
                format!("Ardoise/{}", env!("CARGO_PKG_VERSION")),
            ));
        }
        if !has_header(&headers, "Accept") {
            headers.push(("Accept".into(), "*/*".into()));
        }
        Resolved {
            method: self.method,
            url,
            headers,
            body,
            settings: self.settings,
            missing,
            post_auth,
            errors,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(list: &[(&str, &str)]) -> HashMap<String, String> {
        list.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn variables_are_filled_in_and_the_unknown_ones_are_noted() {
        let mut missing = Vec::new();
        let v = vars(&[("host", "api.test"), ("id", "7")]);
        assert_eq!(
            substitute("https://{{host}}/users/{{ id }}", &v, &mut missing),
            "https://api.test/users/7"
        );
        assert!(missing.is_empty());
        assert_eq!(
            substitute("{{nope}} and {{nope}} and {{ other }}", &v, &mut missing),
            "{{nope}} and {{nope}} and {{ other }}"
        );
        assert_eq!(missing, vec!["nope", "other"]);
        // An open brace with no end is plain text.
        assert_eq!(substitute("a {{ b", &v, &mut Vec::new()), "a {{ b");
        assert_eq!(substitute("", &v, &mut Vec::new()), "");
    }

    #[test]
    fn dynamic_variables_are_worked_out_when_sent() {
        let v = HashMap::new();
        let mut missing = Vec::new();
        let out = substitute("{{$guid}}|{{$timestamp}}|{{$randomInt}}", &v, &mut missing);
        assert!(missing.is_empty());
        let parts: Vec<&str> = out.split('|').collect();
        assert_eq!(parts[0].len(), 36);
        assert_eq!(parts[0].as_bytes()[14], b'4');
        assert!(parts[1].parse::<u64>().unwrap() > 1_600_000_000);
        assert!(parts[2].parse::<u32>().unwrap() <= 1000);
        let mut own = HashMap::new();
        own.insert("$guid".to_string(), "mine".to_string());
        assert_eq!(substitute("{{$guid}}", &own, &mut missing), "mine");
    }

    #[test]
    fn text_is_made_safe_for_an_address() {
        assert_eq!(percent_encode("a b&c=d/é", false), "a%20b%26c%3Dd%2F%C3%A9");
        assert_eq!(percent_encode("a b", true), "a+b");
        assert_eq!(percent_encode("A-z_0.9~", false), "A-z_0.9~");
    }

    #[test]
    fn base64_is_the_standard_one() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"user:pass"), "dXNlcjpwYXNz");
    }

    #[test]
    fn the_parameters_go_after_the_address_before_a_fragment() {
        let q = vec![("a".to_string(), "1 2".to_string())];
        assert_eq!(with_query("http://x/p", &q), "http://x/p?a=1%202");
        assert_eq!(with_query("http://x/p?z=1", &q), "http://x/p?z=1&a=1%202");
        assert_eq!(with_query("http://x/p?", &q), "http://x/p?a=1%202");
        assert_eq!(with_query("http://x/p#top", &q), "http://x/p?a=1%202#top");
        assert_eq!(with_query("http://x/p", &[]), "http://x/p");
    }

    #[test]
    fn a_request_is_made_ready_with_its_variables_headers_and_sign_in() {
        let mut r = Request::new("one");
        r.method = Method::Post;
        r.url = "{{host}}/items".into();
        r.params = vec![Pair::new("q", "{{term}}"), {
            let mut off = Pair::new("skip", "me");
            off.enabled = false;
            off
        }];
        r.headers = vec![Pair::new("X-Id", "{{id}}")];
        r.body = Body {
            kind: BodyKind::Json,
            text: "{\"n\": \"{{id}}\"}".into(),
            ..Body::default()
        };
        r.auth = Auth {
            kind: AuthKind::Bearer,
            token: "{{token}}".into(),
            ..Auth::default()
        };
        let v = vars(&[
            ("host", "localhost:3000"),
            ("term", "a b"),
            ("id", "9"),
            ("token", "tk"),
        ]);
        let out = r.resolve(&v);
        assert_eq!(out.method, Method::Post);
        // No scheme: http. The parameter that is off is left out.
        assert_eq!(out.url, "http://localhost:3000/items?q=a%20b");
        assert_eq!(out.body, ResolvedBody::Bytes(b"{\"n\": \"9\"}".to_vec()));
        let get = |name: &str| {
            out.headers
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("X-Id"), Some("9"));
        assert_eq!(get("Authorization"), Some("Bearer tk"));
        assert_eq!(get("Content-Type"), Some("application/json"));
        assert!(get("User-Agent").unwrap().starts_with("Ardoise/"));
        assert_eq!(get("Accept"), Some("*/*"));
        assert!(out.missing.is_empty());
    }

    #[test]
    fn what_the_user_wrote_in_a_header_wins_over_the_defaults() {
        let mut r = Request::new("");
        r.url = "https://x".into();
        r.headers = vec![
            Pair::new("authorization", "Token abc"),
            Pair::new("content-type", "application/vnd.api+json"),
            Pair::new("User-Agent", "mine"),
        ];
        r.body = Body {
            kind: BodyKind::Json,
            text: "{}".into(),
            ..Body::default()
        };
        r.auth = Auth {
            kind: AuthKind::Basic,
            username: "u".into(),
            password: "p".into(),
            ..Auth::default()
        };
        let out = r.resolve(&HashMap::new());
        let count = |name: &str| {
            out.headers
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case(name))
                .count()
        };
        assert_eq!(
            (
                count("authorization"),
                count("content-type"),
                count("user-agent")
            ),
            (1, 1, 1)
        );
        assert_eq!(out.headers[0].1, "Token abc");
    }

    #[test]
    fn basic_and_api_key_sign_ins_are_made() {
        let mut r = Request::new("");
        r.url = "https://x/p".into();
        r.auth = Auth {
            kind: AuthKind::Basic,
            username: "user".into(),
            password: "pass".into(),
            ..Auth::default()
        };
        let out = r.resolve(&HashMap::new());
        assert!(out.headers.contains(&(
            "Authorization".to_string(),
            "Basic dXNlcjpwYXNz".to_string()
        )));
        r.auth = Auth {
            kind: AuthKind::ApiKey,
            key_name: "api_key".into(),
            key_value: "k 1".into(),
            key_in_header: false,
            ..Auth::default()
        };
        assert_eq!(r.resolve(&HashMap::new()).url, "https://x/p?api_key=k%201");
        r.auth.key_in_header = true;
        let out = r.resolve(&HashMap::new());
        assert!(out
            .headers
            .contains(&("api_key".to_string(), "k 1".to_string())));
        assert_eq!(out.url, "https://x/p");
    }

    #[test]
    fn a_form_is_encoded_and_a_file_is_left_to_be_read() {
        let mut r = Request::new("");
        r.url = "https://x".into();
        r.body = Body {
            kind: BodyKind::Form,
            form: vec![Pair::new("a b", "c&d"), Pair::new("e", "é")],
            ..Body::default()
        };
        let out = r.resolve(&HashMap::new());
        assert_eq!(
            out.body,
            ResolvedBody::Bytes(b"a+b=c%26d&e=%C3%A9".to_vec())
        );
        assert!(out.headers.contains(&(
            "Content-Type".to_string(),
            "application/x-www-form-urlencoded".to_string()
        )));
        r.body = Body {
            kind: BodyKind::File,
            file: "/tmp/{{name}}.bin".into(),
            ..Body::default()
        };
        let out = r.resolve(&vars(&[("name", "x")]));
        assert_eq!(out.body, ResolvedBody::File("/tmp/x.bin".into()));
    }

    #[test]
    fn a_collection_finds_renames_moves_and_counts() {
        let request = |id, name: &str| {
            Item::Request(Request {
                id,
                name: name.into(),
                ..Request::default()
            })
        };
        let mut c = Collection {
            id: 1,
            name: "api".into(),
            items: vec![
                request(2, "list"),
                Item::Folder(Folder {
                    id: 3,
                    name: "users".into(),
                    items: vec![
                        request(4, "get"),
                        Item::Folder(Folder {
                            id: 5,
                            name: "deep".into(),
                            items: vec![request(6, "x")],
                            ..Folder::default()
                        }),
                    ],
                    ..Folder::default()
                }),
            ],
            ..Collection::default()
        };
        assert_eq!(c.count(), 3);
        assert_eq!(c.max_id(), 6);
        assert_eq!(c.request(6).map(|r| r.name.as_str()), Some("x"));
        assert!(c.rename(5, "deeper") && c.rename(4, "fetch"));
        assert_eq!(c.request(4).unwrap().name, "fetch");
        let taken = c.remove(4).unwrap();
        assert_eq!(taken.id(), 4);
        c.items_of(5).unwrap().push(taken);
        assert_eq!(c.items_of(5).unwrap().len(), 2);
        assert!(c.items_of(99).is_none());
        assert!(c.remove(99).is_none());
        // A copy comes right after the request it copies, in its folder.
        assert_eq!(c.duplicate(6, 20, "copy"), Some(20));
        assert_eq!(c.request(20).unwrap().name, "x copy");
        assert_eq!(
            c.items_of(5)
                .unwrap()
                .iter()
                .map(Item::id)
                .collect::<Vec<_>>(),
            vec![6, 20, 4]
        );
        assert_eq!(c.duplicate(99, 21, "copy"), None);
        assert!(c.remove(20).is_some());
        c.request_mut(2).unwrap().url = "https://x".into();
        assert_eq!(c.request(2).unwrap().url, "https://x");
        // Items without an id are numbered after the last one.
        c.items.push(request(0, "new"));
        let mut next = c.max_id();
        c.number(&mut next);
        assert_eq!(next, 7);
        assert_eq!(c.items.last().unwrap().id(), 7);
    }

    #[test]
    fn an_environment_gives_the_variables_that_are_on() {
        let env = Environment {
            id: 1,
            name: "dev".into(),
            vars: vec![
                Variable {
                    key: "host".into(),
                    value: "a".into(),
                    ..Variable::default()
                },
                Variable {
                    enabled: false,
                    key: "off".into(),
                    value: "b".into(),
                    ..Variable::default()
                },
                Variable {
                    key: " ".into(),
                    ..Variable::default()
                },
            ],
        };
        assert_eq!(env.values(), vars(&[("host", "a")]));
    }

    #[test]
    fn the_missing_variables_are_the_same_without_filling_in_the_request() {
        let mut r = Request::new("x");
        r.url = "{{host}}/a?b={{one}}".into();
        r.headers.push(Pair::new("{{hk}}", "{{two}}"));
        r.auth.kind = AuthKind::Bearer;
        r.auth.token = "{{tok}}".into();
        r.body.kind = BodyKind::Json;
        r.body.text = "{\"a\": \"{{three}} {{ one }} {{host}} {{\"}".into();
        let v = vars(&[("host", "h")]);
        assert_eq!(r.missing(&v), r.resolve(&v).missing);
        assert_eq!(r.missing(&v), vec!["one", "hk", "two", "tok", "three"]);
    }

    #[test]
    fn a_request_survives_its_file_and_older_files_still_load() {
        let mut r = Request::new("n");
        r.method = Method::Patch;
        r.body.kind = BodyKind::Form;
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), r);
        // A file with only a few fields.
        let old: Request = serde_json::from_str(r#"{"name":"a","url":"x"}"#).unwrap();
        assert_eq!(old.method, Method::Get);
        assert!(old.settings.follow_redirects && old.settings.verify_tls);
        assert_eq!(Method::parse(" post "), Some(Method::Post));
        assert_eq!(Method::parse("nope"), None);
    }
}
