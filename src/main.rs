//! The API plugin of Ardoise: a light version of Postman. Requests to an
//! API in tabs, the collections that keep them, the environments with their
//! variables, the history, tests of the answers, imports and exports of
//! Postman, OpenAPI and cURL.

#[macro_use]
extern crate rust_i18n;

i18n!("locales", fallback = "en");

mod api;
mod cli;
mod fsutil;
mod secrets;
mod state;
mod ui;

use std::sync::{Arc, Mutex, MutexGuard};

use ardoise_plugin::protocol::{
    CompletionItem, CompletionParams, Completions, Context, InitializeParams,
    Settings as EditorSettings, UiEvent,
};
use ardoise_plugin::ui::{card, checkbox, help, input, row, text, Node, TextStyle};
use ardoise_plugin::{run, Host, Plugin};
use serde::{Deserialize, Serialize};

use api::model::{
    self, CheckOp, CheckSource, Collection, Environment, ExtractSource, Folder, Item, Method, Pair,
    Request, Variable,
};
use api::store::HistoryEntry;
use api::{codegen, curl, http, openapi, pipeline, postman, runner, socket, store};
use state::{Api, Dialog, NameFor, Removal, ReqSection, RespSection, ResponseView, Side};

const PANEL: &str = "api";
const SETTINGS: &str = "settings";
/// The window of the big dialogs (cURL, environments, cookies, scope, run, export).
const DIALOG: &str = "dialog";

/// What the client trusts and goes through (Preferences › Plugins).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct NetworkSettings {
    #[serde(default)]
    ca_file: String,
    #[serde(default)]
    client_cert: String,
    #[serde(default)]
    proxy: String,
    #[serde(default = "thirty")]
    timeout_secs: u64,
    #[serde(default = "yes")]
    follow_redirects: bool,
    #[serde(default = "yes")]
    verify_tls: bool,
    #[serde(default)]
    headers: String,
    /// The cookies are kept between two runs (in the data folder).
    #[serde(default)]
    persist_cookies: bool,
}

fn thirty() -> u64 {
    30
}

fn yes() -> bool {
    true
}

impl Default for NetworkSettings {
    fn default() -> Self {
        NetworkSettings {
            ca_file: String::new(),
            client_cert: String::new(),
            proxy: String::new(),
            timeout_secs: 30,
            follow_redirects: true,
            verify_tls: true,
            headers: String::new(),
            persist_cookies: false,
        }
    }
}

impl NetworkSettings {
    fn apply(&self) {
        http::set_network(http::Network {
            ca_file: self.ca_file.clone(),
            client_cert: self.client_cert.clone(),
            proxy: self.proxy.clone(),
            timeout_secs: self.timeout_secs,
            follow_redirects: self.follow_redirects,
            verify_tls: self.verify_tls,
            headers: self.headers.clone(),
        });
    }
}

/// The requests open in tabs, kept between two runs of the editor.
#[derive(Default, Serialize, Deserialize)]
struct KeptTabs {
    #[serde(default)]
    tabs: std::collections::BTreeMap<String, state::ReqTab>,
    #[serde(default)]
    counter: u64,
}

/// Sets a field of a sign-in from the id of its input (`token`, `user`, …).
/// `true` when what was set changes what is drawn (a choice, not typing).
fn set_auth_field(a: &mut model::Auth, field: &str, text: String, checked: bool) -> bool {
    match field {
        "kind" => {
            if let Some((k, _)) = ui::auth_kinds().into_iter().find(|(_, l)| *l == text) {
                a.kind = k;
            }
            return true;
        }
        "flow" => {
            if let Some((f, _)) = ui::flows().into_iter().find(|(_, l)| *l == text) {
                a.oauth_flow = f;
            }
            return true;
        }
        "jwt_alg" => {
            a.jwt_alg = text;
            return true;
        }
        "key_in_header" => {
            a.key_in_header = checked;
            return true;
        }
        "token" => a.token = text,
        "user" => a.username = text,
        "pass" => a.password = text,
        "key_name" => a.key_name = text,
        "key_value" => a.key_value = text,
        "token_url" => a.token_url = text,
        "auth_url" => a.auth_url = text,
        "redirect" => a.redirect_uri = text,
        "client_id" => a.client_id = text,
        "client_secret" => a.client_secret = text,
        "scope" => a.scope = text,
        "access_key" => a.access_key = text,
        "secret_key" => a.secret_key = text,
        "session_token" => a.session_token = text,
        "region" => a.region = text,
        "service" => a.service = text,
        "jwt_secret" => a.jwt_secret = text,
        "jwt_payload" => a.jwt_payload = text,
        _ => {}
    }
    false
}

struct ApiPlugin {
    /// What the settings panel shows and changes. With an editor that keeps
    /// the changes waiting it replaces `network` on Apply only.
    draft: NetworkSettings,
    /// The editor keeps the changes waiting for Apply.
    waits: bool,
    shared: Arc<Mutex<Api>>,
    network: NetworkSettings,
    data_dir: std::path::PathBuf,
    runtime: tokio::runtime::Runtime,
    /// Removed with its data: nothing is written again, the keychain least
    /// of all.
    forgotten: bool,
}

fn lock(shared: &Arc<Mutex<Api>>) -> MutexGuard<'_, Api> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

/// Draws the panel and the window of the big dialog (opened or closed with it).
fn draw_panel_of(host: &Host, shared: &Arc<Mutex<Api>>) {
    let (panel, head, content, open) = {
        let api = lock(shared);
        let head = api.dialog.as_ref().map(|d| ui::window_head(&api, d));
        (ui::panel(&api), head, ui::window(&api), api.window.clone())
    };
    host.render(PANEL, panel);
    // A big dialog is a window over the editor; it closes with the dialog.
    match (head, content) {
        (Some((title, icon, subtitle)), Some(node)) => {
            if open.as_deref() != Some(title.as_str()) {
                let _ = host.open_dialog_with(DIALOG, title.clone(), icon, subtitle);
                lock(shared).window = Some(title);
            }
            host.render(DIALOG, node);
        }
        _ => {
            if open.is_some() {
                lock(shared).window = None;
                host.close_tab(DIALOG);
            }
        }
    }
}

/// The table of a request a name of the panel speaks of.
/// The collection and the id (0: the collection itself) of a row of the
/// tree: `c:<collection>:0`, `f:<collection>:<folder>`, `r:<collection>:<request>`.
fn tree_row(item: &str) -> Option<(u64, u64)> {
    let parts: Vec<u64> = item
        .split(':')
        .skip(1)
        .filter_map(|n| n.parse().ok())
        .collect();
    Some((*parts.first()?, *parts.get(1)?))
}

fn pairs_mut<'a>(request: &'a mut Request, table: &str) -> Option<&'a mut Vec<Pair>> {
    match table {
        "params" => Some(&mut request.params),
        "headers" => Some(&mut request.headers),
        "form" => Some(&mut request.body.form),
        _ => None,
    }
}

impl ApiPlugin {
    fn api(&self) -> MutexGuard<'_, Api> {
        lock(&self.shared)
    }

    fn draw_panel(&self, host: &Host) {
        draw_panel_of(host, &self.shared);
    }

    fn draw_tab(&self, host: &Host, id: &str) {
        let api = self.api();
        if let Some(tab) = api.tabs.get(id) {
            host.render(id, ui::tab(&api, tab));
            host.tab_dirty(id, tab.changed());
        }
    }

    fn tabs_file(&self) -> std::path::PathBuf {
        self.data_dir.join("tabs.json")
    }

    /// Keeps the requests of the tabs (without their credentials).
    fn keep_tabs(&self) {
        let api = self.api();
        let bare = |request: &Request| {
            let mut request = request.clone();
            for (_, value) in request.auth.secrets_mut() {
                if !value.contains("{{") {
                    value.clear();
                }
            }
            // The answers kept with it are not a secret of the tab's.
            request
        };
        let mut kept = KeptTabs {
            counter: api.counter,
            ..KeptTabs::default()
        };
        for (id, tab) in &api.tabs {
            let mut copy = state::ReqTab::new(bare(&tab.request), tab.origin);
            copy.kept = bare(&tab.kept);
            copy.section = tab.section;
            copy.save_target = tab.save_target;
            kept.tabs.insert(id.clone(), copy);
        }
        if let Ok(json) = serde_json::to_string_pretty(&kept) {
            let _ = fsutil::write_atomic(&self.tabs_file(), json.as_bytes(), true);
        }
    }

    /// Opens a request in a tab of its own (the tab it has, if it has one).
    /// A blank request, with the settings the preferences give.
    fn new_request(&self) -> Request {
        let mut request = Request::new("");
        request.settings = http::request_defaults();
        request
    }

    fn open(&self, host: &Host, request: Request, origin: Option<(u64, u64)>) {
        let (id, title) = {
            let mut api = self.api();
            if let Some(id) = origin.and_then(|(c, r)| api.tab_of(c, r)) {
                let title = api.tabs[&id].title();
                (id, title)
            } else {
                let id = api.add_tab(request, origin);
                let title = api.tabs[&id].title();
                (id, title)
            }
        };
        let _ = host.open_tab(&id, title);
        self.api().focus = Some(id.clone());
        self.draw_tab(host, &id);
        self.draw_panel(host);
        self.keep_tabs();
    }

    /// Keeps the request of a tab in its collection (a new one, in the one
    /// chosen, the first, or a new one).
    fn save(&self, host: &Host, id: &str) {
        let title = {
            let mut api = self.api();
            let Some(tab) = api.tabs.get(id) else {
                return;
            };
            let (request, origin, target) = (tab.request.clone(), tab.origin, tab.save_target);
            match origin {
                Some((c, r)) => {
                    if let Some(slot) = api.collection_mut(c).and_then(|col| col.request_mut(r)) {
                        let mut kept = request;
                        kept.id = r;
                        *slot = kept;
                    }
                    api.save_collection(c);
                }
                None => {
                    let collection = target
                        .filter(|c| api.collection(*c).is_some())
                        .or_else(|| api.collections.first().map(|c| c.id));
                    let collection = match collection {
                        Some(c) => c,
                        None => {
                            let c = api.new_id();
                            api.collections.push(Collection {
                                id: c,
                                name: t!("api.default_collection").to_string(),
                                items: Vec::new(),
                                ..Collection::default()
                            });
                            c
                        }
                    };
                    let r = api.new_id();
                    let mut kept = request;
                    kept.id = r;
                    if let Some(col) = api.collection_mut(collection) {
                        col.items.push(Item::Request(kept));
                    }
                    api.open.insert(collection);
                    api.save_collection(collection);
                    if let Some(tab) = api.tabs.get_mut(id) {
                        tab.origin = Some((collection, r));
                    }
                }
            }
            let tab = api.tabs.get_mut(id).expect("the tab");
            tab.kept = tab.request.clone();
            tab.title()
        };
        let _ = host.open_tab(id, title);
        self.draw_tab(host, id);
        self.draw_panel(host);
        self.keep_tabs();
    }

    /// Sends the request of a tab; its answer comes back on its own. An
    /// address in `ws://` opens a connection instead.
    fn send(&self, host: &Host, id: &str) {
        // An address in `ws://` (once the variables are in) is a connection.
        let is_socket = {
            let api = self.api();
            api.tabs.get(id).is_some_and(|t| {
                let job = api.job_for(&t.request, t.origin);
                socket::is_socket(&job.request.resolve(&job.vars).url)
            })
        };
        if is_socket {
            return self.connect_socket(host, id);
        }
        let (job, token) = {
            let mut api = self.api();
            let Some(tab) = api.tabs.get(id) else {
                return;
            };
            if tab.sending {
                return;
            }
            let (request, origin) = (tab.request.clone(), tab.origin);
            let job = api.job_for(&request, origin);
            let Some(tab) = api.tabs.get_mut(id) else {
                return;
            };
            tab.token += 1;
            tab.sending = true;
            tab.error = None;
            tab.notice = None;
            tab.stream = None;
            (job, tab.token)
        };
        self.draw_tab(host, id);
        let (shared, host, id) = (self.shared.clone(), host.clone(), id.to_string());
        // What a stream tells is drawn at most a few times a second.
        let live: http::OnLive = {
            let (shared, host, id) = (shared.clone(), host.clone(), id.clone());
            std::sync::Arc::new(move |event| {
                let mut api = lock(&shared);
                let Some(tab) = api.tabs.get_mut(&id) else {
                    return;
                };
                if tab.token != token || !tab.sending {
                    return;
                }
                let stream = tab.stream.get_or_insert_with(Default::default);
                match event {
                    http::Live::Head {
                        status,
                        reason,
                        headers,
                    } => {
                        stream.status = status;
                        stream.reason = reason;
                        stream.headers = headers;
                    }
                    http::Live::Chunk(bytes) => stream.body.extend(bytes),
                }
                let now = std::time::Instant::now();
                let due = stream
                    .drawn
                    .is_none_or(|t| now.duration_since(t) > std::time::Duration::from_millis(150));
                if due {
                    stream.drawn = Some(now);
                    if let Some(tab) = api.tabs.get(&id) {
                        host.render(&id, ui::tab(&api, tab));
                    }
                }
            })
        };
        let task = self.runtime.spawn({
            let (shared, host, id) = (shared.clone(), host.clone(), id.clone());
            async move {
                let result = match pipeline::send(job, Some(live)).await {
                    Ok((response, sent)) => {
                        tokio::task::spawn_blocking(move || state::process(response, &sent))
                            .await
                            .map_err(|e| e.to_string())
                    }
                    Err(e) => Err(e),
                };
                let mut api = lock(&shared);
                let Some(tab) = api.tabs.get_mut(&id) else {
                    return;
                };
                if tab.token != token || !tab.sending {
                    return;
                }
                tab.sending = false;
                tab.abort = None;
                tab.stream = None;
                let request = tab.request.clone();
                let mut kept = Vec::new();
                let entry = match result {
                    Ok(mut done) => {
                        let entry = HistoryEntry {
                            time: state::now(),
                            request,
                            status: Some(done.response.status),
                            ms: done.response.ms,
                            error: None,
                        };
                        kept = std::mem::take(&mut done.kept);
                        // The answer before this one, to compare with.
                        tab.previous = tab.response.as_ref().map(|r| state::Snapshot {
                            status: r.response.status,
                            body: r.text(),
                        });
                        tab.response = Some(ResponseView::new(done));
                        tab.resp_section = RespSection::Body;
                        entry
                    }
                    Err(error) => {
                        tab.response = None;
                        tab.error = Some(error.clone());
                        HistoryEntry {
                            time: state::now(),
                            request,
                            status: None,
                            ms: 0,
                            error: Some(error),
                        }
                    }
                };
                // The values asked for go to the environment that is on.
                let (mut notes, mut names) = (Vec::new(), Vec::new());
                for (name, found) in kept {
                    match found {
                        Ok(value) => {
                            if api.set_variable(&name, &value) {
                                names.push(name);
                            } else {
                                notes.push(
                                    t!("api.value_not_kept", name = name.as_str()).to_string(),
                                );
                            }
                        }
                        Err(e) => notes.push(format!("{name}: {e}")),
                    }
                }
                if !names.is_empty() {
                    api.save_environments();
                    notes.insert(
                        0,
                        t!("api.kept", names = names.join(", ").as_str()).to_string(),
                    );
                }
                if !notes.is_empty() {
                    if let Some(tab) = api.tabs.get_mut(&id) {
                        tab.notice = Some(notes.join(" · "));
                    }
                }
                api.remember(entry);
                if let Some(tab) = api.tabs.get(&id) {
                    host.render(&id, ui::tab(&api, tab));
                }
                host.render(PANEL, ui::panel(&api));
            }
        });
        if let Some(tab) = self.api().tabs.get_mut(&id) {
            tab.abort = Some(task.abort_handle());
        }
    }

    /// Stops the sending of a tab (a stream, a slow answer).
    fn cancel(&self, host: &Host, id: &str) {
        {
            let mut api = self.api();
            let Some(tab) = api.tabs.get_mut(id) else {
                return;
            };
            if !tab.sending {
                return;
            }
            if let Some(handle) = tab.abort.take() {
                handle.abort();
            }
            tab.token += 1;
            tab.sending = false;
            // A stream stopped keeps what it said, as the answer.
            if let Some(stream) = tab.stream.take() {
                let response = stream.response();
                tab.previous = tab.response.as_ref().map(|r| state::Snapshot {
                    status: r.response.status,
                    body: r.text(),
                });
                tab.response = Some(ResponseView::new(state::process_plain(response)));
                tab.resp_section = RespSection::Body;
            }
        }
        self.draw_tab(host, id);
    }

    /// Opens a WebSocket connection for the tab.
    fn connect_socket(&self, host: &Host, id: &str) {
        let (job, token) = {
            let mut api = self.api();
            let Some(tab) = api.tabs.get(id) else {
                return;
            };
            if tab.sending
                || tab
                    .socket
                    .as_ref()
                    .is_some_and(|s| s.status() == socket::Status::Open)
            {
                return;
            }
            let (request, origin) = (tab.request.clone(), tab.origin);
            let job = api.job_for(&request, origin);
            let Some(tab) = api.tabs.get_mut(id) else {
                return;
            };
            tab.token += 1;
            tab.sending = true;
            tab.error = None;
            tab.socket = None;
            (job, tab.token)
        };
        self.draw_tab(host, id);
        let (shared, host, id) = (self.shared.clone(), host.clone(), id.to_string());
        self.runtime.spawn(async move {
            let opened = async {
                let mut request = job.request.clone();
                let mut vars = job.vars.clone();
                let own = request.pre_script.clone();
                let scripts: Vec<&str> = job
                    .pre
                    .iter()
                    .map(String::as_str)
                    .chain(std::iter::once(own.as_str()))
                    .collect();
                api::script::run_pre(&scripts, &mut request, &mut vars)?;
                let resolved = request.resolve(&vars);
                if let Some(e) = resolved.errors.first() {
                    return Err(e.clone());
                }
                let redraw = {
                    let (shared, host, id) = (shared.clone(), host.clone(), id.clone());
                    move || {
                        let api = lock(&shared);
                        if let Some(tab) = api.tabs.get(&id) {
                            host.render(&id, ui::tab(&api, tab));
                        }
                    }
                };
                socket::connect(&resolved, redraw).await
            }
            .await;
            let mut api = lock(&shared);
            let Some(tab) = api.tabs.get_mut(&id) else {
                return;
            };
            if tab.token != token {
                return;
            }
            tab.sending = false;
            match opened {
                Ok(session) => tab.socket = Some(session),
                Err(e) => tab.error = Some(e),
            }
            if let Some(tab) = api.tabs.get(&id) {
                host.render(&id, ui::tab(&api, tab));
            }
        });
    }

    /// Runs the requests of a collection, a folder or one request, in order,
    /// and reports.
    fn run_steps(
        &self,
        host: &Host,
        collection: u64,
        target: Option<u64>,
        options: runner::Options,
    ) {
        let (steps, name, vars) = {
            let mut api = self.api();
            let Some(col) = api.collection(collection) else {
                return;
            };
            if api.running.is_some() {
                return;
            }
            let steps = col.steps(target);
            if steps.is_empty() {
                return;
            }
            let name = col.name.clone();
            api.running = Some(name.clone());
            let steps: Vec<runner::Step> = steps
                .into_iter()
                .map(|(path, request)| {
                    let job = api.job_for(&request, Some((collection, request.id)));
                    runner::Step {
                        name: request.title(),
                        path,
                        job,
                    }
                })
                .collect();
            (steps, name, api.variables())
        };
        host.notify(t!("api.running", name = name.as_str(), n = steps.len()).to_string());
        self.draw_panel(host);
        let (shared, host) = (self.shared.clone(), host.clone());
        let task = self.runtime.spawn(async move {
            let report = runner::run(steps, vars, &options).await;
            let mut api = lock(&shared);
            api.running = None;
            api.run_handle = None;
            let mut changed = false;
            for (variable, value) in &report.kept {
                changed |= api.set_variable(variable, value);
            }
            if changed {
                api.save_environments();
            }
            api.last_run = Some((name, report));
            api.dialog = Some(Dialog::RunResults(String::new()));
            drop(api);
            draw_panel_of(&host, &shared);
        });
        self.api().run_handle = Some(task.abort_handle());
    }

    /// Gets a token for the sign-in of a tab (OAuth 2.0), opening the browser
    /// when the flow asks the user.
    fn oauth_get(&self, host: &Host, id: &str) {
        let auth = {
            let api = self.api();
            let Some(tab) = api.tabs.get(id) else {
                return;
            };
            let job = api.job_for(&tab.request, tab.origin);
            job.request.auth.substituted(&job.vars)
        };
        self.oauth_run(host, auth, Some(id.to_string()));
    }

    fn oauth_run(&self, host: &Host, auth: model::Auth, tab: Option<String>) {
        host.notify(t!("api.oauth_waiting").to_string());
        let (shared, host) = (self.shared.clone(), host.clone());
        self.runtime.spawn(async move {
            let opener = host.clone();
            let result = match auth.oauth_flow {
                model::OAuthFlow::AuthorizationCode => {
                    api::auth::authorize(&auth, move |url| opener.open_url(url)).await
                }
                _ => api::auth::access_token(&auth).await.map(|_| ()),
            };
            match result {
                Ok(()) => host.notify(t!("api.oauth_done").to_string()),
                Err(e) => host.error(e),
            }
            let api = lock(&shared);
            match tab {
                Some(id) => {
                    if let Some(tab) = api.tabs.get(&id) {
                        host.render(&id, ui::tab(&api, tab));
                    }
                }
                None => host.render(PANEL, ui::panel(&api)),
            }
        });
    }

    /// Asks the server of a GraphQL request for its schema.
    fn graphql_schema(&self, host: &Host, id: &str) {
        let job = {
            let api = self.api();
            let Some(tab) = api.tabs.get(id) else {
                return;
            };
            let mut job = api.job_for(&tab.request, tab.origin);
            job.request = api::graphql::introspection_request(&job.request);
            job
        };
        let (shared, host, id) = (self.shared.clone(), host.clone(), id.to_string());
        self.runtime.spawn(async move {
            let found = match pipeline::send(job, None).await {
                Ok((response, _)) => serde_json::from_slice::<serde_json::Value>(&response.body)
                    .map(|v| api::graphql::entries(&v))
                    .map_err(|e| e.to_string()),
                Err(e) => Err(e),
            };
            let mut api = lock(&shared);
            if let Some(tab) = api.tabs.get_mut(&id) {
                match found {
                    Ok(entries) if !entries.is_empty() => tab.schema = entries,
                    Ok(_) => tab.error = Some(t!("api.graphql_no_schema").to_string()),
                    Err(e) => tab.error = Some(e),
                }
            }
            if let Some(tab) = api.tabs.get(&id) {
                host.render(&id, ui::tab(&api, tab));
            }
        });
    }

    /// Starts or stops the server that answers with the examples of a
    /// collection.
    fn mock_toggle(&self, host: &Host, collection: u64) {
        if self.api().mocks.remove(&collection).is_some() {
            host.notify(t!("api.mock_stopped").to_string());
            return;
        }
        let routes = match self.api().collection(collection) {
            Some(c) => api::mock::routes_of(c),
            None => return,
        };
        if routes.is_empty() {
            host.error(t!("api.mock_no_routes").to_string());
            return;
        }
        match self.runtime.block_on(api::mock::start(routes, 0)) {
            Ok(mock) => {
                let (port, n) = (mock.port, mock.routes);
                self.api().mocks.insert(collection, mock);
                let url = format!("http://127.0.0.1:{port}");
                host.copy(url.clone());
                host.notify(t!("api.mock_started", url = url.as_str(), n = n).to_string());
            }
            Err(e) => host.error(e),
        }
    }

    /// Brings a collection made from an OpenAPI description up to date.
    fn resync(&self, host: &Host, collection: u64) {
        let source = self
            .api()
            .collection(collection)
            .map(|c| c.source.clone())
            .unwrap_or_default();
        let path = if !source.is_empty() && std::path::Path::new(&source).is_file() {
            std::path::PathBuf::from(source)
        } else {
            match host.pick_file(t!("api.resync"), &["json", "yaml", "yml"]) {
                Ok(Some(p)) => p,
                _ => return,
            }
        };
        let imported = std::fs::read_to_string(&path)
            .map_err(|e| format!("{}: {e}", path.display()))
            .and_then(|text| {
                openapi::import_if_openapi(&text)
                    .unwrap_or_else(|| Err(t!("api.err_not_openapi").to_string()))
            });
        let mut api = self.api();
        let lines = match imported {
            Ok(imported) => {
                let mut next = api.next_id;
                let report = match api.collection_mut(collection) {
                    Some(col) => {
                        col.source = path.to_string_lossy().into_owned();
                        api::sync::sync(col, imported, &mut next)
                    }
                    None => return,
                };
                api.next_id = next;
                api.save_collection(collection);
                let mut lines = Vec::new();
                for (label, list) in [
                    (t!("api.resync_added"), &report.added),
                    (t!("api.resync_updated"), &report.updated),
                    (t!("api.resync_kept"), &report.kept),
                    (t!("api.resync_gone"), &report.gone),
                ] {
                    if !list.is_empty() {
                        lines.push(format!("{label} ({}):", list.len()));
                        lines.extend(list.iter().map(|n| format!("   {n}")));
                    }
                }
                if lines.is_empty() {
                    lines.push(t!("api.resync_nothing").to_string());
                }
                lines
            }
            Err(e) => vec![e],
        };
        api.dialog = Some(Dialog::Report(t!("api.resync").to_string(), lines));
    }

    /// A file of Postman or OpenAPI, picked by the user.
    fn import(&self, host: &Host) {
        let Ok(Some(path)) =
            host.pick_file(t!("api.import"), &["json", "yaml", "yml", "har", "bru"])
        else {
            return;
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                self.api().dialog = Some(Dialog::Report(
                    t!("api.import_report").to_string(),
                    vec![format!("{}: {e}", path.display())],
                ));
                return;
            }
        };
        let mut api = self.api();
        if postman::is_environment(&text) {
            match postman::import_environment(&text) {
                Ok(mut env) => {
                    env.id = api.new_id();
                    let name = env.name.clone();
                    api.editing_env = Some(env.id);
                    api.environments.push(env);
                    api.save_environments();
                    host.notify(t!("api.imported_env", name = name.as_str()).to_string());
                }
                Err(e) => {
                    api.dialog = Some(Dialog::Report(t!("api.import_report").to_string(), vec![e]))
                }
            }
            return;
        }
        let from_openapi = openapi::import_if_openapi(&text);
        let is_openapi = from_openapi.is_some();
        let read = match from_openapi {
            Some(read) => read,
            None if api::har::is_har(&text) => api::har::import(&text),
            None if api::insomnia::is_insomnia(&text) => api::insomnia::import(&text),
            None if path.extension().is_some_and(|e| e == "bru") => api::bruno::import_file(&text),
            None => postman::import_collection(&text),
        };
        self.add_imported(
            &mut api,
            host,
            read,
            is_openapi.then(|| path.to_string_lossy().into_owned()),
        );
    }

    /// A folder of Bruno, picked by the user.
    fn import_bruno(&self, host: &Host) {
        let Ok(Some(path)) = host.pick_folder(t!("api.import_bruno")) else {
            return;
        };
        let read = api::bruno::import_dir(&path);
        let mut api = self.api();
        self.add_imported(&mut api, host, read, None);
    }

    /// What an import found goes in the collections (and the environments).
    fn add_imported(
        &self,
        api: &mut MutexGuard<'_, Api>,
        host: &Host,
        read: Result<postman::Imported, String>,
        source: Option<String>,
    ) {
        match read {
            Ok(imported) => {
                let mut collection = imported.collection;
                if let Some(source) = source {
                    collection.source = source;
                }
                collection.id = api.new_id();
                let mut next = api.next_id;
                collection.number(&mut next);
                api.next_id = next;
                let (id, name, count) =
                    (collection.id, collection.name.clone(), collection.count());
                api.collections.push(collection);
                api.save_collection(id);
                api.open.insert(id);
                let mut lines =
                    vec![t!("api.imported", name = name.as_str(), n = count).to_string()];
                if !imported.variables.is_empty() {
                    let env = Environment {
                        id: api.new_id(),
                        name: name.clone(),
                        vars: imported.variables,
                    };
                    lines.push(t!("api.imported_vars", name = name.as_str()).to_string());
                    // With none on, the variables of the file would stay empty.
                    if api.active_env.is_none() {
                        api.active_env = Some(env.id);
                    }
                    api.environments.push(env);
                    api.save_environments();
                }
                for mut env in imported.environments {
                    env.id = api.new_id();
                    lines.push(t!("api.imported_vars", name = env.name.as_str()).to_string());
                    api.environments.push(env);
                    api.save_environments();
                }
                lines.extend(imported.warnings);
                if lines.len() > 1 {
                    api.dialog = Some(Dialog::Report(t!("api.import_report").to_string(), lines));
                } else {
                    host.notify(lines.remove(0));
                }
            }
            Err(e) => {
                api.dialog = Some(Dialog::Report(t!("api.import_report").to_string(), vec![e]))
            }
        }
    }

    fn export(&self, host: &Host, name: String, text: String) {
        match host.save_file(name, text) {
            Ok(true) => host.notify(
                t!("api.exported", path = "")
                    .to_string()
                    .trim_end_matches(' ')
                    .to_string(),
            ),
            Ok(false) => {}
            Err(e) => host.error(e.message),
        }
    }

    /// The OK of the window over the panel.
    fn dialog_ok(&self, host: &Host) {
        let mut api = self.api();
        let Some(dialog) = api.dialog.clone() else {
            return;
        };
        match dialog {
            Dialog::Name { what, text } => {
                let name = text.trim().to_string();
                if name.is_empty() {
                    return;
                }
                api.dialog = None;
                match what {
                    NameFor::NewCollection => {
                        let id = api.new_id();
                        api.collections.push(Collection {
                            id,
                            name,
                            items: Vec::new(),
                            ..Collection::default()
                        });
                        api.open.insert(id);
                        api.save_collection(id);
                    }
                    NameFor::NewFolder(c, parent) => {
                        let id = api.new_id();
                        if let Some(list) =
                            api.collection_mut(c).and_then(|col| col.items_of(parent))
                        {
                            list.push(Item::Folder(Folder {
                                id,
                                name,
                                items: Vec::new(),
                                ..Folder::default()
                            }));
                            api.open.insert(c);
                            api.open.insert(id);
                            api.save_collection(c);
                        }
                    }
                    NameFor::Rename(c, id) => {
                        if id == 0 {
                            if let Some(col) = api.collection_mut(c) {
                                col.name = name;
                            }
                        } else if let Some(col) = api.collection_mut(c) {
                            col.rename(id, &name);
                        }
                        api.save_collection(c);
                        // A tab of that request takes the new name.
                        let new = api
                            .collection(c)
                            .and_then(|col| col.request(id))
                            .map(|r| r.name.clone());
                        let mut renamed = Vec::new();
                        if let Some(new) = new {
                            for (tab_id, tab) in api.tabs.iter_mut() {
                                if tab.origin == Some((c, id)) {
                                    tab.request.name = new.clone();
                                    tab.kept.name = new.clone();
                                    renamed.push((tab_id.clone(), tab.title()));
                                }
                            }
                        }
                        drop(api);
                        for (tab_id, title) in renamed {
                            let _ = host.open_tab(&tab_id, title);
                            self.draw_tab(host, &tab_id);
                        }
                    }
                    NameFor::NewEnvironment => {
                        let id = api.new_id();
                        api.environments.push(Environment {
                            id,
                            name,
                            vars: Vec::new(),
                        });
                        api.editing_env = Some(id);
                        api.save_environments();
                        api.dialog = Some(Dialog::Environments);
                    }
                }
            }
            Dialog::Delete(what) => {
                api.dialog = None;
                match what {
                    Removal::Item(c, 0) => {
                        api.collections.retain(|col| col.id != c);
                        // Its mock server goes with it.
                        api.mocks.remove(&c);
                        store::delete_collection(c);
                        api.picked = None;
                    }
                    Removal::Item(c, id) => {
                        if let Some(col) = api.collection_mut(c) {
                            col.remove(id);
                        }
                        api.save_collection(c);
                        api.picked = None;
                    }
                    Removal::Environment(id) => {
                        if let Some(env) = api.environment(id).cloned() {
                            store::forget_secrets(&env);
                        }
                        api.environments.retain(|e| e.id != id);
                        if api.active_env == Some(id) {
                            api.active_env = None;
                        }
                        if api.editing_env == Some(id) {
                            api.editing_env = api.environments.first().map(|e| e.id);
                        }
                        api.save_environments();
                        api.dialog = Some(Dialog::Environments);
                    }
                }
                api.release_orphans();
            }
            Dialog::Curl { .. } => match curl::parse(&api.curl) {
                Ok(request) => {
                    api.dialog = None;
                    drop(api);
                    self.open(host, request, None);
                }
                Err(error) => api.dialog = Some(Dialog::Curl { error: Some(error) }),
            },
            _ => api.dialog = None,
        }
    }

    /// The window is closed, whichever way; the environments are kept.
    fn dialog_close(&self) {
        let mut api = self.api();
        if matches!(api.dialog, Some(Dialog::Environments)) {
            api.save_environments();
        }
        api.dialog = None;
    }

    /// What was done in the panel.
    fn panel_event(&self, host: &Host, event: &UiEvent) {
        let text = || event.text().unwrap_or_default().to_string();
        let action = event.action.as_str();
        let (head, rest) = action.split_once(':').unwrap_or((action, ""));
        // An item of the context menu of a row: it acts on that row.
        if let Some(row) = event.menu_item().and_then(tree_row) {
            self.api().picked = Some(row);
        }
        match (head, rest) {
            ("side", _) => {
                // The tabs send the id of the tab; the older buttons had it in the action.
                let which = if rest.is_empty() {
                    text()
                } else {
                    rest.to_string()
                };
                match which.as_str() {
                    "collections" => self.api().side = Side::Collections,
                    "history" => self.api().side = Side::History,
                    _ => return,
                }
            }
            ("new_folder_top", _) => {
                // From the menu "+": in the collection or the folder picked, or the first collection.
                let mut api = self.api();
                let target = api
                    .picked
                    .or_else(|| api.collections.first().map(|c| (c.id, 0)));
                if let Some((c, id)) = target {
                    api.dialog = Some(Dialog::Name {
                        what: NameFor::NewFolder(c, id),
                        text: String::new(),
                    });
                }
            }
            ("filter", _) => self.api().filter = text(),
            ("new_request", _) => {
                self.open(host, self.new_request(), None);
                return;
            }
            ("new_collection", _) => {
                self.api().dialog = Some(Dialog::Name {
                    what: NameFor::NewCollection,
                    text: String::new(),
                })
            }
            ("import", _) => self.import(host),
            ("import_bruno", _) => self.import_bruno(host),
            ("import_curl", _) => {
                let mut api = self.api();
                api.curl.clear();
                api.dialog = Some(Dialog::Curl { error: None });
            }
            ("envs", _) => {
                let mut api = self.api();
                api.editing_env = api
                    .active_env
                    .or_else(|| api.environments.first().map(|e| e.id));
                api.dialog = Some(Dialog::Environments);
            }
            ("env", _) => {
                let mut api = self.api();
                let name = text();
                api.active_env = api
                    .environments
                    .iter()
                    .find(|e| e.name == name)
                    .map(|e| e.id);
                api.save_environments();
            }
            ("tree", _) => {
                let Some((item, kind)) = event.tree_item() else {
                    return;
                };
                let Some((c, id)) = tree_row(item) else {
                    return;
                };
                let folder_id = if id == 0 { c } else { id };
                if item.starts_with("r:") {
                    let request = self
                        .api()
                        .collection(c)
                        .and_then(|col| col.request(id))
                        .cloned();
                    self.api().picked = Some((c, id));
                    if let Some(request) = request {
                        if kind == ardoise_plugin::protocol::TreeAction::Click {
                            self.open(host, request, Some((c, id)));
                        }
                    }
                } else {
                    let mut api = self.api();
                    let toggles = kind == ardoise_plugin::protocol::TreeAction::Toggle
                        || api.picked == Some((c, id));
                    if toggles && !api.open.remove(&folder_id) {
                        api.open.insert(folder_id);
                    }
                    api.picked = Some((c, id));
                }
            }
            ("new_in", _) => {
                let Some((c, folder)) = self.api().picked else {
                    return;
                };
                let request = {
                    let mut api = self.api();
                    let id = api.new_id();
                    let mut request = Request::new(&t!("api.untitled"));
                    request.id = id;
                    // In a tree, a request takes what its folders give.
                    request.auth.kind = model::AuthKind::Inherit;
                    let Some(list) = api.collection_mut(c).and_then(|col| col.items_of(folder))
                    else {
                        return;
                    };
                    list.push(Item::Request(request.clone()));
                    api.open.insert(c);
                    if folder != 0 {
                        api.open.insert(folder);
                    }
                    api.save_collection(c);
                    (request, id)
                };
                self.open(host, request.0, Some((c, request.1)));
            }
            ("new_folder", _) => {
                let mut api = self.api();
                if let Some((c, id)) = api.picked {
                    api.dialog = Some(Dialog::Name {
                        what: NameFor::NewFolder(c, id),
                        text: String::new(),
                    });
                }
            }
            ("rename", _) => {
                let mut api = self.api();
                if let Some((c, id)) = api.picked {
                    let name = api.collection(c).and_then(|col| {
                        if id == 0 {
                            Some(col.name.clone())
                        } else {
                            state::folder_of(col, id)
                                .map(|f| f.name.clone())
                                .or_else(|| col.request(id).map(|r| r.title()))
                        }
                    });
                    if let Some(text) = name {
                        api.dialog = Some(Dialog::Name {
                            what: NameFor::Rename(c, id),
                            text,
                        });
                    }
                }
            }
            ("delete", _) => {
                let mut api = self.api();
                if let Some((c, id)) = api.picked {
                    api.dialog = Some(Dialog::Delete(Removal::Item(c, id)));
                }
            }
            ("open_picked", _) => {
                let picked = self.api().picked;
                if let Some((c, id)) = picked {
                    let request = self
                        .api()
                        .collection(c)
                        .and_then(|col| col.request(id))
                        .cloned();
                    if let Some(request) = request {
                        self.open(host, request, Some((c, id)));
                    }
                }
                return;
            }
            ("duplicate", _) => {
                let mut api = self.api();
                if let Some((c, id)) = api.picked {
                    let new_id = api.new_id();
                    let suffix = t!("api.copy_suffix").to_string();
                    if api
                        .collection_mut(c)
                        .and_then(|col| col.duplicate(id, new_id, &suffix))
                        .is_some()
                    {
                        api.save_collection(c);
                    }
                }
            }
            ("copy_curl_of", _) => {
                let api = self.api();
                if let Some((c, id)) = api.picked {
                    if let Some(request) = api.collection(c).and_then(|col| col.request(id)) {
                        let job = api.job_for(request, Some((c, id)));
                        host.copy(curl::export(&job.request.resolve(&job.vars)));
                        host.notify(t!("api.curl_copied").to_string());
                    }
                }
                return;
            }
            ("run", _) => {
                let picked = self.api().picked;
                if let Some((c, _)) = picked {
                    self.run_steps(host, c, None, runner::Options::default());
                }
            }
            ("cancel_run", _) => {
                {
                    let mut api = self.api();
                    api.running = None;
                    if let Some(handle) = api.run_handle.take() {
                        handle.abort();
                    }
                }
                host.notify(t!("api.run_stopped").to_string());
            }
            ("export", _) => {
                let mut api = self.api();
                if let Some((c, _)) = api.picked {
                    api.dialog = Some(Dialog::Export { collection: c });
                }
            }
            ("export_format", _) => {
                self.api().export_format = text();
                return;
            }
            ("export_go", _) => {
                let (picked, format) = {
                    let api = self.api();
                    (
                        api.picked,
                        if api.export_format.is_empty() {
                            ui::EXPORT_FORMATS[0].to_string()
                        } else {
                            api.export_format.clone()
                        },
                    )
                };
                let exported = picked.and_then(|(c, _)| {
                    let api = self.api();
                    let vars = api.variables();
                    api.collection(c).map(|col| match format.as_str() {
                        "OpenAPI" => (format!("{}.openapi.json", col.name), openapi::export(col)),
                        "HAR" => (format!("{}.har", col.name), api::har::export(col, &vars)),
                        _ => (
                            format!("{}.postman_collection.json", col.name),
                            postman::export_collection(col),
                        ),
                    })
                });
                self.api().dialog = None;
                if let Some((name, text)) = exported {
                    self.export(host, name, text);
                }
            }
            ("scope", _) => {
                let mut api = self.api();
                if let Some((c, id)) = api.picked {
                    api.dialog = Some(Dialog::Scope {
                        collection: c,
                        id,
                        section: state::ScopeSection::Variables,
                    });
                }
            }
            ("scope_sec", key) => {
                // A strip of tabs sends its id and the id of the tab picked.
                let key = if key.is_empty() {
                    text()
                } else {
                    key.to_string()
                };
                let key = key.as_str();
                let mut api = self.api();
                if let Some(Dialog::Scope { section, .. }) = api.dialog.as_mut() {
                    *section = match key {
                        "headers" => state::ScopeSection::Headers,
                        "auth" => state::ScopeSection::Auth,
                        "scripts" => state::ScopeSection::Scripts,
                        _ => state::ScopeSection::Variables,
                    };
                }
            }
            ("sadd" | "sdel" | "son" | "sk" | "sv", _) => {
                let (list, index) = rest.split_once(':').map_or((rest, ""), |(l, i)| (l, i));
                let i = index.parse::<usize>().ok();
                let checked = event.checked().unwrap_or(false);
                let mut api = self.api();
                let Some(Dialog::Scope { collection, id, .. }) = api.dialog.clone() else {
                    return;
                };
                let Some(scope) = api.collection_mut(collection).and_then(|c| c.scope_mut(id))
                else {
                    return;
                };
                let pairs = if list == "svars" {
                    &mut scope.vars
                } else {
                    &mut scope.headers
                };
                match head {
                    "sadd" => pairs.push(Pair::default()),
                    "sdel" => {
                        if let Some(i) = i.filter(|i| *i < pairs.len()) {
                            pairs.remove(i);
                        }
                    }
                    _ => {
                        let Some(p) = i.and_then(|i| pairs.get_mut(i)) else {
                            return;
                        };
                        match head {
                            "son" => p.enabled = checked,
                            "sk" => {
                                p.key = text();
                                api.save_collection(collection);
                                return;
                            }
                            _ => {
                                p.value = text();
                                api.save_collection(collection);
                                return;
                            }
                        }
                    }
                }
                api.save_collection(collection);
            }
            ("sau", field) => {
                let (text, checked) = (text(), event.checked().unwrap_or(false));
                let mut api = self.api();
                let Some(Dialog::Scope { collection, id, .. }) = api.dialog.clone() else {
                    return;
                };
                let Some(scope) = api.collection_mut(collection).and_then(|c| c.scope_mut(id))
                else {
                    return;
                };
                let redraw = set_auth_field(&mut scope.auth, field, text, checked);
                api.save_collection(collection);
                if !redraw {
                    return;
                }
            }
            ("spre" | "spost", _) => {
                let value = text()
                    .strip_suffix('\n')
                    .map(str::to_string)
                    .unwrap_or_else(text);
                let mut api = self.api();
                let Some(Dialog::Scope { collection, id, .. }) = api.dialog.clone() else {
                    return;
                };
                if let Some(scope) = api.collection_mut(collection).and_then(|c| c.scope_mut(id)) {
                    if head == "spre" {
                        scope.pre_script = value;
                    } else {
                        scope.post_script = value;
                    }
                }
                api.save_collection(collection);
                return;
            }
            ("soauth_get", _) => {
                let auth = {
                    let api = self.api();
                    match &api.dialog {
                        Some(Dialog::Scope { collection, id, .. }) => api
                            .collection(*collection)
                            .and_then(|c| c.scope(*id))
                            .map(|s| s.auth.substituted(&api.variables())),
                        _ => None,
                    }
                };
                if let Some(auth) = auth {
                    self.oauth_run(host, auth, None);
                }
                return;
            }
            ("soauth_forget", _) => {
                let api = self.api();
                if let Some(Dialog::Scope { collection, id, .. }) = &api.dialog {
                    if let Some(scope) = api.collection(*collection).and_then(|c| c.scope(*id)) {
                        api::auth::forget_token(&scope.auth.substituted(&api.variables()));
                    }
                }
            }
            ("run_setup", _) => {
                let mut api = self.api();
                if let Some((c, id)) = api.picked {
                    api.run_setup = state::RunSetup::default();
                    api.dialog = Some(Dialog::RunSetup {
                        collection: c,
                        target: id,
                    });
                }
            }
            ("run_request", _) => {
                let picked = self.api().picked;
                if let Some((c, id)) = picked {
                    self.run_steps(host, c, Some(id), runner::Options::default());
                }
                return;
            }
            ("run_data_pick", _) => {
                let Ok(Some(path)) = host.pick_file(t!("api.run_data_pick"), &["csv", "json"])
                else {
                    return;
                };
                let mut api = self.api();
                match std::fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|t| runner::parse_data(&t))
                {
                    Ok(rows) => {
                        api.run_setup.data_path = path.to_string_lossy().into_owned();
                        api.run_setup.rows = rows;
                        api.run_setup.error = None;
                    }
                    Err(e) => api.run_setup.error = Some(e),
                }
            }
            ("run_data_clear", _) => {
                let mut api = self.api();
                api.run_setup.data_path.clear();
                api.run_setup.rows.clear();
            }
            ("run_delay", _) => {
                let digits: String = text()
                    .chars()
                    .filter(char::is_ascii_digit)
                    .take(6)
                    .collect();
                self.api().run_setup.delay_ms = digits.parse().unwrap_or(0);
                return;
            }
            ("run_bail", _) => {
                self.api().run_setup.stop_on_failure = event.checked().unwrap_or(false)
            }
            ("run_go", _) => {
                let (target, options) = {
                    let mut api = self.api();
                    let target = match &api.dialog {
                        Some(Dialog::RunSetup { collection, target }) => {
                            Some((*collection, *target))
                        }
                        _ => None,
                    };
                    let options = runner::Options {
                        rows: api.run_setup.rows.clone(),
                        delay_ms: api.run_setup.delay_ms,
                        stop_on_failure: api.run_setup.stop_on_failure,
                    };
                    api.dialog = None;
                    (target, options)
                };
                if let Some((c, id)) = target {
                    let on = if id == 0 { None } else { Some(id) };
                    self.run_steps(host, c, on, options);
                }
                return;
            }
            ("run_junit" | "run_json", _) => {
                let exported = self.api().last_run.as_ref().map(|(name, report)| {
                    if head == "run_junit" {
                        (format!("{name}.junit.xml"), runner::junit(report, name))
                    } else {
                        (format!("{name}.run.json"), runner::json(report, name))
                    }
                });
                if let Some((name, text)) = exported {
                    self.export(host, name, text);
                }
                return;
            }
            ("mock_toggle", _) => {
                let picked = self.api().picked;
                if let Some((c, _)) = picked {
                    self.mock_toggle(host, c);
                }
            }
            ("resync", _) => {
                let picked = self.api().picked;
                if let Some((c, _)) = picked {
                    self.resync(host, c);
                }
            }
            ("cookies", _) => self.api().dialog = Some(Dialog::Cookies),
            ("cookie_del", i) => {
                if let Some(c) = i
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| http::cookie_rows().into_iter().nth(i))
                {
                    http::cookie_remove(&c.host, &c.name, &c.path);
                }
            }
            ("cookie_val", i) => {
                if let Some(mut c) = i
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| http::cookie_rows().into_iter().nth(i))
                {
                    c.value = text();
                    http::cookie_set(c);
                    http::persist_cookies();
                }
                return;
            }
            ("cookie_new_host", _) => {
                self.api().new_cookie.0 = text();
                return;
            }
            ("cookie_new_name", _) => {
                self.api().new_cookie.1 = text();
                return;
            }
            ("cookie_new_value", _) => {
                self.api().new_cookie.2 = text();
                return;
            }
            ("cookie_add", _) => {
                let mut api = self.api();
                let (host_name, name, value) = std::mem::take(&mut api.new_cookie);
                http::cookie_set(http::CookieRow {
                    host: host_name.trim().to_string(),
                    name: name.trim().to_string(),
                    value,
                    path: "/".into(),
                    secure: false,
                });
                http::persist_cookies();
            }
            ("cookies_clear", _) => {
                http::cookies_clear("");
                http::persist_cookies();
            }
            ("history", _) => {
                let at = text()
                    .strip_prefix("h:")
                    .and_then(|n| n.parse::<usize>().ok());
                let request = at.and_then(|i| self.api().history.get(i).map(|e| e.request.clone()));
                if let Some(mut request) = request {
                    request.id = 0;
                    self.open(host, request, None);
                }
                return;
            }
            ("clear_history", _) => {
                let mut api = self.api();
                api.history.clear();
                store::save_history(&api.history);
            }
            ("dialog_text", _) => {
                if let Some(Dialog::Name { text: value, .. }) = self.api().dialog.as_mut() {
                    *value = text();
                }
                return;
            }
            ("curl", _) => {
                let mut api = self.api();
                api.curl = text();
                if let Some(Dialog::Curl { error }) = api.dialog.as_mut() {
                    *error = None;
                }
                return;
            }
            ("dialog_ok", _) => self.dialog_ok(host),
            ("dialog_cancel", _) => self.dialog_close(),
            // The environments.
            ("edit_env", _) => {
                let mut api = self.api();
                let name = text();
                api.editing_env = api
                    .environments
                    .iter()
                    .find(|e| e.name == name)
                    .map(|e| e.id);
            }
            ("env_new", _) => {
                self.api().dialog = Some(Dialog::Name {
                    what: NameFor::NewEnvironment,
                    text: String::new(),
                })
            }
            ("env_name", _) => {
                let mut api = self.api();
                if let Some(env) = api.editing_env.and_then(|id| api.environment_mut(id)) {
                    env.name = text();
                }
                return;
            }
            ("env_dup", _) => {
                let mut api = self.api();
                if let Some(mut copy) = api.editing_env.and_then(|id| api.environment(id)).cloned()
                {
                    copy.id = api.new_id();
                    copy.name = format!("{} {}", copy.name, t!("api.copy_suffix"));
                    api.editing_env = Some(copy.id);
                    api.environments.push(copy);
                    api.save_environments();
                }
            }
            ("env_del", _) => {
                let mut api = self.api();
                if let Some(id) = api.editing_env {
                    api.dialog = Some(Dialog::Delete(Removal::Environment(id)));
                }
            }
            ("env_export", _) => {
                let exported = {
                    let api = self.api();
                    api.editing_env
                        .and_then(|id| api.environment(id))
                        .map(|env| {
                            (
                                format!("{}.postman_environment.json", env.name),
                                postman::export_environment(env, false),
                            )
                        })
                };
                if let Some((name, text)) = exported {
                    self.export(host, name, text);
                }
            }
            ("var_add", _) => {
                let mut api = self.api();
                if let Some(env) = api.editing_env.and_then(|id| api.environment_mut(id)) {
                    env.vars.push(Variable::default());
                }
            }
            (field @ ("var_key" | "var_value" | "var_on" | "var_secret" | "var_del"), i) => {
                let Ok(i) = i.parse::<usize>() else {
                    return;
                };
                let mut api = self.api();
                let Some(env_id) = api.editing_env else {
                    return;
                };
                let Some(env) = api.environment_mut(env_id) else {
                    return;
                };
                match field {
                    "var_del" => {
                        if i < env.vars.len() {
                            let v = env.vars.remove(i);
                            if v.secret {
                                store::forget_secret(env_id, &v.key);
                            }
                        }
                    }
                    _ => {
                        let Some(v) = env.vars.get_mut(i) else {
                            return;
                        };
                        match field {
                            "var_key" => {
                                if v.secret {
                                    store::forget_secret(env_id, &v.key);
                                }
                                v.key = text();
                                return;
                            }
                            "var_value" => {
                                v.value = text();
                                return;
                            }
                            "var_on" => v.enabled = event.checked().unwrap_or(false),
                            _ => {
                                let on = event.checked().unwrap_or(false);
                                if v.secret && !on {
                                    store::forget_secret(env_id, &v.key);
                                }
                                v.secret = on;
                            }
                        }
                    }
                }
            }
            _ => return,
        }
        self.draw_panel(host);
    }

    /// What was done in a tab of a request.
    fn tab_event(&self, host: &Host, id: &str, event: &UiEvent) {
        let text = event.text().unwrap_or_default().to_string();
        let checked = event.checked().unwrap_or(false);
        let action = event.action.as_str();
        let mut parts = action.splitn(3, ':');
        let (head, a, b) = (
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
        );
        let index = |s: &str| s.parse::<usize>().ok();
        // Typing in a field: the tab is not drawn again at each key.
        let mut redraw = true;
        match head {
            "send" => return self.send(host, id),
            "save" => return self.save(host, id),
            "cancel" => return self.cancel(host, id),
            "oauth_get" => return self.oauth_get(host, id),
            "oauth_forget" => {
                let api = self.api();
                if let Some(tab) = api.tabs.get(id) {
                    let job = api.job_for(&tab.request, tab.origin);
                    api::auth::forget_token(&job.request.auth.substituted(&job.vars));
                }
            }
            "gql_schema" => return self.graphql_schema(host, id),
            "copy_code" => {
                let api = self.api();
                if let Some(tab) = api.tabs.get(id) {
                    let job = api.job_for(&tab.request, tab.origin);
                    let language = tab
                        .code_language
                        .clone()
                        .unwrap_or_else(|| codegen::LANGUAGES[0].to_string());
                    host.copy(codegen::generate(
                        &language,
                        &job.request.resolve(&job.vars),
                    ));
                    host.notify(t!("api.code_copied").to_string());
                }
                return;
            }
            "ws_message" => {
                if let Some(tab) = self.api().tabs.get_mut(id) {
                    tab.message = text;
                }
                return;
            }
            "ws_send" => {
                let sent = {
                    let mut api = self.api();
                    api.tabs.get_mut(id).and_then(|tab| {
                        let message = std::mem::take(&mut tab.message);
                        let session = tab.socket.as_ref()?;
                        (!message.is_empty()).then(|| session.send(message))
                    })
                };
                if sent == Some(false) {
                    host.error(t!("api.ws_gone").to_string());
                }
                self.draw_tab(host, id);
                return;
            }
            "ws_close" => {
                if let Some(session) = self.api().tabs.get(id).and_then(|t| t.socket.as_ref()) {
                    session.close();
                }
                return;
            }
            "ws_clear" => {
                if let Some(tab) = self.api().tabs.get_mut(id) {
                    tab.socket = None;
                }
            }
            "example_save" => {
                let mut api = self.api();
                if let Some(tab) = api.tabs.get_mut(id) {
                    if let Some(view) = &tab.response {
                        let r = &view.response;
                        let name = format!("{} {}", r.status, r.reason).trim().to_string();
                        let example = model::Example {
                            name: name.clone(),
                            status: r.status,
                            headers: r
                                .headers
                                .iter()
                                .filter(|(k, _)| {
                                    !matches!(
                                        k.to_ascii_lowercase().as_str(),
                                        "content-length"
                                            | "content-encoding"
                                            | "transfer-encoding"
                                            | "connection"
                                            | "set-cookie"
                                    )
                                })
                                .cloned()
                                .collect(),
                            body: view.text(),
                            time: state::now(),
                        };
                        // The same name is replaced, not kept twice.
                        tab.request.examples.retain(|e| e.name != name);
                        tab.request.examples.push(example);
                        tab.resp_section = RespSection::Examples;
                    }
                }
            }
            "resp_search_next" => {
                // From the cursor of the body (after the match selected).
                let at = host.editor_state(id, "resp").ok();
                let mut api = self.api();
                if let Some(view) = api.tabs.get_mut(id).and_then(|t| t.response.as_mut()) {
                    view.search = text;
                    let from = match at {
                        Some(s) => {
                            crate::state::offset_of(&view.shown, s.cursor.line, s.cursor.column)
                        }
                        None => view.found.map_or(0, |(_, end)| end),
                    };
                    view.found = crate::state::find_next(&view.shown, &view.search, from);
                }
            }
            "copy_curl" => {
                let api = self.api();
                if let Some(tab) = api.tabs.get(id) {
                    let job = api.job_for(&tab.request, tab.origin);
                    host.copy(curl::export(&job.request.resolve(&job.vars)));
                    host.notify(t!("api.curl_copied").to_string());
                }
                return;
            }
            "hdr_filter" => {
                if let Some(tab) = self.api().tabs.get_mut(id) {
                    tab.hdr_filter = text.clone();
                    tab.hdr_sel = None;
                }
            }
            "resp_headers" | "resp_cookies" => {
                // The cells of a table of pairs: picked, or copied with Ctrl+C.
                let mut api = self.api();
                let Some(tab) = api.tabs.get_mut(id) else {
                    return;
                };
                match ardoise_plugin::ui::GridEvent::from_event(event) {
                    Some(ardoise_plugin::ui::GridEvent::Select { anchor, cursor }) => {
                        tab.hdr_sel = Some(ardoise_plugin::ui::GridSelection { anchor, cursor });
                    }
                    Some(ardoise_plugin::ui::GridEvent::Copy) => {
                        let shown = if head == "resp_cookies" {
                            tab.response.as_ref().map(|v| {
                                v.response
                                    .cookies
                                    .iter()
                                    .map(|c| (c.name.clone(), c.value.clone()))
                                    .collect::<Vec<_>>()
                            })
                        } else {
                            Some(ui::visible_headers(&ui::headers_of(tab), &tab.hdr_filter))
                        };
                        if let (Some(shown), Some(sel)) = (shown, tab.hdr_sel) {
                            let (row, col) = sel.cursor;
                            if let Some((k, v)) = shown.get(row) {
                                host.copy(if col == 0 { k.clone() } else { v.clone() });
                            }
                        }
                        return;
                    }
                    _ => return,
                }
            }
            "hdr_copy_value" | "hdr_copy_name" | "hdr_copy_pair" | "hdr_copy_all" => {
                let api = self.api();
                if let Some(tab) = api.tabs.get(id) {
                    let all = ui::headers_of(tab);
                    let shown = ui::visible_headers(&all, &tab.hdr_filter);
                    let row = event
                        .value
                        .as_ref()
                        .and_then(|v| v.get("row"))
                        .and_then(|r| r.as_u64())
                        .map(|r| r as usize);
                    let pair = row.and_then(|r| shown.get(r));
                    let copied = match (head, pair) {
                        ("hdr_copy_value", Some((_, v))) => Some(v.clone()),
                        ("hdr_copy_name", Some((k, _))) => Some(k.clone()),
                        ("hdr_copy_pair", Some((k, v))) => Some(format!("{k}: {v}")),
                        ("hdr_copy_all", _) => Some(
                            all.iter()
                                .map(|(k, v)| format!("{k}: {v}"))
                                .collect::<Vec<_>>()
                                .join("\n"),
                        ),
                        _ => None,
                    };
                    if let Some(text) = copied {
                        host.copy(text);
                    }
                }
                return;
            }
            "copy_body" => {
                let api = self.api();
                if let Some(view) = api.tabs.get(id).and_then(|t| t.response.as_ref()) {
                    let text = match (&view.pretty, view.show_pretty) {
                        (Some(pretty), true) => pretty.clone(),
                        _ => view.response.text(),
                    };
                    host.copy(text);
                }
                return;
            }
            "save_body" => {
                let saved = {
                    let api = self.api();
                    api.tabs
                        .get(id)
                        .and_then(|t| t.response.as_ref())
                        .map(|view| {
                            let ext = match view.kind {
                                http::Kind::Json => "json",
                                http::Kind::Xml => "xml",
                                http::Kind::Html => "html",
                                http::Kind::Text => "txt",
                                http::Kind::Binary => "bin",
                            };
                            (
                                format!("response.{ext}"),
                                view.response.body.clone(),
                                view.response.truncated,
                            )
                        })
                };
                if let Some((name, bytes, cut)) = saved {
                    match host.save_bytes(name, bytes) {
                        Ok(true) if cut => host.notify(
                            t!("api.truncated", size = ui::size(http::MAX_BODY)).to_string(),
                        ),
                        Ok(_) => {}
                        Err(e) => host.error(e.message),
                    }
                }
                return;
            }
            "body_file" => {
                if let Ok(Some(path)) = host.pick_file(t!("api.choose_file"), &[]) {
                    if let Some(tab) = self.api().tabs.get_mut(id) {
                        tab.request.body.file = path.to_string_lossy().into_owned();
                    }
                }
            }
            _ => {
                let mut api = self.api();
                let Some(tab) = api.tabs.get_mut(id) else {
                    return;
                };
                let r = &mut tab.request;
                match head {
                    "name" => {
                        r.name = text;
                        redraw = false;
                    }
                    "url" => {
                        r.url = text;
                        redraw = false;
                    }
                    "method" => {
                        if let Some(m) = Method::ALL.iter().find(|m| m.as_str() == text) {
                            r.method = *m;
                        }
                    }
                    "au" => {
                        redraw = set_auth_field(&mut r.auth, a, text, checked);
                    }
                    "pre_script" => {
                        r.pre_script = text.strip_suffix('\n').unwrap_or(&text).to_string();
                        redraw = false;
                    }
                    "post_script" => {
                        r.post_script = text.strip_suffix('\n').unwrap_or(&text).to_string();
                        redraw = false;
                    }
                    "gql_vars" => {
                        r.body.variables = text.strip_suffix('\n').unwrap_or(&text).to_string();
                        redraw = false;
                    }
                    "gql_fields" => {
                        // A field of the schema goes in the query.
                        let at = text.parse::<usize>().ok();
                        if let Some(entry) = at.and_then(|i| tab.schema.get(i)) {
                            if !r.body.text.is_empty() && !r.body.text.ends_with('\n') {
                                r.body.text.push('\n');
                            }
                            r.body.text.push_str(&entry.snippet);
                        }
                    }
                    "code_language" => tab.code_language = Some(text),
                    "diff_with" => tab.compare = Some(text),
                    "example_diff" => {
                        if let Some(e) = index(a).and_then(|i| r.examples.get(i)) {
                            tab.compare = Some(e.name.clone());
                            tab.resp_section = RespSection::Diff;
                        }
                    }
                    "example_del" => {
                        if let Some(i) = index(a).filter(|i| *i < r.examples.len()) {
                            r.examples.remove(i);
                        }
                    }
                    "save_target" => {
                        let target = api
                            .collections
                            .iter()
                            .find(|c| c.name == text)
                            .map(|c| c.id);
                        if let Some(tab) = api.tabs.get_mut(id) {
                            tab.save_target = target;
                        }
                    }
                    "sec" => {
                        // A strip of tabs sends its id and the id of the tab picked.
                        let a = if a.is_empty() { text.as_str() } else { a };
                        tab.section = match a {
                            "headers" => ReqSection::Headers,
                            "body" => ReqSection::Body,
                            "auth" => ReqSection::Auth,
                            "settings" => ReqSection::Settings,
                            "tests" => ReqSection::Tests,
                            "scripts" => ReqSection::Scripts,
                            "code" => ReqSection::Code,
                            _ => ReqSection::Params,
                        }
                    }
                    "padd" => {
                        if let Some(list) = pairs_mut(r, a) {
                            list.push(Pair::default());
                        }
                    }
                    "pdel" => {
                        if let (Some(list), Some(i)) = (pairs_mut(r, a), index(b)) {
                            if i < list.len() {
                                list.remove(i);
                            }
                        }
                    }
                    "pk" | "pv" | "pon" => {
                        if let Some(p) =
                            pairs_mut(r, a).and_then(|l| index(b).and_then(|i| l.get_mut(i)))
                        {
                            match head {
                                "pk" => {
                                    p.key = text;
                                    redraw = false;
                                }
                                "pv" => {
                                    p.value = text;
                                    redraw = false;
                                }
                                _ => p.enabled = checked,
                            }
                        }
                    }
                    "preset" => r.headers.push(Pair::new(&text, "")),
                    "body_kind" => {
                        if let Some((k, _)) = ui::body_kinds().into_iter().find(|(_, l)| *l == text)
                        {
                            r.body.kind = k;
                        }
                    }
                    "body" => {
                        r.body.text = text.strip_suffix('\n').unwrap_or(&text).to_string();
                        redraw = false;
                    }
                    "body_format" => {
                        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&r.body.text) {
                            if let Ok(laid) = serde_json::to_string_pretty(&value) {
                                r.body.text = laid;
                            }
                        }
                    }
                    "auth_kind" => {
                        if let Some((k, _)) = ui::auth_kinds().into_iter().find(|(_, l)| *l == text)
                        {
                            r.auth.kind = k;
                        }
                    }
                    "auth_token" | "auth_user" | "auth_pass" | "auth_key_name"
                    | "auth_key_value" => {
                        let a = &mut r.auth;
                        match head {
                            "auth_token" => a.token = text,
                            "auth_user" => a.username = text,
                            "auth_pass" => a.password = text,
                            "auth_key_name" => a.key_name = text,
                            _ => a.key_value = text,
                        }
                        redraw = false;
                    }
                    "key_in_header" => r.auth.key_in_header = checked,
                    "timeout" => {
                        let digits: String =
                            text.chars().filter(char::is_ascii_digit).take(5).collect();
                        r.settings.timeout_secs = digits.parse().unwrap_or(0);
                        redraw = false;
                    }
                    "redirects" => r.settings.follow_redirects = checked,
                    "verify_tls" => r.settings.verify_tls = checked,
                    "ck_add" => r.checks.push(model::Check::default()),
                    "ck_del" => {
                        if let Some(i) = index(a).filter(|i| *i < r.checks.len()) {
                            r.checks.remove(i);
                        }
                    }
                    "ck_on" | "ck_src" | "ck_name" | "ck_op" | "ck_exp" => {
                        if let Some(c) = index(a).and_then(|i| r.checks.get_mut(i)) {
                            match head {
                                "ck_on" => c.enabled = checked,
                                "ck_src" => {
                                    if let Some(s) =
                                        CheckSource::ALL.iter().find(|s| s.to_string() == text)
                                    {
                                        c.source = *s;
                                    }
                                }
                                "ck_op" => {
                                    if let Some(o) =
                                        CheckOp::ALL.iter().find(|o| o.to_string() == text)
                                    {
                                        c.op = *o;
                                    }
                                }
                                "ck_name" => {
                                    c.name = text;
                                    redraw = false;
                                }
                                _ => {
                                    c.expected = text;
                                    redraw = false;
                                }
                            }
                        }
                    }
                    "ex_add" => r.extracts.push(model::Extract::default()),
                    "ex_del" => {
                        if let Some(i) = index(a).filter(|i| *i < r.extracts.len()) {
                            r.extracts.remove(i);
                        }
                    }
                    "ex_on" | "ex_var" | "ex_from" | "ex_path" => {
                        if let Some(e) = index(a).and_then(|i| r.extracts.get_mut(i)) {
                            match head {
                                "ex_on" => e.enabled = checked,
                                "ex_from" => {
                                    if let Some(s) =
                                        ExtractSource::ALL.iter().find(|s| s.to_string() == text)
                                    {
                                        e.source = *s;
                                    }
                                }
                                "ex_var" => {
                                    e.variable = text;
                                    redraw = false;
                                }
                                _ => {
                                    e.path = text;
                                    redraw = false;
                                }
                            }
                        }
                    }
                    "rsec" => {
                        let a = if a.is_empty() { text.as_str() } else { a };
                        tab.resp_section = match a {
                            "headers" => RespSection::Headers,
                            "cookies" => RespSection::Cookies,
                            "tests" => RespSection::Tests,
                            "timing" => RespSection::Timing,
                            "console" => RespSection::Console,
                            "diff" => RespSection::Diff,
                            "examples" => RespSection::Examples,
                            _ => RespSection::Body,
                        }
                    }
                    "pretty" => {
                        if let Some(view) = tab.response.as_mut() {
                            if view.pretty.is_some() {
                                view.show_pretty = checked;
                                view.show();
                            }
                        }
                    }
                    "resp_search" => {
                        if let Some(view) = tab.response.as_mut() {
                            view.search = text;
                            view.found = None;
                        }
                    }
                    _ => return,
                }
            }
        }
        // The name of the tab follows the request; its mark, the changes.
        let (title, dirty) = {
            let api = self.api();
            match api.tabs.get(id) {
                Some(tab) => (tab.title(), tab.changed()),
                None => return,
            }
        };
        if head == "name" || head == "url" || head == "method" {
            let _ = host.open_tab(id, title);
        }
        host.tab_dirty(id, dirty);
        if redraw {
            self.draw_tab(host, id);
        }
        self.keep_tabs();
    }

    fn settings_view(&self) -> Node {
        // A title with its “?”: the bubble says what the line under it did.
        let field = |title: String, hint: String| {
            row([
                text(title.clone()).style(TextStyle::Bold),
                help(title, hint),
            ])
            .spacing(8.0)
        };
        card([
            field(
                t!("api.network_ca_title").to_string(),
                t!("api.network_ca").to_string(),
            ),
            input("ca_file", &self.draft.ca_file, "/path/ca.pem"),
            field(
                t!("api.network_cert_title").to_string(),
                t!("api.network_cert").to_string(),
            ),
            input("client_cert", &self.draft.client_cert, "/path/client.pem"),
            field(
                t!("api.network_proxy_title").to_string(),
                t!("api.network_proxy").to_string(),
            ),
            input("proxy", &self.draft.proxy, "http://proxy:3128"),
            field(
                t!("api.default_timeout_title").to_string(),
                t!("api.default_timeout").to_string(),
            ),
            input("default_timeout", self.draft.timeout_secs.to_string(), "30"),
            field(
                t!("api.default_options_title").to_string(),
                t!("api.default_options").to_string(),
            ),
            checkbox(
                "default_redirects",
                t!("api.redirects"),
                self.draft.follow_redirects,
            ),
            checkbox(
                "default_verify_tls",
                t!("api.verify_tls"),
                self.draft.verify_tls,
            ),
            field(
                t!("api.persist_cookies_title").to_string(),
                t!("api.persist_cookies_hint").to_string(),
            ),
            checkbox(
                "persist_cookies",
                t!("api.persist_cookies"),
                self.draft.persist_cookies,
            ),
            field(
                t!("api.default_headers_title").to_string(),
                t!("api.default_headers").to_string(),
            ),
            input(
                "default_headers",
                &self.draft.headers,
                "Accept-Language: fr | X-Team: dev",
            ),
        ])
        .spacing(10.0)
    }

    /// How many of the settings are changed and not kept.
    fn pending(&self) -> usize {
        [
            self.network.ca_file != self.draft.ca_file,
            self.network.client_cert != self.draft.client_cert,
            self.network.proxy != self.draft.proxy,
            self.network.timeout_secs != self.draft.timeout_secs,
            self.network.follow_redirects != self.draft.follow_redirects,
            self.network.verify_tls != self.draft.verify_tls,
            self.network.headers != self.draft.headers,
            self.network.persist_cookies != self.draft.persist_cookies,
        ]
        .into_iter()
        .filter(|changed| *changed)
        .count()
    }

    /// The cookies are kept in a file or not, as the settings say.
    fn apply_cookies(&self) {
        http::set_cookie_store(
            self.network
                .persist_cookies
                .then(|| self.data_dir.join("cookies.json")),
        );
    }

    /// The client follows the draft, and it is kept in the data folder.
    fn keep_network(&mut self) {
        self.network = self.draft.clone();
        self.network.apply();
        self.apply_cookies();
        if let Ok(json) = serde_json::to_string_pretty(&self.network) {
            let _ =
                fsutil::write_atomic(&self.data_dir.join("settings.json"), json.as_bytes(), false);
        }
    }
}

/// What may come at `offset` of `text` when it is inside an open `{{`: the
/// names that begin with what was typed, the `}}` closing them.
fn variable_completions(text: &str, offset: usize, mut names: Vec<String>) -> Completions {
    let chars: Vec<char> = text.chars().collect();
    let at = offset.min(chars.len());
    let before: String = chars[..at].iter().collect();
    let after: String = chars[at..].iter().collect();
    let Some(open) = before.rfind("{{") else {
        return Completions::default();
    };
    let typed = before[open + 2..].trim().to_lowercase();
    if before[open + 2..].contains(['{', '}']) {
        return Completions::default();
    }
    names.retain(|n| n.to_lowercase().starts_with(&typed));
    names.sort();
    let closes = after.starts_with("}}");
    Completions {
        items: names
            .into_iter()
            .map(|name| CompletionItem {
                insert: Some(if closes {
                    name.clone()
                } else {
                    format!("{name}}}}}")
                }),
                label: name,
                detail: String::new(),
            })
            .collect(),
        from: Some(before[..open].chars().count() + 2),
    }
}

impl Plugin for ApiPlugin {
    fn initialize(&mut self, _: &Host, params: &InitializeParams) {
        rust_i18n::set_locale(&params.settings.locale);
        self.data_dir = params.data_dir.clone();
        fsutil::set_data_dir(self.data_dir.clone());
        self.network = std::fs::read_to_string(self.data_dir.join("settings.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        self.network.apply();
        self.apply_cookies();
        self.draft = self.network.clone();
        let mut api = Api::load();
        // The requests open in tabs the last time.
        let kept: KeptTabs = std::fs::read_to_string(self.tabs_file())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        api.counter = kept.counter;
        api.tabs = kept.tabs;
        api.release_orphans();
        *self.api() = api;
    }

    fn command(&mut self, host: &Host, command: &str, _: &Context) {
        match command {
            "api.new_request" => self.open(host, self.new_request(), None),
            "api.show" => {
                host.show_panel(PANEL);
                self.draw_panel(host);
            }
            "api.import_curl" => {
                {
                    let mut api = self.api();
                    api.curl.clear();
                    api.dialog = Some(Dialog::Curl { error: None });
                }
                host.show_panel(PANEL);
                self.draw_panel(host);
            }
            _ => {}
        }
    }

    fn panel_opened(&mut self, host: &Host, panel: &str) {
        match panel {
            PANEL => self.draw_panel(host),
            SETTINGS => host.render(SETTINGS, self.settings_view()),
            // A tab that came back with the session.
            tab => {
                if self.api().tabs.contains_key(tab) {
                    self.api().focus = Some(tab.to_string());
                    self.draw_tab(host, tab);
                    self.draw_panel(host);
                }
            }
        }
    }

    /// The `{{variables}}` of the request, when the cursor is inside an open
    /// `{{` of its address or its body.
    fn completion(&mut self, _: &Host, params: &CompletionParams) -> Result<Completions, String> {
        let api = self.api();
        let Some(tab) = api.tabs.get(params.panel.as_str()) else {
            return Ok(Completions::default());
        };
        if !matches!(params.editor.as_str(), "url" | "body") {
            return Ok(Completions::default());
        }
        let names: Vec<String> = api
            .job_for(&tab.request, tab.origin)
            .vars
            .into_keys()
            .collect();
        Ok(variable_completions(&params.text, params.offset, names))
    }

    fn ui_event(&mut self, host: &Host, event: &UiEvent) {
        match event.panel.as_str() {
            PANEL | DIALOG => self.panel_event(host, event),
            SETTINGS => {
                let value = event.text().unwrap_or_default().to_string();
                match event.action.as_str() {
                    "ca_file" => self.draft.ca_file = value,
                    "client_cert" => self.draft.client_cert = value,
                    "proxy" => self.draft.proxy = value,
                    "default_timeout" => {
                        let digits: String =
                            value.chars().filter(char::is_ascii_digit).take(5).collect();
                        self.draft.timeout_secs = digits.parse().unwrap_or(0);
                    }
                    "default_headers" => self.draft.headers = value,
                    "default_redirects" => {
                        self.draft.follow_redirects = event.checked().unwrap_or(false)
                    }
                    "default_verify_tls" => {
                        self.draft.verify_tls = event.checked().unwrap_or(false)
                    }
                    "persist_cookies" => {
                        self.draft.persist_cookies = event.checked().unwrap_or(false)
                    }
                    _ => return,
                }
                if self.waits {
                    host.settings_pending(SETTINGS, self.pending());
                } else {
                    self.keep_network();
                }
            }
            tab => {
                // Working in a tab makes it the one lit in the tree.
                let moved = {
                    let mut api = self.api();
                    let moved = api.tabs.contains_key(tab) && api.focus.as_deref() != Some(tab);
                    if moved {
                        api.focus = Some(tab.to_string());
                    }
                    moved
                };
                if moved {
                    self.draw_panel(host);
                }
                self.tab_event(host, tab, event)
            }
        }
    }

    fn settings_mode(&mut self, host: &Host, draft: bool) {
        self.waits = draft;
        if draft {
            host.settings_pending(SETTINGS, self.pending());
        }
    }

    fn settings_apply(&mut self, host: &Host, panel: &str) {
        if panel == SETTINGS {
            self.keep_network();
            host.settings_pending(SETTINGS, 0);
        }
    }

    fn settings_cancel(&mut self, host: &Host, panel: &str) {
        if panel == SETTINGS {
            self.draft = self.network.clone();
            host.settings_pending(SETTINGS, 0);
            host.render(SETTINGS, self.settings_view());
        }
    }

    fn settings_reset(&mut self, host: &Host, panel: &str) {
        if panel == SETTINGS {
            self.draft = NetworkSettings::default();
            host.settings_pending(SETTINGS, self.pending());
            host.render(SETTINGS, self.settings_view());
        }
    }

    fn tab_save(&mut self, host: &Host, tab: &str) {
        self.save(host, tab);
    }

    fn tab_closed(&mut self, host: &Host, tab: &str) {
        if tab == DIALOG {
            // Closed by its cross or Escape: the dialog is cancelled.
            let was_open = self.api().window.take().is_some();
            if was_open {
                self.dialog_close();
                self.draw_panel(host);
            }
            return;
        }
        let was_focus = {
            let mut api = self.api();
            api.tabs.remove(tab);
            let was = api.focus.as_deref() == Some(tab);
            if was {
                api.focus = None;
            }
            was
        };
        self.keep_tabs();
        if was_focus {
            self.draw_panel(host);
        }
    }

    fn settings_changed(&mut self, host: &Host, settings: &EditorSettings) {
        rust_i18n::set_locale(&settings.locale);
        self.draw_panel(host);
        let ids: Vec<String> = self.api().tabs.keys().cloned().collect();
        for id in ids {
            self.draw_tab(host, &id);
        }
    }

    fn forget_data(&mut self, _: &Host) -> Result<(), String> {
        self.forgotten = true;
        let api = self.api();
        api::store::forget_every_secret(&api.collections, &api.environments);
        Ok(())
    }

    fn shutdown(&mut self, _: &Host) {
        if self.forgotten {
            return;
        }
        self.api().save_environments_now();
        self.keep_tabs();
    }
}

fn main() -> std::io::Result<()> {
    // `api run …` runs a collection without the editor.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("run") {
        let (text, code) = cli::run(&args[1..]);
        println!("{text}");
        std::process::exit(code);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    run(ApiPlugin {
        draft: NetworkSettings::default(),
        waits: false,
        shared: Arc::new(Mutex::new(Api::empty())),
        network: NetworkSettings::default(),
        data_dir: std::path::PathBuf::new(),
        runtime,
        forgotten: false,
    })
}

#[cfg(test)]
mod settings_tests {
    /// Every text the code asks for exists in both languages, with the same
    /// placeholders, and the two files have the same keys.
    #[test]
    fn every_text_asked_for_is_in_both_languages() {
        fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    sources(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let read = |name: &str| -> std::collections::BTreeMap<String, String> {
            serde_json::from_str(&std::fs::read_to_string(root.join("locales").join(name)).unwrap())
                .unwrap()
        };
        let (en, fr) = (read("en.json"), read("fr.json"));
        assert_eq!(
            en.keys().collect::<Vec<_>>(),
            fr.keys().collect::<Vec<_>>(),
            "the two languages have the same keys"
        );
        let mut files = Vec::new();
        sources(&root.join("src"), &mut files);
        let ask = regex::Regex::new(r#"t!\(\s*"([A-Za-z0-9_.]+)""#).unwrap();
        let placeholder = regex::Regex::new(r"%\{([a-z_]+)\}").unwrap();
        let mut missing = Vec::new();
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            for key in ask.captures_iter(&text).map(|c| c[1].to_string()) {
                if !en.contains_key(&key) {
                    missing.push(format!("{key} ({})", file.display()));
                }
            }
        }
        assert!(missing.is_empty(), "texts missing: {missing:?}");
        for (key, english) in &en {
            let names = |t: &str| -> std::collections::BTreeSet<String> {
                placeholder
                    .captures_iter(t)
                    .map(|c| c[1].to_string())
                    .collect()
            };
            assert_eq!(names(english), names(&fr[key]), "placeholders of {key}");
        }
    }

    use super::*;

    fn plugin() -> ApiPlugin {
        ApiPlugin {
            draft: NetworkSettings::default(),
            waits: false,
            shared: Arc::new(Mutex::new(Api::empty())),
            network: NetworkSettings::default(),
            data_dir: std::path::PathBuf::new(),
            runtime: tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap(),
            forgotten: false,
        }
    }

    #[test]
    fn the_fields_say_what_they_are_in_a_bubble() {
        let page = serde_json::to_string(&plugin().settings_view()).unwrap();
        assert_eq!(page.matches("\"type\":\"help\"").count(), 7);
        assert!(page.contains("ca_file") && page.contains("proxy"));
        assert!(page.contains("default_headers") && page.contains("default_timeout"));
    }

    #[test]
    fn a_new_request_starts_with_the_defaults_of_the_preferences() {
        let mut p = plugin();
        p.network.timeout_secs = 5;
        p.network.verify_tls = false;
        p.network.follow_redirects = false;
        p.network.apply();
        let r = p.new_request();
        assert_eq!(r.settings.timeout_secs, 5);
        assert!(!r.settings.verify_tls && !r.settings.follow_redirects);
        NetworkSettings::default().apply();
        assert_eq!(p.new_request().settings, api::model::Settings::default());
    }

    #[test]
    fn changes_are_counted_until_they_are_kept() {
        let mut api = plugin();
        assert_eq!(api.pending(), 0);
        api.draft.proxy = "http://p:1".into();
        api.draft.ca_file = "/a.pem".into();
        assert_eq!(api.pending(), 2);
        api.draft = api.network.clone();
        assert_eq!(api.pending(), 0);
    }
}

#[cfg(test)]
mod completion_tests {
    use super::variable_completions;

    fn names() -> Vec<String> {
        ["token", "base", "user"].map(String::from).to_vec()
    }

    #[test]
    fn the_variables_are_offered_inside_an_open_pair_of_braces_only() {
        // After `{{`: all of them, sorted, each closing the braces.
        let all = variable_completions("{{", 2, names());
        let labels: Vec<_> = all.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, ["base", "token", "user"]);
        assert_eq!(all.items[0].insert.as_deref(), Some("base}}"));
        assert_eq!(all.from, Some(2));
        // What was typed narrows them, in an address with text before.
        let some = variable_completions("https://x/{{to", 14, names());
        assert_eq!(some.items.len(), 1);
        assert_eq!(some.from, Some(12));
        // The braces already there are not written twice.
        let closed = variable_completions("{{ba}}", 4, names());
        assert_eq!(closed.items[0].insert.as_deref(), Some("base"));
        // Outside, or once closed: nothing.
        assert!(variable_completions("plain", 5, names()).items.is_empty());
        assert!(variable_completions("{{base}} ", 9, names())
            .items
            .is_empty());
    }
}
