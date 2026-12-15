//! What the panel and the tabs of requests show, as nodes for the editor.

use ardoise_plugin::ui::*;

use crate::api::http::{self, Class};
use crate::api::model::{
    Auth, AuthKind, BodyKind, CheckOp, CheckSource, Collection, ExtractSource, Item, Method,
    OAuthFlow, Pair,
};
use crate::api::{codegen, diff, socket};
use crate::state::{Api, Dialog, NameFor, ReqSection, ReqTab, RespSection, Side};

/// The labels of the kinds of body, in order.
pub fn body_kinds() -> Vec<(BodyKind, String)> {
    BodyKind::ALL
        .iter()
        .map(|k| {
            let label = match k {
                BodyKind::None => t!("api.body_none"),
                BodyKind::Json => t!("api.body_json"),
                BodyKind::Text => t!("api.body_text"),
                BodyKind::Form => t!("api.body_form"),
                BodyKind::Multipart => t!("api.body_multipart"),
                BodyKind::File => t!("api.body_file"),
                BodyKind::GraphQl => t!("api.body_graphql"),
            };
            (*k, label.to_string())
        })
        .collect()
}

pub fn auth_kinds() -> Vec<(AuthKind, String)> {
    AuthKind::ALL
        .iter()
        .map(|k| {
            let label = match k {
                AuthKind::None => t!("api.auth_none"),
                AuthKind::Bearer => t!("api.auth_bearer"),
                AuthKind::Basic => t!("api.auth_basic"),
                AuthKind::ApiKey => t!("api.auth_key"),
                AuthKind::Inherit => t!("api.auth_inherit"),
                AuthKind::OAuth2 => t!("api.auth_oauth2"),
                AuthKind::Digest => t!("api.auth_digest"),
                AuthKind::AwsSigV4 => t!("api.auth_aws"),
                AuthKind::Jwt => t!("api.auth_jwt"),
            };
            (*k, label.to_string())
        })
        .collect()
}

/// The usual headers, offered to be added.
pub const PRESETS: [&str; 7] = [
    "Accept",
    "Authorization",
    "Content-Type",
    "Cache-Control",
    "Cookie",
    "User-Agent",
    "X-Requested-With",
];

/// A size in words: `1.2 MB`.
pub fn size(bytes: usize) -> String {
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < 1024.0 * 1024.0 {
        format!("{:.1} KB", b / 1024.0)
    } else {
        format!("{:.1} MB", b / (1024.0 * 1024.0))
    }
}

fn ghost(label: impl Into<String>, action: impl Into<String>) -> Node {
    button(label, action).button_style(ButtonStyle::Ghost)
}

fn muted(s: impl Into<String>) -> Node {
    text(s).style(TextStyle::Muted)
}

// ─── The panel ───────────────────────────────────────────────────────────

fn matches(item: &Item, needle: &str) -> bool {
    match item {
        Item::Request(r) => {
            r.title().to_lowercase().contains(needle) || r.url.to_lowercase().contains(needle)
        }
        Item::Folder(f) => {
            f.name.to_lowercase().contains(needle) || f.items.iter().any(|i| matches(i, needle))
        }
    }
}

fn tree_items(api: &Api, collection: &Collection, items: &[Item], needle: &str) -> Vec<TreeItem> {
    items
        .iter()
        .filter(|i| needle.is_empty() || matches(i, needle))
        .map(|item| match item {
            Item::Request(r) => tree_item(format!("r:{}:{}", collection.id, r.id), r.title())
                .selected(api.focused_request() == Some((collection.id, r.id)))
                .badge(r.method.as_str(), method_tone(r.method))
                .menu(item_menu(api, collection, r.id)),
            Item::Folder(f) => tree_item(format!("f:{}:{}", collection.id, f.id), f.name.clone())
                .icon("folder")
                .expandable()
                // While searching, what holds a result stays open.
                .expanded(api.is_open(f.id) || !needle.is_empty())
                .children(tree_items(api, collection, &f.items, needle))
                .menu(item_menu(api, collection, f.id)),
        })
        .collect()
}

/// The color of a method: what it reads, what it writes, what it removes.
fn method_tone(method: Method) -> Tone {
    match method {
        Method::Get => Tone::Good,
        Method::Post => Tone::Accent,
        Method::Put => Tone::Info,
        Method::Patch => Tone::Violet,
        Method::Delete => Tone::Danger,
        Method::Head | Method::Options => Tone::Quiet,
    }
}

/// The groups of a menu put end to end, a line between two groups that
/// have something in them (none at the start, none at the end).
pub fn grouped(groups: Vec<Vec<MenuItem>>) -> Vec<MenuItem> {
    let mut out = Vec::new();
    for group in groups.into_iter().filter(|g| !g.is_empty()) {
        if !out.is_empty() {
            out.push(MenuItem::separator());
        }
        out.extend(group);
    }
    out
}

/// The context menu of a row of the tree: a collection (`id` 0), a folder
/// or a request of `collection`. What it does most is first, what removes is
/// last and in red.
fn item_menu(api: &Api, collection: &Collection, id: u64) -> Vec<MenuItem> {
    let is_request = id != 0 && collection.request(id).is_some();
    if is_request {
        let mut run = Vec::new();
        if api.running.is_none() {
            run.push(MenuItem::new(t!("api.send"), "run_request").icon("play"));
        }
        run.push(MenuItem::new(t!("api.open"), "open_picked").icon("table-2"));
        return grouped(vec![
            run,
            vec![
                MenuItem::new(t!("api.rename"), "rename").icon("pencil"),
                MenuItem::new(t!("api.duplicate"), "duplicate").icon("copy"),
                MenuItem::new(t!("api.copy_curl"), "copy_curl_of").icon("terminal"),
            ],
            vec![MenuItem::new(t!("api.delete"), "delete")
                .icon("trash-2")
                .danger()],
        ]);
    }
    let mut run = Vec::new();
    if api.running.is_some() {
        if id == 0 {
            run.push(MenuItem::new(t!("api.run_stop"), "cancel_run").icon("square"));
        }
    } else if id == 0 {
        run.push(MenuItem::new(t!("api.run_the_collection"), "run_setup").icon("play"));
    } else {
        run.push(MenuItem::new(t!("api.run_folder"), "run_setup").icon("play"));
    }
    if id == 0 {
        run.push(if api.mocks.contains_key(&collection.id) {
            MenuItem::new(t!("api.mock_stop"), "mock_toggle").icon("layers")
        } else {
            MenuItem::new(t!("api.mock_start"), "mock_toggle").icon("layers")
        });
    }
    run.push(MenuItem::new(t!("api.scope_title"), "scope").icon("sliders-horizontal"));
    let mut keep = vec![MenuItem::new(t!("api.rename"), "rename").icon("pencil")];
    if id == 0 {
        keep.push(MenuItem::new(t!("api.export_menu"), "export").icon("upload"));
        if !collection.source.is_empty() {
            keep.push(MenuItem::new(t!("api.resync"), "resync").icon("refresh-cw"));
        }
    }
    grouped(vec![
        vec![
            MenuItem::new(t!("api.new_request"), "new_in").icon("plus"),
            MenuItem::new(t!("api.new_folder"), "new_folder").icon("folder-plus"),
        ],
        run,
        keep,
        vec![MenuItem::new(t!("api.delete"), "delete")
            .icon("trash-2")
            .danger()],
    ])
}

/// What a dialog is shown in: a window over the editor, with its title, picto
/// and the line under the title.
pub fn window_head(api: &Api, dialog: &Dialog) -> (String, &'static str, String) {
    let name_of = |collection: u64, id: u64| -> String {
        api.collection(collection)
            .map(|c| {
                if id == 0 {
                    c.name.clone()
                } else {
                    crate::state::folder_of(c, id)
                        .map(|f| f.name.clone())
                        .or_else(|| c.request(id).map(|r| r.title()))
                        .unwrap_or_default()
                }
            })
            .unwrap_or_default()
    };
    match dialog {
        Dialog::Name { what, .. } => match what {
            NameFor::NewCollection => (
                t!("api.new_collection").to_string(),
                "package",
                String::new(),
            ),
            NameFor::NewFolder(..) => (
                t!("api.new_folder").to_string(),
                "folder-plus",
                String::new(),
            ),
            NameFor::Rename(..) => (t!("api.rename").to_string(), "pencil", String::new()),
            NameFor::NewEnvironment => (
                t!("api.new_environment").to_string(),
                "sliders-horizontal",
                String::new(),
            ),
        },
        Dialog::Delete(_) => (t!("api.delete").to_string(), "trash-2", String::new()),
        Dialog::Curl { .. } => (
            t!("api.import_curl").to_string(),
            "terminal",
            t!("api.curl_hint").to_string(),
        ),
        Dialog::Report(title, _) => (title.clone(), "download", String::new()),
        Dialog::Environments => (
            t!("api.environments").to_string(),
            "sliders-horizontal",
            t!("api.env_sub").to_string(),
        ),
        Dialog::Cookies => (
            t!("api.cookies").to_string(),
            "cookie",
            t!("api.cookies_sub").to_string(),
        ),
        Dialog::Scope { collection, id, .. } => (
            t!("api.scope_for", name = name_of(*collection, *id).as_str()).to_string(),
            "sliders-horizontal",
            t!("api.scope_sub").to_string(),
        ),
        Dialog::RunSetup { collection, target } => (
            t!(
                "api.run_setup_title",
                name = name_of(*collection, *target).as_str()
            )
            .to_string(),
            "play",
            t!("api.run_data_hint").to_string(),
        ),
        Dialog::RunResults(_) => {
            let sub = api
                .last_run
                .as_ref()
                .map(|(name, report)| {
                    t!(
                        "api.run_summary",
                        name = name.as_str(),
                        ok = report.succeeded(),
                        bad = report.failed()
                    )
                    .to_string()
                })
                .unwrap_or_default();
            (t!("api.run_report").to_string(), "play", sub)
        }
        Dialog::Export { .. } => (
            t!("api.export").to_string(),
            "upload",
            t!("api.export_hint").to_string(),
        ),
    }
}

/// The content of the window of the dialog, if it has one.
pub fn window(api: &Api) -> Option<Node> {
    let dialog = api.dialog.as_ref()?;
    Some(dialog_view(api, dialog))
}

/// A window: what scrolls, then the footer set apart by a line.
fn framed(body: Vec<Node>, start: Vec<Node>, end: Vec<Node>) -> Node {
    column([scroll(column(body).spacing(8.0)), footer(start, end)]).spacing(8.0)
}

pub fn panel(api: &Api) -> Node {
    let mut env_names = vec![t!("api.no_env").to_string()];
    env_names.extend(api.environments.iter().map(|e| e.name.clone()));
    let active = api
        .active_env
        .and_then(|id| api.environment(id))
        .map_or_else(|| t!("api.no_env").to_string(), |e| e.name.clone());
    // One row: the environment, its settings, the cookies, and what is added.
    // No action of its own: the whole button opens the menu, with its chevron.
    let add = button("", "")
        .icon("plus")
        .with_label()
        .tooltip(t!("api.add"))
        .button_style(ButtonStyle::Primary)
        .dropdown([
            MenuItem::new(t!("api.new_request"), "new_request").icon("plus"),
            MenuItem::new(t!("api.new_folder"), "new_folder_top")
                .icon("folder-plus")
                .enabled(!api.collections.is_empty()),
            MenuItem::new(t!("api.new_collection"), "new_collection").icon("package"),
            MenuItem::separator(),
            MenuItem::new(t!("api.import_file"), "import").icon("download"),
            MenuItem::new(t!("api.import_curl_menu"), "import_curl").icon("terminal"),
            MenuItem::new(t!("api.import_bruno_menu"), "import_bruno").icon("folder-open"),
        ]);
    let mut body = vec![
        row([
            select("env", env_names, Some(active)),
            ghost(t!("api.environments"), "envs")
                .icon("sliders-horizontal")
                .tooltip(t!("api.environments")),
            ghost(t!("api.cookies"), "cookies")
                .icon("cookie")
                .tooltip(t!("api.cookies")),
            fill(),
            add,
        ])
        .spacing(4.0),
        input("filter", &api.filter, t!("api.filter")).icon("search"),
        tabs(
            "side",
            [
                item("collections", t!("api.collections")),
                item("history", t!("api.history")),
            ],
        )
        .selected(match api.side {
            Side::Collections => "collections",
            Side::History => "history",
        }),
    ];
    match api.side {
        Side::Collections => {
            if api.collections.is_empty() {
                body.push(
                    column([
                        text(t!("api.empty_title"))
                            .style(TextStyle::Heading)
                            .icon("package"),
                        muted(t!("api.empty")),
                        button(t!("api.new_collection"), "new_collection")
                            .icon("plus")
                            .with_label()
                            .button_style(ButtonStyle::Primary),
                        button(t!("api.import_more"), "")
                            .icon("download")
                            .with_label()
                            .dropdown([
                                MenuItem::new(t!("api.import_file"), "import").icon("download"),
                                MenuItem::new(t!("api.import_curl_menu"), "import_curl")
                                    .icon("terminal"),
                                MenuItem::new(t!("api.import_bruno_menu"), "import_bruno")
                                    .icon("folder-open"),
                            ]),
                    ])
                    .spacing(10.0),
                );
            }
            let needle = api.filter.trim().to_lowercase();
            let items: Vec<TreeItem> = api
                .collections
                .iter()
                .map(|c| {
                    tree_item(format!("c:{}:0", c.id), c.name.clone())
                        .icon("package")
                        .strong()
                        .expandable()
                        .expanded(api.is_open(c.id) || !needle.is_empty())
                        .children(tree_items(api, c, &c.items, &needle))
                        .menu(item_menu(api, c, 0))
                })
                .collect();
            body.push(scroll(tree("tree", items)));
        }
        Side::History => {
            if api.history.is_empty() {
                body.push(muted(t!("api.history_empty")));
            } else {
                body.push(row([
                    fill(),
                    ghost(t!("api.history_clear"), "clear_history")
                        .icon("trash-2")
                        .with_label(),
                ]));
            }
            let needle = api.filter.trim().to_lowercase();
            let items = api
                .history
                .iter()
                .enumerate()
                .filter(|(_, h)| {
                    needle.is_empty()
                        || h.request.title().to_lowercase().contains(&needle)
                        || h.request.url.to_lowercase().contains(&needle)
                })
                .map(|(i, h)| {
                    // What came back, in the color of its class.
                    let (how, tone) = match (&h.error, h.status) {
                        (Some(_), _) => ("✗".to_string(), Tone::Danger),
                        (None, Some(s)) => (
                            format!("{s} · {} ms", h.ms),
                            match http::class_of(s) {
                                Class::Success => Tone::Good,
                                Class::Redirect | Class::Info => Tone::Info,
                                Class::ClientError => Tone::Warn,
                                _ => Tone::Danger,
                            },
                        ),
                        _ => (String::new(), Tone::Quiet),
                    };
                    let row = item(format!("h:{i}"), h.request.title()).note(format!(
                        "{} · {}",
                        h.request.method.as_str(),
                        h.time
                    ));
                    if how.is_empty() {
                        row
                    } else {
                        row.badge(how, tone)
                    }
                });
            body.push(scroll(list("history", items)));
        }
    }
    if !api.set_aside.is_empty() {
        body.push(text(api.set_aside.join(", ")).style(TextStyle::Error));
    }
    column(body).spacing(8.0)
}

fn dialog_view(api: &Api, dialog: &Dialog) -> Node {
    let cancel = || ghost(t!("api.cancel"), "dialog_cancel");
    let primary =
        |label: String, action: &str| button(label, action).button_style(ButtonStyle::Primary);
    match dialog {
        Dialog::Name { what, text: value } => framed(
            vec![input("dialog_text", value, t!("api.name_hint")).on_submit("dialog_ok")],
            vec![],
            vec![
                cancel(),
                primary(
                    match what {
                        NameFor::Rename(..) => t!("api.rename").to_string(),
                        _ => t!("api.create").to_string(),
                    },
                    "dialog_ok",
                ),
            ],
        ),
        Dialog::Delete(what) => {
            let question = match what {
                crate::state::Removal::Item(c, 0) => {
                    let collection = api.collection(*c);
                    let name = collection.map(|c| c.name.clone()).unwrap_or_default();
                    match collection.map_or(0, |c| c.steps(None).len()) {
                        0 => t!("api.delete_collection", name = name.as_str()).to_string(),
                        n => t!("api.delete_collection_n", name = name.as_str(), n = n).to_string(),
                    }
                }
                crate::state::Removal::Item(c, id) => {
                    let collection = api.collection(*c);
                    match collection.and_then(|c| c.find_item(*id)) {
                        Some(crate::api::model::Item::Folder(f)) => {
                            match collection.map_or(0, |c| c.steps(Some(*id)).len()) {
                                0 => t!("api.delete_folder", name = f.name.as_str()).to_string(),
                                n => t!("api.delete_folder_n", name = f.name.as_str(), n = n)
                                    .to_string(),
                            }
                        }
                        Some(crate::api::model::Item::Request(r)) => {
                            t!("api.delete_request", name = r.title().as_str()).to_string()
                        }
                        None => t!("api.delete_item").to_string(),
                    }
                }
                crate::state::Removal::Environment(id) => {
                    let name = api
                        .environment(*id)
                        .map(|e| e.name.clone())
                        .unwrap_or_default();
                    t!("api.delete_environment", name = name.as_str()).to_string()
                }
            };
            framed(
                vec![text(question)],
                vec![],
                vec![
                    cancel(),
                    button(t!("api.delete"), "dialog_ok")
                        .icon("trash-2")
                        .with_label()
                        .button_style(ButtonStyle::Danger),
                ],
            )
        }
        Dialog::Curl { error } => {
            let mut rows = vec![editor("curl", &api.curl, "sh").height(180.0)];
            if let Some(e) = error {
                rows.push(
                    text(e.clone())
                        .style(TextStyle::Error)
                        .icon("triangle-alert"),
                );
            }
            framed(
                rows,
                vec![],
                vec![
                    cancel(),
                    primary(t!("api.import_go").to_string(), "dialog_ok"),
                ],
            )
        }
        Dialog::Report(_, lines) => framed(
            lines
                .iter()
                .map(|l| text(l.clone()).style(TextStyle::Mono))
                .collect(),
            vec![],
            vec![primary(t!("api.ok").to_string(), "dialog_cancel")],
        ),
        Dialog::Environments => environments(api),
        Dialog::RunSetup { collection, target } => run_setup(api, *collection, *target),
        Dialog::RunResults(_) => run_results(api),
        Dialog::Scope {
            collection,
            id,
            section,
        } => scope_view(api, *collection, *id, *section),
        Dialog::Cookies => cookies_view(api),
        Dialog::Export { collection } => export_view(api, *collection),
    }
}

fn run_setup(api: &Api, collection: u64, target: u64) -> Node {
    let setup = &api.run_setup;
    let _ = (collection, target);
    let mut rows = vec![
        row([
            button(t!("api.run_data_pick"), "run_data_pick")
                .icon("folder-open")
                .with_label(),
            text(if setup.data_path.is_empty() {
                t!("api.run_data_none").to_string()
            } else {
                format!("{} ({})", setup.data_path, setup.rows.len())
            })
            .style(TextStyle::Mono),
            ghost("×", "run_data_clear").enabled(!setup.data_path.is_empty()),
        ])
        .spacing(8.0),
        row([
            text(t!("api.run_delay")),
            input("run_delay", setup.delay_ms.to_string(), "0"),
            muted("ms"),
        ])
        .spacing(8.0),
        checkbox("run_bail", t!("api.run_bail"), setup.stop_on_failure),
    ];
    if let Some(e) = &setup.error {
        rows.push(text(e.clone()).style(TextStyle::Error));
    }
    framed(
        rows,
        vec![],
        vec![
            ghost(t!("api.cancel"), "dialog_cancel"),
            button(t!("api.run_go"), "run_go")
                .icon("play")
                .with_label()
                .button_style(ButtonStyle::Primary),
        ],
    )
}

fn run_results(api: &Api) -> Node {
    let Some((name, report)) = &api.last_run else {
        return framed(
            vec![],
            vec![],
            vec![button(t!("api.ok"), "dialog_cancel").button_style(ButtonStyle::Primary)],
        );
    };
    let mut lines = crate::api::runner::lines(report, name);
    if lines.is_empty() {
        lines.push(String::new());
    }
    framed(
        lines
            .into_iter()
            .map(|l| {
                let failed = l.trim_start().starts_with('✗');
                text(l).style(if failed {
                    TextStyle::Error
                } else {
                    TextStyle::Mono
                })
            })
            .collect(),
        vec![
            ghost(t!("api.run_export_junit"), "run_junit"),
            ghost(t!("api.run_export_json"), "run_json"),
        ],
        vec![button(t!("api.ok"), "dialog_cancel").button_style(ButtonStyle::Primary)],
    )
}

fn scope_view(api: &Api, collection: u64, id: u64, section: crate::state::ScopeSection) -> Node {
    use crate::state::ScopeSection as S;
    let close =
        || vec![button(t!("api.close"), "dialog_cancel").button_style(ButtonStyle::Primary)];
    let Some(col) = api.collection(collection) else {
        return framed(vec![], vec![], close());
    };
    let scope = col.scope(id).cloned().unwrap_or_default();
    let counted = |label: String, n: usize| {
        if n == 0 {
            label
        } else {
            format!("{label} {n}")
        }
    };
    let mut rows = vec![tabs(
        "scope_sec",
        [
            item(
                "vars",
                counted(
                    t!("api.variables").to_string(),
                    scope.vars.iter().filter(|p| p.enabled).count(),
                ),
            ),
            item(
                "headers",
                counted(
                    t!("api.headers").to_string(),
                    scope.headers.iter().filter(|p| p.enabled).count(),
                ),
            ),
            item("auth", t!("api.auth").to_string()),
            item("scripts", t!("api.script").to_string()),
        ],
    )
    .selected(match section {
        S::Variables => "vars",
        S::Headers => "headers",
        S::Auth => "auth",
        S::Scripts => "scripts",
    })];
    match section {
        S::Variables => rows.push(scope_table("svars", &scope.vars)),
        S::Headers => rows.push(scope_table("sheaders", &scope.headers)),
        S::Auth => {
            let kinds = auth_kinds();
            let current = kinds
                .iter()
                .find(|(k, _)| *k == scope.auth.kind)
                .map(|(_, l)| l.clone());
            rows.push(select(
                "sau:kind",
                kinds.into_iter().map(|(_, l)| l),
                current,
            ));
            rows.extend(auth_fields(
                "sau",
                &scope.auth,
                "soauth_get",
                "soauth_forget",
            ));
        }
        S::Scripts => {
            rows.push(text(t!("api.script_pre")).style(TextStyle::Bold));
            rows.push(editor("spre", &scope.pre_script, "rust").height(140.0));
            rows.push(text(t!("api.script_post")).style(TextStyle::Bold));
            rows.push(editor("spost", &scope.post_script, "rust").height(140.0));
            rows.push(muted(t!("api.script_hint")));
        }
    }
    framed(rows, vec![], close())
}

fn scope_table(name: &str, pairs: &[Pair]) -> Node {
    let mut rows: Vec<Node> = pairs
        .iter()
        .enumerate()
        .map(|(i, p)| {
            row([
                checkbox(format!("son:{name}:{i}"), "", p.enabled),
                input(format!("sk:{name}:{i}"), &p.key, t!("api.key")),
                input(format!("sv:{name}:{i}"), &p.value, t!("api.value")),
                ghost("×", format!("sdel:{name}:{i}")),
            ])
            .spacing(6.0)
        })
        .collect();
    if !pairs.is_empty() {
        rows.insert(
            0,
            row([
                text(t!("api.variable")).style(TextStyle::Caption),
                fill(),
                text(t!("api.col_value")).style(TextStyle::Caption),
                fill(),
            ]),
        );
    }
    rows.push(ghost(
        format!("+ {}", t!("api.add")),
        format!("sadd:{name}"),
    ));
    column(rows).spacing(4.0)
}

fn cookies_view(api: &Api) -> Node {
    let rows = http::cookie_rows();
    let (host, name, value) = &api.new_cookie;
    let mut body = Vec::new();
    if rows.is_empty() {
        body.push(muted(t!("api.no_cookies")));
    }
    for (i, c) in rows.iter().enumerate() {
        body.push(
            row([
                text(format!("{} · {}", c.host, c.path)).style(TextStyle::Muted),
                input(format!("cookie_val:{i}"), &c.value, c.name.clone()),
                ghost("×", format!("cookie_del:{i}")),
            ])
            .spacing(6.0),
        );
    }
    body.push(separator());
    body.push(text(t!("api.cookie_add_title")).style(TextStyle::Bold));
    body.push(
        row([
            input("cookie_new_host", host, t!("api.cookie_host")),
            input("cookie_new_name", name, t!("api.key")),
            input("cookie_new_value", value, t!("api.value")),
            button(t!("api.add"), "cookie_add")
                .enabled(!host.trim().is_empty() && !name.trim().is_empty()),
        ])
        .spacing(6.0),
    );
    framed(
        body,
        vec![ghost(t!("api.cookies_clear"), "cookies_clear")
            .icon("trash-2")
            .with_label()
            .enabled(!rows.is_empty())],
        vec![button(t!("api.close"), "dialog_cancel").button_style(ButtonStyle::Primary)],
    )
}

/// The formats a collection can be written in.
pub const EXPORT_FORMATS: [&str; 3] = ["Postman", "OpenAPI", "HAR"];

fn export_view(api: &Api, collection: u64) -> Node {
    let _ = collection;
    let current = if api.export_format.is_empty() {
        EXPORT_FORMATS[0].to_string()
    } else {
        api.export_format.clone()
    };
    framed(
        vec![select(
            "export_format",
            EXPORT_FORMATS.iter().map(|s| s.to_string()),
            Some(current),
        )],
        vec![],
        vec![
            ghost(t!("api.cancel"), "dialog_cancel"),
            button(t!("api.export"), "export_go")
                .icon("upload")
                .with_label()
                .button_style(ButtonStyle::Primary),
        ],
    )
}

fn flow_label(flow: OAuthFlow) -> String {
    match flow {
        OAuthFlow::ClientCredentials => t!("api.oauth_client_credentials"),
        OAuthFlow::AuthorizationCode => t!("api.oauth_code"),
        OAuthFlow::Password => t!("api.oauth_password"),
    }
    .to_string()
}

pub fn flows() -> Vec<(OAuthFlow, String)> {
    OAuthFlow::ALL
        .iter()
        .map(|f| (*f, flow_label(*f)))
        .collect()
}

/// The JWT algorithms offered.
pub const JWT_ALGS: [&str; 3] = ["HS256", "HS384", "HS512"];

/// The fields of the sign-in of a kind. Their ids start with `prefix:`; the
/// buttons of OAuth 2.0 have the two actions given.
pub fn auth_fields(prefix: &str, a: &Auth, get: &str, forget: &str) -> Vec<Node> {
    let f = |name: &str, value: &str, hint: String| input(format!("{prefix}:{name}"), value, hint);
    let mut rows = Vec::new();
    match a.kind {
        AuthKind::None => rows.push(muted(t!("api.auth_none_hint"))),
        AuthKind::Inherit => rows.push(muted(t!("api.auth_inherit_hint"))),
        AuthKind::Bearer => rows.push(f("token", &a.token, t!("api.token").to_string()).secret()),
        AuthKind::Basic | AuthKind::Digest => {
            rows.push(f("user", &a.username, t!("api.username").to_string()));
            rows.push(f("pass", &a.password, t!("api.password").to_string()).secret());
        }
        AuthKind::ApiKey => {
            rows.push(f("key_name", &a.key_name, t!("api.key_name").to_string()));
            rows.push(f("key_value", &a.key_value, t!("api.key_value").to_string()).secret());
            rows.push(checkbox(
                format!("{prefix}:key_in_header"),
                t!("api.key_in_header"),
                a.key_in_header,
            ));
        }
        AuthKind::OAuth2 => {
            let all = flows();
            let current = all
                .iter()
                .find(|(k, _)| *k == a.oauth_flow)
                .map(|(_, l)| l.clone());
            rows.push(select(
                format!("{prefix}:flow"),
                all.into_iter().map(|(_, l)| l),
                current,
            ));
            if a.oauth_flow == OAuthFlow::AuthorizationCode {
                rows.push(f(
                    "auth_url",
                    &a.auth_url,
                    t!("api.oauth_auth_url").to_string(),
                ));
            }
            rows.push(f(
                "token_url",
                &a.token_url,
                t!("api.oauth_token_url").to_string(),
            ));
            if a.oauth_flow == OAuthFlow::AuthorizationCode {
                rows.push(f(
                    "redirect",
                    &a.redirect_uri,
                    crate::api::auth::redirect_uri(a),
                ));
            }
            rows.push(f(
                "client_id",
                &a.client_id,
                t!("api.oauth_client_id").to_string(),
            ));
            rows.push(
                f(
                    "client_secret",
                    &a.client_secret,
                    t!("api.oauth_client_secret").to_string(),
                )
                .secret(),
            );
            rows.push(f("scope", &a.scope, t!("api.oauth_scope").to_string()));
            if a.oauth_flow == OAuthFlow::Password {
                rows.push(f("user", &a.username, t!("api.username").to_string()));
                rows.push(f("pass", &a.password, t!("api.password").to_string()).secret());
            }
            let state = match crate::api::auth::token_state(a) {
                Some(t) => match t.expires_at {
                    Some(at) => t!(
                        "api.oauth_token_until",
                        time = crate::state::clock(at).as_str()
                    )
                    .to_string(),
                    None => t!("api.oauth_token_ok").to_string(),
                },
                None => t!("api.oauth_token_none").to_string(),
            };
            rows.push(
                row([
                    button(t!("api.oauth_get"), get.to_string())
                        .icon("key-round")
                        .with_label()
                        .button_style(ButtonStyle::Primary),
                    ghost(t!("api.oauth_forget"), forget.to_string()),
                    muted(state),
                ])
                .spacing(8.0),
            );
        }
        AuthKind::AwsSigV4 => {
            rows.push(f(
                "access_key",
                &a.access_key,
                t!("api.aws_access_key").to_string(),
            ));
            rows.push(
                f(
                    "secret_key",
                    &a.secret_key,
                    t!("api.aws_secret_key").to_string(),
                )
                .secret(),
            );
            rows.push(
                f(
                    "session_token",
                    &a.session_token,
                    t!("api.aws_session_token").to_string(),
                )
                .secret(),
            );
            rows.push(
                row([
                    f("region", &a.region, "eu-west-1".to_string()),
                    f("service", &a.service, "execute-api".to_string()),
                ])
                .spacing(6.0),
            );
        }
        AuthKind::Jwt => {
            let current = if a.jwt_alg.is_empty() {
                "HS256"
            } else {
                a.jwt_alg.as_str()
            };
            rows.push(select(
                format!("{prefix}:jwt_alg"),
                JWT_ALGS.iter().map(|s| s.to_string()),
                Some(current.to_string()),
            ));
            rows.push(
                f(
                    "jwt_secret",
                    &a.jwt_secret,
                    t!("api.jwt_secret").to_string(),
                )
                .secret(),
            );
            rows.push(muted(t!("api.jwt_payload")));
            rows.push(
                editor(format!("{prefix}:jwt_payload"), &a.jwt_payload, "json").height(120.0),
            );
        }
    }
    rows.push(muted(t!("api.auth_variables")));
    rows
}

fn environments(api: &Api) -> Node {
    let editing = api.editing_env.and_then(|id| api.environment(id));
    // At the left the environments (a row's id is its name), at the right its variables.
    let list_of = column([
        list(
            "edit_env",
            api.environments
                .iter()
                .map(|e| item(e.name.clone(), e.name.clone())),
        )
        .selected(editing.map(|e| e.name.clone()).unwrap_or_default()),
        ghost(format!("+ {}", t!("api.new_environment")), "env_new"),
    ])
    .width(210.0)
    .spacing(6.0);
    let mut rows = Vec::new();
    let mut start = Vec::new();
    match editing {
        None => rows.push(muted(t!("api.env_none"))),
        Some(env) => {
            rows.push(input("env_name", &env.name, t!("api.name_hint")));
            if !env.vars.is_empty() {
                rows.push(row([
                    text(t!("api.variable")).style(TextStyle::Caption),
                    fill(),
                    text(t!("api.col_value")).style(TextStyle::Caption),
                    fill(),
                    text(t!("api.secret")).style(TextStyle::Caption),
                ]));
            }
            for (i, v) in env.vars.iter().enumerate() {
                let mut value = input(format!("var_value:{i}"), &v.value, t!("api.value"));
                if v.secret {
                    value = value.secret().icon("key-round");
                }
                rows.push(
                    row([
                        checkbox(format!("var_on:{i}"), "", v.enabled),
                        input(format!("var_key:{i}"), &v.key, t!("api.key")),
                        value,
                        checkbox(format!("var_secret:{i}"), "", v.secret),
                        ghost("×", format!("var_del:{i}")),
                    ])
                    .spacing(6.0),
                );
            }
            rows.push(ghost(format!("+ {}", t!("api.add_variable")), "var_add"));
            rows.push(muted(t!("api.env_hint")));
            start = vec![
                ghost(t!("api.duplicate"), "env_dup")
                    .icon("copy")
                    .with_label(),
                ghost(t!("api.export"), "env_export")
                    .icon("upload")
                    .with_label(),
                button(t!("api.delete"), "env_del")
                    .icon("trash-2")
                    .with_label()
                    .button_style(ButtonStyle::Danger),
            ];
        }
    }
    column([
        row([list_of, column(rows).spacing(8.0)]).spacing(16.0),
        footer(
            start,
            [button(t!("api.close"), "dialog_cancel").button_style(ButtonStyle::Primary)],
        ),
    ])
    .spacing(8.0)
}

// ─── A tab of a request ──────────────────────────────────────────────────

fn table(name: &str, pairs: &[Pair]) -> Node {
    let mut rows: Vec<Node> = pairs
        .iter()
        .enumerate()
        .map(|(i, p)| {
            row([
                checkbox(format!("pon:{name}:{i}"), "", p.enabled),
                input(format!("pk:{name}:{i}"), &p.key, t!("api.key")),
                input(format!("pv:{name}:{i}"), &p.value, t!("api.value")),
                ghost("×", format!("pdel:{name}:{i}")),
            ])
            .spacing(6.0)
        })
        .collect();
    if !pairs.is_empty() {
        rows.insert(
            0,
            row([
                text(t!("api.col_name")).style(TextStyle::Caption),
                fill(),
                text(t!("api.col_value")).style(TextStyle::Caption),
                fill(),
            ]),
        );
    }
    rows.push(ghost(
        format!("+ {}", t!("api.add")),
        format!("padd:{name}"),
    ));
    column(rows).spacing(4.0)
}

fn request_part(api: &Api, tab: &ReqTab) -> Node {
    let r = &tab.request;
    match tab.section {
        ReqSection::Params => table("params", &r.params),
        ReqSection::Headers => column([
            table("headers", &r.headers),
            select("preset", PRESETS.iter().map(|s| s.to_string()), None)
                .placeholder(t!("api.common_header")),
        ])
        .spacing(6.0),
        ReqSection::Body => {
            let kinds = body_kinds();
            let current = kinds
                .iter()
                .find(|(k, _)| *k == r.body.kind)
                .map(|(_, l)| l.clone());
            let content_type = match r.body.kind {
                BodyKind::None | BodyKind::File => None,
                BodyKind::Json | BodyKind::GraphQl => Some("application/json"),
                BodyKind::Text => Some("text/plain"),
                BodyKind::Form => Some("application/x-www-form-urlencoded"),
                BodyKind::Multipart => Some("multipart/form-data"),
            };
            let mut pick = vec![select(
                "body_kind",
                kinds.into_iter().map(|(_, l)| l),
                current,
            )];
            if let Some(ct) = content_type {
                pick.push(muted(t!("api.sent_as", ct = ct)));
            }
            let mut rows = vec![row(pick).spacing(10.0)];
            if r.body.kind != BodyKind::None && !r.method.has_body() {
                rows.push(muted(t!("api.body_ignored", method = r.method.as_str())));
            }
            match r.body.kind {
                BodyKind::None => rows.push(muted(t!("api.body_none_hint"))),
                BodyKind::Json | BodyKind::Text => {
                    let json = r.body.kind == BodyKind::Json;
                    rows.push(
                        editor("body", &r.body.text, if json { "json" } else { "" })
                            .height(260.0)
                            .with_completion(),
                    );
                    if json {
                        let valid = serde_json::from_str::<serde_json::Value>(&r.body.text).is_ok();
                        rows.push(
                            button(t!("api.format_json"), "body_format")
                                .icon("sparkles")
                                .with_label()
                                .enabled(valid),
                        );
                    }
                }
                BodyKind::GraphQl => {
                    rows.push(muted(t!("api.graphql_hint")));
                    rows.push(editor("body", &r.body.text, "graphql").height(200.0));
                    rows.push(text(t!("api.graphql_variables")).style(TextStyle::Bold));
                    rows.push(editor("gql_vars", &r.body.variables, "json").height(100.0));
                    let mut tools = vec![button(t!("api.graphql_schema"), "gql_schema")
                        .icon("refresh-cw")
                        .with_label()
                        .enabled(!r.url.trim().is_empty() && !tab.sending)];
                    if !tab.schema.is_empty() {
                        tools.push(muted(t!("api.graphql_fields", n = tab.schema.len())));
                    }
                    rows.push(row(tools).spacing(8.0));
                    if !tab.schema.is_empty() {
                        rows.push(scroll(list(
                            "gql_fields",
                            tab.schema
                                .iter()
                                .enumerate()
                                .map(|(i, e)| item(i.to_string(), e.label.clone())),
                        )));
                    }
                }
                BodyKind::Form => rows.push(table("form", &r.body.form)),
                BodyKind::Multipart => {
                    rows.push(muted(t!("api.body_multipart_hint")));
                    rows.push(table("form", &r.body.form));
                }
                BodyKind::File => rows.push(
                    row([
                        button(t!("api.choose_file"), "body_file"),
                        text(r.body.file.clone()).style(TextStyle::Mono),
                    ])
                    .spacing(8.0),
                ),
            }
            column(rows).spacing(6.0)
        }
        ReqSection::Auth => {
            let kinds = auth_kinds();
            let current = kinds
                .iter()
                .find(|(k, _)| *k == r.auth.kind)
                .map(|(_, l)| l.clone());
            let mut rows = vec![select(
                "auth_kind",
                kinds.into_iter().map(|(_, l)| l),
                current,
            )];
            rows.extend(auth_fields("au", &r.auth, "oauth_get", "oauth_forget"));
            column(rows).spacing(6.0)
        }
        ReqSection::Scripts => column([
            text(t!("api.script_pre")).style(TextStyle::Bold),
            editor("pre_script", &r.pre_script, "rust").height(160.0),
            text(t!("api.script_post")).style(TextStyle::Bold),
            editor("post_script", &r.post_script, "rust").height(160.0),
            muted(t!("api.script_hint")),
        ])
        .spacing(6.0),
        ReqSection::Code => {
            let current = tab
                .code_language
                .clone()
                .unwrap_or_else(|| codegen::LANGUAGES[0].to_string());
            let job = api.job_for(&tab.request, tab.origin);
            let code = codegen::generate(&current, &job.request.resolve(&job.vars));
            column([
                row([
                    select(
                        "code_language",
                        codegen::LANGUAGES.iter().map(|s| s.to_string()),
                        Some(current),
                    ),
                    ghost(t!("api.copy"), "copy_code"),
                ])
                .spacing(8.0),
                editor("code", &code, "").read_only().height(320.0),
            ])
            .spacing(6.0)
        }
        ReqSection::Settings => {
            let s = &r.settings;
            column([
                row([
                    text(t!("api.timeout")),
                    input("timeout", s.timeout_secs.to_string(), "30"),
                    muted(t!("api.timeout_hint")),
                ])
                .spacing(8.0),
                checkbox("redirects", t!("api.redirects"), s.follow_redirects),
                checkbox("verify_tls", t!("api.verify_tls"), s.verify_tls),
            ])
            .spacing(6.0)
        }
        ReqSection::Tests => {
            let sources: Vec<String> = CheckSource::ALL.iter().map(|s| s.to_string()).collect();
            let ops: Vec<String> = CheckOp::ALL.iter().map(|o| o.to_string()).collect();
            let froms: Vec<String> = ExtractSource::ALL.iter().map(|s| s.to_string()).collect();
            let mut rows = vec![text(t!("api.checks_title")).style(TextStyle::Bold)];
            for (i, c) in r.checks.iter().enumerate() {
                rows.push(
                    row([
                        checkbox(format!("ck_on:{i}"), "", c.enabled),
                        select(
                            format!("ck_src:{i}"),
                            sources.clone(),
                            Some(c.source.to_string()),
                        ),
                        input(format!("ck_name:{i}"), &c.name, t!("api.check_name")),
                        select(format!("ck_op:{i}"), ops.clone(), Some(c.op.to_string())),
                        input(format!("ck_exp:{i}"), &c.expected, t!("api.expected")),
                        ghost("×", format!("ck_del:{i}")),
                    ])
                    .spacing(6.0),
                );
            }
            rows.push(ghost(format!("+ {}", t!("api.add_check")), "ck_add"));
            rows.push(text(t!("api.extracts_title")).style(TextStyle::Bold));
            for (i, e) in r.extracts.iter().enumerate() {
                rows.push(
                    row([
                        checkbox(format!("ex_on:{i}"), "", e.enabled),
                        input(format!("ex_var:{i}"), &e.variable, t!("api.var_name")),
                        select(
                            format!("ex_from:{i}"),
                            froms.clone(),
                            Some(e.source.to_string()),
                        ),
                        input(format!("ex_path:{i}"), &e.path, t!("api.extract_path")),
                        ghost("×", format!("ex_del:{i}")),
                    ])
                    .spacing(6.0),
                );
            }
            rows.push(ghost(format!("+ {}", t!("api.add_extract")), "ex_add"));
            let _ = api;
            column(rows).spacing(6.0)
        }
    }
}

/// A connection of WebSocket: its log and the box to write in.
fn socket_part(tab: &ReqTab) -> Option<Node> {
    let session = tab.socket.as_ref()?;
    let open = session.status() == socket::Status::Open;
    let lines = session.lines();
    let (code, reason, headers) = &session.handshake;
    let mut head = vec![row([badge(format!("{code} {reason}"), Tone::Good), fill()]).spacing(8.0)];
    head.push(
        tabs(
            "rsec",
            [
                item("body", t!("api.body").to_string()),
                item(
                    "headers",
                    if headers.is_empty() {
                        t!("api.headers").to_string()
                    } else {
                        format!("{} {}", t!("api.headers"), headers.len())
                    },
                ),
            ],
        )
        .selected(match tab.resp_section {
            RespSection::Headers => "headers",
            _ => "body",
        }),
    );
    if tab.resp_section == RespSection::Headers {
        let (bar, table) = headers_table(tab, headers);
        return Some(column([column(head).spacing(6.0), bar, scroll(table)]).spacing(6.0));
    }
    let mut rows = vec![row([
        badge(
            if open {
                t!("api.ws_open")
            } else {
                t!("api.ws_closed")
            },
            if open { Tone::Good } else { Tone::Quiet },
        ),
        muted(t!("api.ws_messages", n = lines.len())),
        ghost(t!("api.ws_disconnect"), "ws_close").enabled(open),
        ghost(t!("api.ws_clear"), "ws_clear"),
    ])
    .spacing(8.0)];
    rows.push(
        row([
            input("ws_message", &tab.message, t!("api.ws_message_hint")).on_submit("ws_send"),
            button(t!("api.send"), "ws_send")
                .icon("play")
                .with_label()
                .button_style(ButtonStyle::Primary)
                .enabled(open),
        ])
        .spacing(6.0),
    );
    let log: Vec<String> = lines
        .iter()
        .map(|l| {
            let arrow = if l.event {
                "•"
            } else if l.incoming {
                "↓"
            } else {
                "↑"
            };
            format!("{:>6} ms {arrow} {}", l.at_ms, l.text)
        })
        .collect();
    rows.push(
        editor("ws_log", log.join("\n"), "")
            .read_only()
            .height(320.0),
    );
    Some(column([column(head).spacing(6.0), scroll(column(rows).spacing(6.0))]).spacing(6.0))
}

fn diff_node(patch: String) -> Node {
    diff("resp_diff", patch)
}

/// One phase of a request as a bar on a track: it starts `start` ms into
/// `total` and lasts `len` ms (a thin mark when it is shorter than a pixel).
fn phase_bar(start: u64, len: u64, total: u64, color: &str) -> String {
    let at = 600.0 * start as f64 / total as f64;
    let width = (600.0 * len as f64 / total as f64).max(if len > 0 { 6.0 } else { 3.0 });
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 600 10\" preserveAspectRatio=\"none\">\
<rect width=\"600\" height=\"10\" rx=\"5\" fill=\"#2a2d34\"/>\
<rect x=\"{at:.1}\" width=\"{width:.1}\" height=\"10\" rx=\"5\" fill=\"{color}\"/></svg>"
    )
}

/// A table of pairs (a name, a value in a fixed-width font), without a margin
/// of numbers, as high as its rows up to a limit.
fn pairs_grid(
    id: &str,
    titles: (String, String),
    pairs: &[(String, String)],
    selection: Option<GridSelection>,
) -> Grid {
    let mut table = grid(
        id,
        [
            GridColumn {
                name: titles.0,
                width: Some(260.0),
                ..GridColumn::default()
            },
            GridColumn {
                name: titles.1,
                width: Some(560.0),
                mono: true,
                ..GridColumn::default()
            },
        ],
        pairs.iter().map(|(k, v)| GridRow {
            cells: vec![
                GridCell {
                    text: k.clone(),
                    ..GridCell::default()
                },
                GridCell {
                    text: v.clone(),
                    ..GridCell::default()
                },
            ],
            ..GridRow::default()
        }),
    );
    table.plain = true;
    table.selection = selection;
    table.height = Some((34.0 + 28.0 * pairs.len() as f32).min(420.0));
    table
}

/// The headers of an answer (or of a handshake): the bar with a filter and
/// a copy of all of them (it stays in place), and the table under it (what
/// a right click copies on each row).
fn headers_table(tab: &ReqTab, headers: &[(String, String)]) -> (Node, Node) {
    let shown = visible_headers(headers, &tab.hdr_filter);
    let bar = row([
        input("hdr_filter", &tab.hdr_filter, t!("api.hdr_filter")).icon("search"),
        button(t!("api.hdr_copy_all"), "hdr_copy_all")
            .icon("copy")
            .with_label()
            .button_style(ButtonStyle::Outline),
        muted(t!("api.hdr_count", n = headers.len())),
    ])
    .spacing(8.0);
    if shown.is_empty() {
        return (bar, muted(t!("api.hdr_none")));
    }
    let mut table = pairs_grid(
        "resp_headers",
        (
            t!("api.hdr_name").to_string(),
            t!("api.col_value").to_string(),
        ),
        &shown,
        tab.hdr_sel,
    );
    table.menu = grouped(vec![
        vec![
            MenuItem::new(t!("api.hdr_copy_value"), "hdr_copy_value").icon("copy"),
            MenuItem::new(t!("api.hdr_copy_name"), "hdr_copy_name").icon("copy"),
            MenuItem::new(t!("api.hdr_copy_pair"), "hdr_copy_pair").icon("copy"),
        ],
        vec![MenuItem::new(t!("api.hdr_copy_every"), "hdr_copy_all").icon("clipboard")],
    ]);
    (bar, Node::Grid(Box::new(table)))
}

/// The headers the answer tab shows: those of the answer, or of the
/// handshake of a WebSocket.
pub fn headers_of(tab: &ReqTab) -> Vec<(String, String)> {
    match (&tab.socket, &tab.response) {
        (Some(session), _) => session.handshake.2.clone(),
        (None, Some(view)) => view.response.headers.clone(),
        _ => Vec::new(),
    }
}

/// The headers of an answer that hold the filter, in its order.
pub fn visible_headers(headers: &[(String, String)], filter: &str) -> Vec<(String, String)> {
    let needle = filter.trim().to_lowercase();
    headers
        .iter()
        .filter(|(k, v)| {
            needle.is_empty()
                || k.to_lowercase().contains(&needle)
                || v.to_lowercase().contains(&needle)
        })
        .cloned()
        .collect()
}

fn response_part(tab: &ReqTab) -> Node {
    if let Some(socket) = socket_part(tab) {
        return socket;
    }
    if tab.sending {
        // A stream shows what came while it goes on.
        if let Some(stream) = &tab.stream {
            return scroll(
                column([
                    row([
                        text(format!("{} {}", stream.status, stream.reason)).style(TextStyle::Bold),
                        muted(t!(
                            "api.stream_events",
                            n = stream.events(),
                            size = size(stream.body.len())
                        )),
                    ])
                    .spacing(10.0),
                    editor("stream", stream.text(), "")
                        .read_only()
                        .height(360.0),
                ])
                .spacing(6.0),
            );
        }
        return muted(t!("api.sending"));
    }
    let mut rows = Vec::new();
    if let Some(e) = &tab.error {
        rows.push(
            text(e.clone())
                .style(TextStyle::Error)
                .icon("triangle-alert"),
        );
        rows.push(muted(t!("api.error_advice")));
    }
    if let Some(n) = &tab.notice {
        rows.push(muted(n.clone()));
    }
    let Some(view) = &tab.response else {
        if tab.error.is_none() {
            rows.push(
                text(t!("api.no_response"))
                    .style(TextStyle::Muted)
                    .icon("play"),
            );
        }
        return scroll(column(rows).spacing(6.0));
    };
    let r = &view.response;
    let label = format!("{} {}", r.status, r.reason);
    let pill = match http::class_of(r.status) {
        Class::Success => badge(label, Tone::Good),
        Class::Redirect | Class::Info => badge(label, Tone::Info),
        Class::ClientError => badge(label, Tone::Warn),
        _ => badge(label, Tone::Danger),
    };
    rows.push(
        row([
            pill,
            muted(format!("{} ms", r.ms)),
            muted(size(r.body.len())),
            muted(r.version.to_string()),
            fill(),
            ghost(t!("api.copy"), "copy_body").icon("copy"),
            ghost(t!("api.save_body"), "save_body").icon("save"),
        ])
        .spacing(10.0),
    );
    let passed = view.outcomes.iter().filter(|o| o.passed).count();
    let tests_label = if view.outcomes.is_empty() {
        t!("api.tests").to_string()
    } else {
        format!("{} {passed}/{}", t!("api.tests"), view.outcomes.len())
    };
    // A count only when there is something to count.
    let counted = |label: String, n: usize| {
        if n == 0 {
            label
        } else {
            format!("{label} {n}")
        }
    };
    rows.push(
        tabs(
            "rsec",
            [
                item("body", t!("api.body").to_string()),
                item(
                    "headers",
                    counted(t!("api.headers").to_string(), r.headers.len()),
                ),
                item(
                    "cookies",
                    counted(t!("api.cookies").to_string(), r.cookies.len()),
                ),
                item("tests", tests_label),
                item("timing", t!("api.timing").to_string()),
                item(
                    "console",
                    counted(t!("api.console").to_string(), view.logs.len()),
                ),
                item("diff", t!("api.diff").to_string()),
                item(
                    "examples",
                    counted(t!("api.examples").to_string(), tab.request.examples.len()),
                ),
            ],
        )
        .selected(match tab.resp_section {
            RespSection::Body => "body",
            RespSection::Headers => "headers",
            RespSection::Cookies => "cookies",
            RespSection::Tests => "tests",
            RespSection::Timing => "timing",
            RespSection::Console => "console",
            RespSection::Diff => "diff",
            RespSection::Examples => "examples",
        }),
    );
    // What is above and with the tabs stays in place; what is under scrolls.
    let mut fixed = rows.len();
    match tab.resp_section {
        RespSection::Body => {
            let mut tools = vec![];
            if view.pretty.is_some() {
                tools.push(checkbox("pretty", t!("api.pretty"), view.show_pretty));
            }
            // Enter goes to the next match.
            tools.push(
                input("resp_search", &view.search, t!("api.search"))
                    .icon("search")
                    .on_submit("resp_search_next"),
            );
            if !view.search.is_empty() {
                tools.push(muted(t!("api.matches", n = view.matches())));
            }
            rows.push(row(tools).spacing(6.0));
            fixed = rows.len();
            if r.truncated {
                rows.push(muted(t!("api.truncated", size = size(http::MAX_BODY))));
            }
            if view.kind == http::Kind::Binary {
                rows.push(muted(t!("api.binary", size = size(r.body.len()))));
            } else {
                if view.cut {
                    rows.push(muted(t!("api.cut", size = size(crate::state::MAX_SHOWN))));
                }
                let mut body = editor("resp", &view.shown, view.language()).read_only();
                if let Some((start, end)) = view.found {
                    let at = |offset| {
                        let (line, column) = crate::state::position_of(&view.shown, offset);
                        EditorPos { line, column }
                    };
                    body = body.selection(EditorSelection {
                        anchor: at(start),
                        cursor: at(end),
                    });
                }
                rows.push(body);
            }
        }
        RespSection::Headers => {
            let (bar, table) = headers_table(tab, &r.headers);
            rows.push(bar);
            fixed = rows.len();
            rows.push(table);
        }
        RespSection::Cookies => {
            if r.cookies.is_empty() {
                rows.push(muted(t!("api.no_cookies")));
            } else {
                let pairs: Vec<(String, String)> = r
                    .cookies
                    .iter()
                    .map(|c| (c.name.clone(), c.value.clone()))
                    .collect();
                rows.push(Node::Grid(Box::new(pairs_grid(
                    "resp_cookies",
                    (
                        t!("api.cookie_name").to_string(),
                        t!("api.col_value").to_string(),
                    ),
                    &pairs,
                    tab.hdr_sel,
                ))));
            }
        }
        RespSection::Timing => {
            let t = r.timing;
            // Each phase is a bar on its own track, set where it starts in the whole.
            let total = [t.dns.unwrap_or(0), t.connect, t.wait, t.download]
                .iter()
                .sum::<u64>()
                .max(1);
            let mut start = 0;
            let mut line = |label: String, ms: String, len: u64, color: &str| {
                rows.push(
                    row([
                        column([text(label).style(TextStyle::Bold)]).width(190.0),
                        image(phase_bar(start, len, total, color)).height(10.0),
                        column([text(ms).style(TextStyle::Mono)]).width(70.0),
                    ])
                    .spacing(10.0),
                );
                start += len;
            };
            line(
                t!("api.timing_dns").to_string(),
                t.dns.map_or("—".to_string(), |ms| format!("{ms} ms")),
                t.dns.unwrap_or(0),
                "#8b7bd8",
            );
            line(
                t!("api.timing_connect").to_string(),
                format!("{} ms", t.connect),
                t.connect,
                "#4aa3df",
            );
            line(
                t!("api.timing_wait").to_string(),
                format!("{} ms", t.wait),
                t.wait,
                "#4aa3df",
            );
            line(
                t!("api.timing_download").to_string(),
                format!("{} ms", t.download),
                t.download,
                "#4aa3df",
            );
            // The whole, in the accent color.
            rows.push(
                row([
                    column([text(t!("api.timing_total")).style(TextStyle::Bold)]).width(190.0),
                    image(phase_bar(0, total, total, "#e8956a")).height(10.0),
                    column([text(format!("{} ms", r.ms)).style(TextStyle::Mono)]).width(70.0),
                ])
                .spacing(10.0),
            );
            rows.push(text(t!("api.redirects_title")).style(TextStyle::Bold));
            if r.chain.is_empty() {
                rows.push(muted(t!("api.redirects_none")));
            }
            for hop in &r.chain {
                rows.push(
                    text(format!("{} {} → {}", hop.status, hop.url, hop.location))
                        .style(TextStyle::Mono),
                );
            }
            if !r.url.is_empty() {
                rows.push(muted(t!("api.final_url", url = r.url.as_str())));
            }
        }
        RespSection::Console => {
            if view.logs.is_empty() {
                rows.push(muted(t!("api.console_none")));
            }
            for l in &view.logs {
                rows.push(text(l.clone()).style(TextStyle::Mono));
            }
        }
        RespSection::Diff => {
            // What the answer is compared with: the one before, or an example.
            let mut options: Vec<String> = Vec::new();
            if tab.previous.is_some() {
                options.push(t!("api.diff_previous").to_string());
            }
            options.extend(tab.request.examples.iter().map(|e| e.name.clone()));
            if options.is_empty() {
                rows.push(muted(t!("api.diff_none")));
            } else {
                let current = tab
                    .compare
                    .clone()
                    .filter(|c| options.contains(c))
                    .unwrap_or_else(|| options[0].clone());
                rows.push(select("diff_with", options.clone(), Some(current.clone())));
                let before = if Some(&current) == options.first().filter(|_| tab.previous.is_some())
                {
                    tab.previous.as_ref().map(|p| p.body.clone())
                } else {
                    tab.request
                        .examples
                        .iter()
                        .find(|e| e.name == current)
                        .map(|e| e.body.clone())
                };
                let pretty = |t: &str| {
                    serde_json::from_str::<serde_json::Value>(t)
                        .ok()
                        .and_then(|v| serde_json::to_string_pretty(&v).ok())
                        .unwrap_or_else(|| t.to_string())
                };
                if let Some(before) = before {
                    let (before, after) = (pretty(&before), pretty(&view.text()));
                    let patch = diff::unified(&before, &after, &current, &t!("api.diff_now"));
                    if patch.is_empty() {
                        rows.push(muted(t!("api.diff_same")));
                    } else {
                        let (added, removed) = diff::counts(&before, &after);
                        rows.push(muted(t!(
                            "api.diff_counts",
                            added = added,
                            removed = removed
                        )));
                        rows.push(self::diff_node(patch));
                    }
                }
            }
        }
        RespSection::Examples => {
            rows.push(
                row([
                    button(t!("api.example_save"), "example_save")
                        .icon("save")
                        .with_label(),
                    muted(t!("api.example_hint")),
                ])
                .spacing(8.0),
            );
            for (i, e) in tab.request.examples.iter().enumerate() {
                rows.push(
                    row([
                        text(format!("{} · {}", e.status, e.name)).style(TextStyle::Bold),
                        muted(size(e.body.len())),
                        ghost(t!("api.example_compare"), format!("example_diff:{i}")),
                        ghost("×", format!("example_del:{i}")),
                    ])
                    .spacing(8.0),
                );
            }
        }
        RespSection::Tests => {
            if view.outcomes.is_empty() {
                rows.push(muted(t!("api.tests_none")));
            }
            for o in &view.outcomes {
                if o.passed {
                    rows.push(row([badge("✓", Tone::Good), text(o.label.clone())]).spacing(8.0));
                } else {
                    let line = if o.actual.is_empty() {
                        format!("✗ {}", o.label)
                    } else {
                        format!("✗ {} — {}", o.label, o.actual)
                    };
                    rows.push(text(line).style(TextStyle::Error));
                }
            }
        }
    }
    let content = rows.split_off(fixed);
    column([
        column(rows).spacing(6.0),
        scroll(column(content).spacing(6.0)),
    ])
    .spacing(6.0)
}

pub fn tab(api: &Api, tab: &ReqTab) -> Node {
    let r = &tab.request;
    let methods: Vec<String> = Method::ALL.iter().map(|m| m.as_str().to_string()).collect();
    let has_url = !r.url.trim().is_empty();
    let mut head = vec![
        input("name", &r.name, t!("api.name_hint")),
        // Nothing to keep or to copy until there is an address.
        ghost(t!("api.save"), "save")
            .icon("save")
            .with_label()
            .enabled(has_url),
        ghost(t!("api.copy_curl"), "copy_curl")
            .icon("terminal")
            .tooltip(t!("api.copy_curl"))
            .enabled(has_url),
    ];
    // A request not kept yet goes to a collection to choose.
    if tab.origin.is_none() && !api.collections.is_empty() {
        let names: Vec<String> = api.collections.iter().map(|c| c.name.clone()).collect();
        let target = tab
            .save_target
            .and_then(|id| api.collection(id))
            .or_else(|| api.collections.first())
            .map(|c| c.name.clone());
        head.push(select("save_target", names, target));
    }
    let send = if tab.sending {
        button(t!("api.cancel"), "cancel")
            .icon("x")
            .with_label()
            .button_style(ButtonStyle::Danger)
    } else {
        button(t!("api.send"), "send")
            .icon("play")
            .with_label()
            .button_style(ButtonStyle::Primary)
            .enabled(has_url)
    };
    let job = api.job_for(r, tab.origin);
    let missing = job.request.missing(&job.vars);
    let mut rows = vec![
        row(head).spacing(6.0),
        row([
            select("method", methods, Some(r.method.as_str().to_string()))
                .tone(method_tone(r.method)),
            // A field of one line that offers the `{{variables}}` (Ctrl+Space).
            editor("url", &r.url, "")
                .one_line("https://api.example.com/items")
                .on_submit("send")
                .with_completion(),
            send,
        ])
        .spacing(6.0),
    ];
    if !missing.is_empty() {
        rows.push(muted(t!(
            "api.missing_vars",
            names = missing.join(", ").as_str()
        )));
    }
    // A count only when there is something to count, a dot when it is filled.
    let counted = |label: String, n: usize| {
        if n == 0 {
            label
        } else {
            format!("{label} {n}")
        }
    };
    let dotted = |id: &str, label: String, filled: bool| {
        let it = item(id, label);
        if filled {
            it.detail("●")
        } else {
            it
        }
    };
    let sections = tabs(
        "sec",
        [
            item(
                "params",
                counted(
                    t!("api.params").to_string(),
                    r.params.iter().filter(|p| p.enabled).count(),
                ),
            ),
            item(
                "headers",
                counted(
                    t!("api.headers").to_string(),
                    r.headers.iter().filter(|p| p.enabled).count(),
                ),
            ),
            dotted(
                "body",
                t!("api.body").to_string(),
                r.body.kind != BodyKind::None,
            ),
            dotted(
                "auth",
                t!("api.auth").to_string(),
                r.auth.kind != AuthKind::None,
            ),
            item("settings", t!("api.settings").to_string()),
            item(
                "tests",
                counted(
                    t!("api.tests").to_string(),
                    r.checks.iter().filter(|c| c.enabled).count()
                        + r.extracts.iter().filter(|e| e.enabled).count(),
                ),
            ),
            dotted(
                "scripts",
                t!("api.script").to_string(),
                !r.pre_script.trim().is_empty() || !r.post_script.trim().is_empty(),
            ),
            item("code", t!("api.code").to_string()),
        ],
    )
    .selected(match tab.section {
        ReqSection::Params => "params",
        ReqSection::Headers => "headers",
        ReqSection::Body => "body",
        ReqSection::Auth => "auth",
        ReqSection::Settings => "settings",
        ReqSection::Tests => "tests",
        ReqSection::Scripts => "scripts",
        ReqSection::Code => "code",
    });
    rows.push(sections);
    // The request above, the answer below: each scrolls alone and the handle
    // between them moves. (The plugin does not know the width of the panel, so
    // no side by side.)
    // The title, the address and the tabs stay in place: only what is under
    // the tabs scrolls.
    rows.push(scroll(request_part(api, tab)));
    split_vertical(column(rows).spacing(8.0), response_part(tab), 0.45).resizable("request_split")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_is_headed_by_what_it_reports() {
        let api = Api::load();
        let dialog = Dialog::Report("Results".into(), vec!["ok".into()]);
        let drawn = serde_json::to_string(&dialog_view(&api, &dialog)).unwrap();
        // The title is the window's; the lines are the body.
        assert_eq!(window_head(&api, &dialog).0, "Results");
        assert!(drawn.contains("\"ok\""), "{drawn}");
        assert!(!drawn.contains("\"Import\""), "{drawn}");
    }

    #[test]
    fn the_rows_of_the_tree_have_their_actions_in_a_context_menu() {
        use crate::api::model::Folder;
        let mut api = Api::load();
        let mut request = crate::api::model::Request::new("users");
        request.id = 3;
        let rid = request.id;
        api.collections = vec![Collection {
            id: 1,
            name: "Shop".into(),
            items: vec![
                Item::Folder(Folder {
                    id: 2,
                    name: "Admin".into(),
                    items: vec![],
                    ..Folder::default()
                }),
                Item::Request(request),
            ],
            ..Collection::default()
        }];
        api.open.insert(1);
        let json = serde_json::to_value(panel(&api)).unwrap().to_string();
        let menu_of = |id: &str| -> Vec<String> {
            let node: serde_json::Value = serde_json::from_str(&json).unwrap();
            fn find(v: &serde_json::Value, id: &str) -> Option<serde_json::Value> {
                if v["id"] == id {
                    return Some(v["menu"].clone());
                }
                match v {
                    serde_json::Value::Object(m) => m.values().find_map(|v| find(v, id)),
                    serde_json::Value::Array(l) => l.iter().find_map(|v| find(v, id)),
                    _ => None,
                }
            }
            find(&node, id)
                .and_then(|m| m.as_array().cloned())
                .unwrap_or_default()
                .iter()
                .map(|i| i["action"].as_str().unwrap_or_default().to_string())
                .collect()
        };
        let collection = menu_of("c:1:0");
        assert!(
            collection.contains(&"run_setup".to_string())
                && collection.contains(&"export".to_string())
        );
        let folder = menu_of("f:1:2");
        assert!(
            folder.contains(&"new_in".to_string()) && !folder.contains(&"cancel_run".to_string())
        );
        let request = menu_of(&format!("r:1:{rid}"));
        assert!(
            request.contains(&"duplicate".to_string()) && request.contains(&"delete".to_string())
        );
        assert!(!request.contains(&"new_in".to_string()));
        // No more buttons for what is picked.
        assert!(!json.contains("\"action\":\"rename\",\"label\""));
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(size(12), "12 B");
        assert_eq!(size(2048), "2.0 KB");
        assert_eq!(size(3 * 1024 * 1024), "3.0 MB");
    }

    /// The `enabled` of the button with this action, in a drawn node.
    fn enabled_of(node: &Node, action: &str) -> Option<bool> {
        fn find(v: &serde_json::Value, action: &str) -> Option<bool> {
            if v["action"] == action {
                return Some(v.get("enabled").and_then(|e| e.as_bool()).unwrap_or(true));
            }
            match v {
                serde_json::Value::Object(m) => m.values().find_map(|c| find(c, action)),
                serde_json::Value::Array(a) => a.iter().find_map(|c| find(c, action)),
                _ => None,
            }
        }
        find(&serde_json::to_value(node).unwrap(), action)
    }

    #[test]
    fn a_request_without_an_address_cannot_be_sent_kept_or_copied() {
        let api = Api::load();
        let mut blank = ReqTab::new(crate::api::model::Request::new(""), None);
        let page = tab(&api, &blank);
        for action in ["send", "save", "copy_curl"] {
            assert_eq!(enabled_of(&page, action), Some(false), "{action}");
        }
        blank.request.url = "https://example.com".into();
        let page = tab(&api, &blank);
        for action in ["send", "save", "copy_curl"] {
            assert_eq!(enabled_of(&page, action), Some(true), "{action}");
        }
    }

    #[test]
    fn the_tools_of_the_panel_are_one_row_and_a_menu_of_what_is_added() {
        let api = Api::load();
        let json = serde_json::to_string(&panel(&api)).unwrap();
        // The row: environment, settings, cookies, and the menu "+".
        for action in ["envs", "cookies"] {
            assert!(
                json.contains(&format!("\"action\":\"{action}\"")),
                "{action}"
            );
        }
        for icon in ["sliders-horizontal", "plus", "search"] {
            assert!(json.contains(&format!("\"icon\":\"{icon}\"")), "{icon}");
        }
        // What is added is in the menu: one group to create, one to import.
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        fn find<'a>(v: &'a serde_json::Value, id: &str) -> Option<&'a serde_json::Value> {
            if v["menu"][0]["action"] == id {
                return Some(v);
            }
            match v {
                serde_json::Value::Object(m) => m.values().find_map(|c| find(c, id)),
                serde_json::Value::Array(a) => a.iter().find_map(|c| find(c, id)),
                _ => None,
            }
        }
        let menu = find(&value, "new_request").unwrap()["menu"]
            .as_array()
            .unwrap()
            .clone();
        let actions: Vec<&str> = menu
            .iter()
            .map(|m| m["action"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(
            actions,
            vec![
                "new_request",
                "new_folder_top",
                "new_collection",
                "",
                "import",
                "import_curl",
                "import_bruno"
            ]
        );
        assert_eq!(menu[3]["separator"], true);
        // The old rows of buttons are gone: Collections and History are tabs.
        assert!(!json.contains("side:collections") && json.contains("\"type\":\"tabs\""));
        // No pseudo-picto of characters is left.
        assert!(!json.contains("\"label\":\"▤\"") && !json.contains("\"label\":\"↓\""));
    }

    #[test]
    fn a_request_shows_its_method_in_a_color_and_the_search_goes_over_the_history() {
        use crate::api::model::Method;
        assert_eq!(method_tone(Method::Get), Tone::Good);
        assert_eq!(method_tone(Method::Post), Tone::Accent);
        assert_eq!(method_tone(Method::Put), Tone::Info);
        assert_eq!(method_tone(Method::Delete), Tone::Danger);
        let mut api = Api::load();
        let mut request = crate::api::model::Request::new("users");
        request.id = 3;
        request.method = Method::Post;
        api.collections = vec![Collection {
            id: 1,
            name: "Shop".into(),
            items: vec![Item::Request(request)],
            ..Collection::default()
        }];
        api.open.insert(1);
        let json = serde_json::to_string(&panel(&api)).unwrap();
        assert!(
            json.contains("\"badge\":{\"text\":\"POST\",\"tone\":\"accent\"}"),
            "{json}"
        );
    }

    #[test]
    fn the_search_also_filters_the_history() {
        use crate::api::store::HistoryEntry;
        let mut api = Api::load();
        api.side = Side::History;
        let entry = |title: &str, url: &str| {
            let mut r = crate::api::model::Request::new(title);
            r.url = url.into();
            HistoryEntry {
                request: r,
                ..HistoryEntry::default()
            }
        };
        api.history = vec![
            entry("alpha", "https://a.test"),
            entry("beta", "https://b.test"),
        ];
        api.filter = "beta".into();
        let json = serde_json::to_string(&panel(&api)).unwrap();
        assert!(json.contains("beta") && !json.contains("alpha"), "{json}");
        assert!(json.contains("h:1"), "the row keeps its own number");
    }

    fn drawn(node: &Node) -> String {
        serde_json::to_string(node).unwrap()
    }

    #[test]
    fn each_kind_of_sign_in_draws_its_own_fields() {
        let ids = |kind: AuthKind| {
            let auth = Auth {
                kind,
                ..Auth::default()
            };
            drawn(&column(auth_fields(
                "au",
                &auth,
                "oauth_get",
                "oauth_forget",
            )))
        };
        assert!(ids(AuthKind::Bearer).contains("au:token"));
        assert!(
            ids(AuthKind::Digest).contains("au:user") && ids(AuthKind::Digest).contains("au:pass")
        );
        let aws = ids(AuthKind::AwsSigV4);
        for id in [
            "au:access_key",
            "au:secret_key",
            "au:session_token",
            "au:region",
            "au:service",
        ] {
            assert!(aws.contains(id), "{id}");
        }
        let jwt = ids(AuthKind::Jwt);
        assert!(
            jwt.contains("au:jwt_alg")
                && jwt.contains("au:jwt_secret")
                && jwt.contains("au:jwt_payload")
        );
        let oauth = ids(AuthKind::OAuth2);
        assert!(
            oauth.contains("au:flow")
                && oauth.contains("au:token_url")
                && oauth.contains("oauth_get")
        );
        assert!(!oauth.contains("au:auth_url"), "only the code flow has one");
        let code = drawn(&column(auth_fields(
            "au",
            &Auth {
                kind: AuthKind::OAuth2,
                oauth_flow: OAuthFlow::AuthorizationCode,
                ..Auth::default()
            },
            "oauth_get",
            "oauth_forget",
        )));
        assert!(code.contains("au:auth_url") && code.contains("au:redirect"));
        // The secrets are hidden as they are typed.
        assert!(jwt.contains("\"secret\":true"));
    }

    #[test]
    fn the_new_sections_of_a_request_and_of_an_answer_are_drawn() {
        let mut api = Api::load();
        api.collections.clear();
        let mut t = ReqTab::new(crate::api::model::Request::new("r"), None);
        t.request.url = "https://x.test/a".into();
        t.request.examples.push(crate::api::model::Example {
            name: "ok".into(),
            status: 200,
            headers: vec![],
            body: "{\"a\":1}".into(),
            time: String::new(),
        });
        for (section, id) in [
            (ReqSection::Scripts, "pre_script"),
            (ReqSection::Code, "code_language"),
            (ReqSection::Auth, "auth_kind"),
        ] {
            t.section = section;
            assert!(drawn(&tab(&api, &t)).contains(id), "{id}");
        }
        t.request.body.kind = BodyKind::GraphQl;
        t.section = ReqSection::Body;
        let page = drawn(&tab(&api, &t));
        assert!(page.contains("gql_vars") && page.contains("gql_schema"));
        // The code follows the address.
        t.section = ReqSection::Code;
        assert!(drawn(&tab(&api, &t)).contains("curl"));
        t.code_language = Some("Python (requests)".into());
        assert!(drawn(&tab(&api, &t)).contains("requests.request"));
        // An answer, with its timing, its console, its diff and its examples.
        let mut response = http::Response {
            status: 200,
            reason: "OK".into(),
            body: b"{\"a\":2}".to_vec(),
            ms: 40,
            timing: http::Timing {
                dns: Some(3),
                connect: 10,
                wait: 20,
                download: 7,
            },
            chain: vec![http::Hop {
                status: 301,
                url: "http://a".into(),
                location: "http://b".into(),
            }],
            ..http::Response::default()
        };
        response.url = "http://b".into();
        let mut done = crate::state::process_plain(response);
        done.logs = vec!["hello".into()];
        t.response = Some(crate::state::ResponseView::new(done));
        t.resp_section = RespSection::Timing;
        let timing = drawn(&tab(&api, &t));
        assert!(timing.contains("3 ms") && timing.contains("301 http://a → http://b"));
        t.resp_section = RespSection::Console;
        assert!(drawn(&tab(&api, &t)).contains("hello"));
        t.resp_section = RespSection::Diff;
        let diff = drawn(&tab(&api, &t));
        assert!(
            diff.contains("resp_diff") && diff.contains("+  \\\"a\\\": 2"),
            "{diff}"
        );
        t.resp_section = RespSection::Examples;
        let examples = drawn(&tab(&api, &t));
        assert!(examples.contains("example_save") && examples.contains("example_del:0"));
    }

    #[test]
    fn a_stream_and_a_socket_are_shown_as_they_go() {
        let api = Api::load();
        let mut t = ReqTab::new(crate::api::model::Request::new("r"), None);
        t.sending = true;
        t.stream = Some(crate::state::StreamView {
            status: 200,
            reason: "OK".into(),
            body: b"data: 1\n\ndata: 2\n\n".to_vec(),
            ..Default::default()
        });
        let page = drawn(&tab(&api, &t));
        assert!(
            page.contains("data: 2") && page.contains("2 events"),
            "{page}"
        );
    }

    #[test]
    fn the_windows_of_the_new_features_are_drawn() {
        let mut api = Api::load();
        let mut request = crate::api::model::Request::new("users");
        request.id = 3;
        api.collections = vec![Collection {
            id: 1,
            name: "Shop".into(),
            items: vec![Item::Request(request)],
            ..Collection::default()
        }];
        for (dialog, expected) in [
            (
                Dialog::RunSetup {
                    collection: 1,
                    target: 0,
                },
                "run_go",
            ),
            (Dialog::Cookies, "cookie_add"),
            (Dialog::Export { collection: 1 }, "export_go"),
            (
                Dialog::Scope {
                    collection: 1,
                    id: 0,
                    section: crate::state::ScopeSection::Auth,
                },
                "sau:kind",
            ),
            (
                Dialog::Scope {
                    collection: 1,
                    id: 0,
                    section: crate::state::ScopeSection::Variables,
                },
                "sadd:svars",
            ),
            (
                Dialog::Scope {
                    collection: 1,
                    id: 0,
                    section: crate::state::ScopeSection::Scripts,
                },
                "spre",
            ),
        ] {
            assert!(
                drawn(&dialog_view(&api, &dialog)).contains(expected),
                "{expected}"
            );
        }
        // The menu of the collection offers the new actions.
        let json = drawn(&panel(&api));
        for action in ["scope", "run_setup", "mock_toggle", "export"] {
            assert!(
                json.contains(&format!("\"action\":\"{action}\"")),
                "{action}"
            );
        }
        assert!(json.contains("run_request"));
    }

    #[test]
    fn the_menus_are_in_groups_with_what_removes_last_and_in_red() {
        use crate::api::model::Folder;
        let mut api = Api::load();
        let mut request = crate::api::model::Request::new("users");
        request.id = 3;
        let collection = Collection {
            id: 1,
            name: "Shop".into(),
            source: "spec.json".into(),
            items: vec![
                Item::Folder(Folder {
                    id: 2,
                    name: "Admin".into(),
                    ..Folder::default()
                }),
                Item::Request(request),
            ],
            ..Collection::default()
        };
        api.collections = vec![collection.clone()];
        let actions = |menu: &[MenuItem]| -> Vec<String> {
            menu.iter()
                .map(|m| {
                    if m.separator {
                        "|".into()
                    } else {
                        m.action.clone()
                    }
                })
                .collect()
        };
        let request = item_menu(&api, &collection, 3);
        assert_eq!(
            actions(&request).join(" "),
            "run_request open_picked | rename duplicate copy_curl_of | delete"
        );
        let folder = item_menu(&api, &collection, 2);
        assert_eq!(
            actions(&folder).join(" "),
            "new_in new_folder | run_setup scope | rename | delete"
        );
        let top = item_menu(&api, &collection, 0);
        assert_eq!(
            actions(&top).join(" "),
            "new_in new_folder | run_setup mock_toggle scope | rename export resync | delete"
        );
        for menu in [&request, &folder, &top] {
            let last = menu.last().unwrap();
            assert!(
                last.danger && last.action == "delete" && last.icon.as_deref() == Some("trash-2")
            );
            assert!(!menu[0].separator && !last.separator);
            assert!(menu.windows(2).all(|w| !(w[0].separator && w[1].separator)));
            // Only the last one is in red.
            assert_eq!(menu.iter().filter(|m| m.danger).count(), 1);
        }
        // While a run goes on, what starts another is not offered.
        api.running = Some("Shop".into());
        let top = item_menu(&api, &collection, 0);
        assert!(
            actions(&top).contains(&"cancel_run".to_string())
                && !actions(&top).contains(&"run_setup".to_string())
        );
        assert!(grouped(vec![vec![], vec![], vec![]]).is_empty());
    }

    #[test]
    fn the_request_tab_has_the_address_row_tabs_with_counts_and_table_headers() {
        use crate::api::model::{AuthKind, Pair};
        let api = Api::load();
        let mut tab = ReqTab::new(crate::api::model::Request::default(), None);
        tab.request.url = "https://a.test".into();
        let json = |tab: &ReqTab| serde_json::to_string(&super::tab(&api, tab)).unwrap();
        let empty = json(&tab);
        // Save keeps its label beside its picto; the copy is a picto alone.
        assert!(empty.contains("\"icon\":\"save\""), "{empty}");
        assert!(empty.contains("\"icon\":\"terminal\""));
        assert!(empty.contains("\"type\":\"tabs\"") && empty.contains("\"id\":\"sec\""));
        // Nothing to count, nothing filled: no "(0)", no count, no dot.
        assert!(
            !empty.contains("(0)") && !empty.contains("Params 0") && !empty.contains("●"),
            "{empty}"
        );
        assert!(
            !empty.contains("\"text\":\"NAME\""),
            "no headers on an empty table"
        );
        tab.request.params.push(Pair {
            key: "a".into(),
            value: "1".into(),
            enabled: true,
        });
        tab.request.auth.kind = AuthKind::Bearer;
        let filled = json(&tab);
        assert!(filled.contains(" 1\""), "{filled}");
        assert_eq!(
            filled.matches("●").count(),
            1,
            "the sign-in is filled, the body is not"
        );
        assert!(filled.contains("\"text\":\"NAME\""), "{filled}");
    }

    #[test]
    fn the_request_and_the_answer_are_two_panes_that_scroll_alone() {
        let api = Api::load();
        let tab = ReqTab::new(crate::api::model::Request::default(), None);
        let drawn = serde_json::to_value(super::tab(&api, &tab)).unwrap();
        assert_eq!(drawn["type"], "split");
        assert_eq!(drawn["vertical"], true);
        assert_eq!(drawn["id"], "request_split");
        // The tabs stay in place: only what is under them scrolls.
        let last =
            |pane: &serde_json::Value| pane["children"].as_array().and_then(|c| c.last()).cloned();
        assert_eq!(last(&drawn["first"]).unwrap()["type"], "scroll");
        assert_eq!(drawn["second"]["type"], "scroll");
        assert!(!drawn["first"]
            .to_string()
            .starts_with("{\"type\":\"scroll\""));
    }

    #[test]
    fn the_answer_has_a_colored_status_and_tabs_with_counts() {
        let api = Api::load();
        let t = ReqTab::new(crate::api::model::Request::new("r"), None);
        let page = |t: &ReqTab, status: u16| {
            let mut t = ReqTab::new(t.request.clone(), None);
            let response = http::Response {
                status,
                reason: "X".into(),
                headers: vec![("a".into(), "b".into())],
                body: b"{}".to_vec(),
                ..http::Response::default()
            };
            t.response = Some(crate::state::ResponseView::new(
                crate::state::process_plain(response),
            ));
            drawn(&tab(&api, &t))
        };
        assert!(page(&t, 200).contains("\"text\":\"200 X\",\"tone\":\"good\""));
        assert!(page(&t, 302).contains("\"tone\":\"info\""));
        assert!(page(&t, 404).contains("\"tone\":\"warn\""));
        // A server error is a red badge.
        let error = page(&t, 503);
        assert!(
            error.contains("\"text\":\"503 X\",\"tone\":\"danger\""),
            "{error}"
        );
        let ok = page(&t, 200);
        // Copy and save are pictos; the tabs count the headers, not the empty.
        assert!(
            ok.contains("\"icon\":\"copy\"")
                && ok.contains("copy_body")
                && ok.contains("save_body")
        );
        assert!(
            ok.contains("\"id\":\"rsec\"") && ok.contains("Headers 1"),
            "{ok}"
        );
        assert!(!ok.contains("Cookies 0") && !ok.contains("(0)"));
    }

    #[test]
    fn every_dialog_is_a_window_with_a_title_a_picto_and_a_footer() {
        let mut api = Api::load();
        api.collections.clear();
        let dialogs = [
            Dialog::Name {
                what: NameFor::NewCollection,
                text: String::new(),
            },
            Dialog::Delete(crate::state::Removal::Item(1, 0)),
            Dialog::Curl { error: None },
            Dialog::Report("r".into(), vec![]),
            Dialog::Environments,
            Dialog::Cookies,
            Dialog::Scope {
                collection: 1,
                id: 0,
                section: crate::state::ScopeSection::Variables,
            },
            Dialog::RunSetup {
                collection: 1,
                target: 0,
            },
            Dialog::RunResults(String::new()),
            Dialog::Export { collection: 1 },
        ];
        for dialog in dialogs {
            let (title, icon, _) = window_head(&api, &dialog);
            assert!(!title.is_empty() && !icon.is_empty(), "{dialog:?}");
            api.dialog = Some(dialog.clone());
            // The panel stays the tree; the form is what the window draws.
            let panel = drawn(&panel(&api));
            assert!(panel.contains("new_request") && !panel.contains("dialog_ok"));
            let page = drawn(&window(&api).unwrap());
            assert!(page.contains("\"type\":\"footer\""), "{dialog:?}: {page}");
        }
        api.dialog = None;
        assert!(window(&api).is_none());
    }

    #[test]
    fn a_phase_of_the_timing_is_a_bar_set_where_it_starts() {
        let bar = phase_bar(60, 20, 100, "#fff");
        assert!(
            bar.contains("x=\"360.0\"") && bar.contains("width=\"120.0\""),
            "{bar}"
        );
        // Nothing measured still leaves a mark on the track.
        assert!(phase_bar(0, 0, 1, "#fff").contains("width=\"3.0\""));
    }

    #[test]
    fn the_headers_of_the_answer_are_a_table_with_a_filter_and_a_copy_menu() {
        let api = Api::load();
        let mut t = ReqTab::new(crate::api::model::Request::new("r"), None);
        let response = http::Response {
            status: 200,
            reason: "OK".into(),
            headers: vec![
                ("content-type".into(), "application/json".into()),
                ("date".into(), "Tue".into()),
            ],
            body: b"{}".to_vec(),
            ..http::Response::default()
        };
        t.response = Some(crate::state::ResponseView::new(
            crate::state::process_plain(response),
        ));
        t.resp_section = RespSection::Headers;
        let page = drawn(&tab(&api, &t));
        assert!(
            page.contains("\"type\":\"grid\"") && page.contains("resp_headers"),
            "{page}"
        );
        assert!(page.contains("hdr_copy_value") && page.contains("hdr_copy_all"));
        assert!(page.contains("content-type") && page.contains("date"));
        t.hdr_filter = "json".into();
        let page = drawn(&tab(&api, &t));
        assert!(
            page.contains("content-type") && !page.contains("\"Tue\""),
            "{page}"
        );
        assert_eq!(visible_headers(&[("a".into(), "b".into())], "zz").len(), 0);
    }

    #[test]
    fn the_cookies_are_a_plain_table_and_a_delete_asks_how_many_requests_go() {
        let mut api = Api::load();
        let mut t = ReqTab::new(crate::api::model::Request::new("r"), None);
        let response = http::Response {
            status: 200,
            reason: "OK".into(),
            cookies: vec![http::Cookie {
                name: "session".into(),
                value: "a1b2".into(),
                attributes: String::new(),
            }],
            body: b"{}".to_vec(),
            ..http::Response::default()
        };
        t.response = Some(crate::state::ResponseView::new(
            crate::state::process_plain(response),
        ));
        t.resp_section = RespSection::Cookies;
        let page = drawn(&tab(&api, &t));
        assert!(
            page.contains("resp_cookies") && page.contains("\"plain\":true"),
            "{page}"
        );
        assert!(page.contains("\"mono\":true") && page.contains("a1b2"));
        // The methods are in color, the delete in red and the patch in violet.
        assert_eq!(method_tone(Method::Patch), Tone::Violet);
        let _ = &mut api;
    }

    #[test]
    fn only_the_request_of_the_tab_worked_in_is_lit_in_the_tree() {
        let mut api = Api::load();
        let mut a = crate::api::model::Request::new("a");
        a.id = 11;
        let mut b = crate::api::model::Request::new("b");
        b.id = 12;
        api.collections = vec![Collection {
            id: 1,
            name: "Shop".into(),
            items: vec![Item::Request(a.clone()), Item::Request(b.clone())],
            ..Collection::default()
        }];
        api.open.insert(1);
        let first = api.add_tab(a, Some((1, 11)));
        let second = api.add_tab(b, Some((1, 12)));
        fn is_lit(v: &serde_json::Value, id: &str) -> bool {
            match v {
                serde_json::Value::Object(m) => {
                    (m.get("id").is_some_and(|i| i == id)
                        && m.get("selected").is_some_and(|s| s == true))
                        || m.values().any(|v| is_lit(v, id))
                }
                serde_json::Value::Array(l) => l.iter().any(|v| is_lit(v, id)),
                _ => false,
            }
        }
        let lit = |api: &Api| {
            let value = serde_json::to_value(panel(api)).unwrap();
            ["r:1:11", "r:1:12"]
                .iter()
                .filter(|id| is_lit(&value, id))
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
        };
        // Two tabs are open, none was worked in: nothing is lit.
        assert!(lit(&api).is_empty());
        api.focus = Some(first);
        assert_eq!(lit(&api), ["r:1:11"]);
        api.focus = Some(second);
        assert_eq!(lit(&api), ["r:1:12"]);
        // A tab that is gone lights nothing.
        api.focus = Some("req-99".into());
        assert!(lit(&api).is_empty());
    }
}
