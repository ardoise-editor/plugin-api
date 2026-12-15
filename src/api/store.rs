//! What is kept between two runs: the collections (a file each, so they can
//! be put under version control), the environments, the history. The secret
//! variables go to the keychain of the system, not to a file.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::model::{Collection, Environment, Item, Request};

/// Most requests kept in the history.
pub const MAX_HISTORY: usize = 200;

/// Most of a body text kept in the history file.
const MAX_HISTORY_BODY: usize = 64 * 1024;

/// A request that was sent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryEntry {
    /// `YYYY-MM-DD HH:MM:SS`.
    pub time: String,
    pub request: Request,
    pub status: Option<u16>,
    pub ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct EnvironmentsFile {
    active: Option<u64>,
    next_id: u64,
    environments: Vec<Environment>,
}

/// Everything that was kept.
#[derive(Debug, Clone, Default)]
pub struct Stored {
    pub collections: Vec<Collection>,
    pub environments: Vec<Environment>,
    pub active_env: Option<u64>,
    pub next_id: u64,
    pub history: Vec<HistoryEntry>,
    /// The names under which unreadable collection files were kept.
    pub set_aside: Vec<String>,
}

pub fn dir() -> Option<PathBuf> {
    crate::fsutil::api_dir()
}

fn collections_dir() -> Option<PathBuf> {
    Some(dir()?.join("collections"))
}

fn write(path: &std::path::Path, text: &str) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = crate::fsutil::write_atomic(path, text.as_bytes(), true);
}

/// What the keychain is known to hold, by owner and name: every call to it
/// is a synchronous D-Bus round trip (and a locked keychain asks a question),
/// so a secret that is already as it should be is not asked about again.
fn keychain_known() -> &'static std::sync::Mutex<std::collections::HashMap<(u64, String), String>> {
    static KNOWN: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<(u64, String), String>>,
    > = std::sync::OnceLock::new();
    KNOWN.get_or_init(Default::default)
}

/// `secrets::save`, skipped when the keychain already holds that (an empty
/// value is "nothing kept").
fn keychain_save(id: u64, name: &str, value: &str) -> bool {
    let key = (id, name.to_string());
    if keychain_known()
        .lock()
        .is_ok_and(|known| known.get(&key).is_some_and(|v| v == value))
    {
        return true;
    }
    let kept = crate::secrets::save(id, name, value);
    // An empty write over an unreadable secret kept it: that is not known.
    if kept && !(value.is_empty() && crate::secrets::is_unreadable(id, name)) {
        if let Ok(mut known) = keychain_known().lock() {
            known.insert(key, value.to_string());
        }
    }
    kept
}

/// `secrets::load`, asking the keychain once for what it is known to hold.
fn keychain_load(id: u64, name: &str) -> Option<String> {
    let key = (id, name.to_string());
    if let Some(value) = keychain_known()
        .lock()
        .ok()
        .and_then(|known| known.get(&key).cloned())
    {
        return (!value.is_empty()).then_some(value);
    }
    let found = crate::secrets::load(id, name);
    if let (Some(value), Ok(mut known)) = (&found, keychain_known().lock()) {
        known.insert(key, value.clone());
    }
    found
}

/// A stable number for a text (FNV-1a), to give a token a place in the
/// keychain.
fn text_id(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, b| {
        (hash ^ b as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Keeps what an authorization server gave (an empty text forgets it).
pub fn token_save(key: &str, value: &str) {
    keychain_save(text_id(key), "oauth:token", value);
}

pub fn token_load(key: &str) -> Option<String> {
    keychain_load(text_id(key), "oauth:token")
}

/// The name a secret goes by in the keychain.
fn secret_name(key: &str) -> String {
    format!("api:{key}")
}

/// The credentials of a request's Auth, by the name they have in the
/// keychain.
fn auth_secrets(request: &mut Request) -> [(&'static str, &mut String); 7] {
    request.auth.secrets_mut()
}

/// A value that is only variables (`{{token}}`) holds no secret by itself.
fn only_variables(value: &str) -> bool {
    let rest = value.trim();
    !rest.is_empty()
        && rest.split("{{").enumerate().all(|(i, part)| {
            (i == 0 && part.is_empty()) || part.matches("}}").count() == 1 && part.ends_with("}}")
        })
}

/// Whether a header or a parameter of this name carries a credential.
fn is_sensitive(name: &str) -> bool {
    let name = name.trim().to_lowercase();
    [
        "authorization",
        "cookie",
        "key",
        "token",
        "secret",
        "password",
        "passwd",
    ]
    .iter()
    .any(|word| name.contains(word))
}

/// The address with the values of its sensitive parameters (`?api_key=…`) and
/// the password of its user (`https://user:pass@host`) taken out.
fn scrub_url(url: &str) -> String {
    let (head, rest) = match url.split_once('?') {
        Some((head, rest)) => (head, Some(rest)),
        None => (url, None),
    };
    let mut out = String::new();
    // `scheme://user:password@host`: only the part before the first `/`
    // after the scheme can hold it.
    let (scheme, after) = match head.split_once("://") {
        Some((scheme, after)) => (format!("{scheme}://"), after),
        None => (String::new(), head),
    };
    out.push_str(&scheme);
    let (authority, path) = match after.find('/') {
        Some(i) => after.split_at(i),
        None => (after, ""),
    };
    match authority.rsplit_once('@') {
        Some((user, host)) => {
            let name = user.split(':').next().unwrap_or("");
            if user.contains(':') && !only_variables(&user[name.len() + 1..]) {
                out.push_str(name);
                out.push('@');
            } else {
                out.push_str(user);
                out.push('@');
            }
            out.push_str(host);
        }
        None => out.push_str(authority),
    }
    out.push_str(path);
    if let Some(rest) = rest {
        let (query, fragment) = match rest.split_once('#') {
            Some((q, f)) => (q, Some(f)),
            None => (rest, None),
        };
        let cleaned: Vec<String> = query
            .split('&')
            .map(|pair| match pair.split_once('=') {
                Some((key, value)) if is_sensitive(key) && !only_variables(value) => {
                    format!("{key}=")
                }
                _ => pair.to_string(),
            })
            .collect();
        out.push('?');
        out.push_str(&cleaned.join("&"));
        if let Some(fragment) = fragment {
            out.push('#');
            out.push_str(fragment);
        }
    }
    out
}

/// Every sign-in of a collection with the number it is kept under: the
/// collection, its folders and its requests.
fn each_auth(collection: &mut Collection, f: &mut impl FnMut(u64, &mut super::model::Auth)) {
    fn walk(items: &mut [Item], f: &mut impl FnMut(u64, &mut super::model::Auth)) {
        for item in items {
            match item {
                Item::Request(r) => f(r.id, &mut r.auth),
                Item::Folder(folder) => {
                    f(folder.id, &mut folder.scope.auth);
                    walk(&mut folder.items, f);
                }
            }
        }
    }
    f(collection.id, &mut collection.scope.auth);
    walk(&mut collection.items, f);
}

/// Takes the Auth credentials of the requests out of a collection about to
/// be written (the file is meant to be shared, even versioned): they go to
/// the keychain, and stay in the file only where there is none.
fn move_auth_to_keychain(collection: &mut Collection) {
    each_auth(collection, &mut |id, auth| {
        if id == 0 {
            return;
        }
        for (name, value) in auth.secrets_mut() {
            if value.is_empty() || only_variables(value) {
                // Nothing to hide; an older secret is not to come back.
                let _ = keychain_save(id, name, "");
            } else if keychain_save(id, name, value) {
                value.clear();
            }
        }
    });
}

/// The reverse, for a collection just read.
fn restore_auth_from_keychain(collection: &mut Collection) {
    each_auth(collection, &mut |id, auth| {
        for (name, value) in auth.secrets_mut() {
            if id != 0 && value.is_empty() {
                if let Some(secret) = keychain_load(id, name) {
                    *value = secret;
                }
            }
        }
    });
}

pub fn load() -> Stored {
    let mut stored = Stored::default();
    let Some(root) = dir() else {
        return stored;
    };
    let mut unreadable_id = 0;
    if let Ok(entries) = std::fs::read_dir(root.join("collections")) {
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        files.sort();
        for path in files {
            if let Some(mut collection) = std::fs::read_to_string(&path)
                .ok()
                .and_then(|t| serde_json::from_str::<Collection>(&t).ok())
            {
                restore_auth_from_keychain(&mut collection);
                stored.collections.push(collection);
            } else {
                // Unreadable: kept aside, and its number stays taken.
                if let Some(id) = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.parse::<u64>().ok())
                {
                    unreadable_id = unreadable_id.max(id);
                }
                if let Some(aside) = crate::fsutil::set_aside(&path) {
                    if let Some(name) = aside.file_name() {
                        stored.set_aside.push(name.to_string_lossy().into_owned());
                    }
                }
            }
        }
    }
    if let Some(file) = std::fs::read_to_string(root.join("environments.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<EnvironmentsFile>(&t).ok())
    {
        stored.environments = file.environments;
        stored.active_env = file.active;
        stored.next_id = file.next_id;
        // The secrets come back from the keychain.
        for env in &mut stored.environments {
            for var in env
                .vars
                .iter_mut()
                .filter(|v| v.secret && v.value.is_empty())
            {
                if let Some(secret) = keychain_load(env.id, &secret_name(&var.key)) {
                    var.value = secret;
                }
            }
        }
    }
    if let Some(history) = std::fs::read_to_string(root.join("history.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<HistoryEntry>>(&t).ok())
    {
        stored.history = history;
    }
    // The next number is after every number in use.
    let used = stored
        .collections
        .iter()
        .map(Collection::max_id)
        .chain(stored.environments.iter().map(|e| e.id))
        .max()
        .unwrap_or(0)
        .max(unreadable_id);
    stored.next_id = stored.next_id.max(used);
    stored
}

pub fn save_collection(collection: &Collection) {
    if let Some(dir) = collections_dir() {
        let mut kept = collection.clone();
        move_auth_to_keychain(&mut kept);
        if let Ok(text) = serde_json::to_string_pretty(&kept) {
            write(&dir.join(format!("{}.json", collection.id)), &text);
        }
    }
}

pub fn delete_collection(id: u64) {
    if let Some(dir) = collections_dir() {
        // Its credentials leave the keychain with it.
        if let Some(mut collection) = std::fs::read_to_string(dir.join(format!("{id}.json")))
            .ok()
            .and_then(|t| serde_json::from_str::<Collection>(&t).ok())
        {
            each_auth(&mut collection, &mut |rid, auth| {
                for (name, _) in auth.secrets_mut() {
                    let _ = keychain_save(rid, name, "");
                }
            });
        }
        let _ = std::fs::remove_file(dir.join(format!("{id}.json")));
    }
}

/// Secrets whose entry in the keychain is to go (a variable that was
/// renamed or is no secret any more, an environment that was deleted). The
/// keychain is asked only when the environments are written, in the
/// background: it is a round trip on D-Bus (and a locked one asks a question).
static STALE: std::sync::Mutex<Vec<(u64, String)>> = std::sync::Mutex::new(Vec::new());

/// Writes the environments off the interface thread: the writes go one at a
/// time, in order, and one that a newer call has overtaken is skipped (the
/// newer one holds more).
pub fn save_environments(environments: &[Environment], active: Option<u64>, next_id: u64) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LATEST: AtomicU64 = AtomicU64::new(0);
    static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let environments = environments.to_vec();
    let ticket = LATEST.fetch_add(1, Ordering::SeqCst) + 1;
    let job = move || {
        let _turn = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        if LATEST.load(Ordering::SeqCst) == ticket {
            write_environments(&environments, active, next_id);
        }
    };
    // Tests read the file right after.
    if cfg!(test) {
        job();
    } else {
        std::thread::spawn(job);
    }
}

/// `save_environments`, done when it returns: for the app that quits.
pub fn save_environments_now(environments: &[Environment], active: Option<u64>, next_id: u64) {
    write_environments(environments, active, next_id);
}

fn write_environments(environments: &[Environment], active: Option<u64>, next_id: u64) {
    let Some(root) = dir() else { return };
    // A secret goes to the keychain; where there is none, the file keeps it.
    let kept: Vec<Environment> = environments
        .iter()
        .map(|env| {
            let mut env = env.clone();
            for var in env.vars.iter_mut().filter(|v| v.secret) {
                if keychain_save(env.id, &secret_name(&var.key), &var.value) {
                    var.value.clear();
                }
            }
            env
        })
        .collect();
    // What was renamed or no longer secret is forgotten after the new names
    // are kept: the secret is never gone under both.
    let stale = STALE.lock().map(|mut s| std::mem::take(&mut *s));
    for (id, key) in stale.unwrap_or_default() {
        let still_used = environments
            .iter()
            .any(|e| e.id == id && e.vars.iter().any(|v| v.secret && v.key == key));
        if !still_used {
            let _ = keychain_save(id, &secret_name(&key), "");
        }
    }
    let file = EnvironmentsFile {
        active,
        next_id,
        environments: kept,
    };
    if let Ok(text) = serde_json::to_string_pretty(&file) {
        write(&root.join("environments.json"), &text);
    }
}

/// A secret variable's entry in the keychain is to be forgotten at the next
/// write of the environments.
/// Every secret of the plugin taken out of the keychain: the credentials of
/// the requests of the collections, the secret variables of the
/// environments, and the ones already set to go (the plugin is removed with
/// its data).
pub fn forget_every_secret(collections: &[Collection], environments: &[Environment]) {
    for collection in collections {
        let mut collection = collection.clone();
        each_auth(&mut collection, &mut |id, auth| {
            for (name, _) in auth.secrets_mut() {
                crate::secrets::forget(id, name);
            }
        });
    }
    for env in environments {
        for var in env.vars.iter().filter(|v| v.secret) {
            crate::secrets::forget(env.id, &secret_name(&var.key));
        }
    }
    let stale = STALE
        .lock()
        .map(|mut s| std::mem::take(&mut *s))
        .unwrap_or_default();
    for (id, key) in stale {
        crate::secrets::forget(id, &secret_name(&key));
    }
    if let Ok(mut known) = keychain_known().lock() {
        known.clear();
    }
}

pub fn forget_secret(env_id: u64, key: &str) {
    if key.is_empty() {
        return;
    }
    if let Ok(mut stale) = STALE.lock() {
        let entry = (env_id, key.to_string());
        if !stale.contains(&entry) {
            stale.push(entry);
        }
    }
}

/// The secrets of an environment that was deleted are forgotten (in the
/// background).
pub fn forget_secrets(env: &Environment) {
    let secrets: Vec<(u64, String)> = env
        .vars
        .iter()
        .filter(|v| v.secret)
        .map(|v| (env.id, secret_name(&v.key)))
        .collect();
    let job = move || {
        for (id, name) in secrets {
            let _ = keychain_save(id, &name, "");
        }
    };
    if cfg!(test) {
        job();
    } else {
        std::thread::spawn(job);
    }
}

/// Writes the history off the interface thread (the write is synced to
/// disk): the writes go one at a time, in order, and one that a newer call
/// has overtaken is skipped.
pub fn save_history(history: &[HistoryEntry]) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LATEST: AtomicU64 = AtomicU64::new(0);
    static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let history = history[..history.len().min(MAX_HISTORY)].to_vec();
    let ticket = LATEST.fetch_add(1, Ordering::SeqCst) + 1;
    let job = move || {
        let _turn = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        if LATEST.load(Ordering::SeqCst) == ticket {
            write_history(history);
        }
    };
    // Tests read the file right after.
    if cfg!(test) {
        job();
    } else {
        std::thread::spawn(job);
    }
}

fn write_history(mut kept: Vec<HistoryEntry>) {
    let Some(root) = dir() else { return };
    // The history is a record of what was sent, not a place for credentials.
    for entry in &mut kept {
        let text = &mut entry.request.body.text;
        if text.len() > MAX_HISTORY_BODY {
            let mut end = MAX_HISTORY_BODY;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            text.push_str("\n[... truncated]");
        }
        for (_, value) in auth_secrets(&mut entry.request) {
            if !only_variables(value) {
                value.clear();
            }
        }
        // A token typed as a header (or pasted from a curl command, which
        // puts everything there), or as a parameter, is a credential too.
        let request = &mut entry.request;
        for pair in request.headers.iter_mut().chain(request.params.iter_mut()) {
            if is_sensitive(&pair.key) && !only_variables(&pair.value) {
                pair.value.clear();
            }
        }
        request.url = scrub_url(&request.url);
        // Answers kept as examples and the base of a sync are not history.
        request.examples.clear();
        request.sync_base = None;
    }
    if let Ok(text) = serde_json::to_string(&kept) {
        write(&root.join("history.json"), &text);
    }
}

/// The files of the tests live in a folder of their own, shared: one test at
/// a time uses it, and it starts empty.
#[cfg(test)]
pub fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(root) = dir() {
        let _ = std::fs::remove_dir_all(root);
    }
    guard
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::model::{Item, Method, Variable};

    use super::test_lock as lock;

    #[test]
    fn collections_environments_and_history_come_back_as_they_were_kept() {
        let _guard = lock();
        let mut request = Request::new("list");
        request.id = 3;
        request.method = Method::Post;
        let collection = Collection {
            id: 2,
            name: "shop".into(),
            items: vec![Item::Request(request.clone())],
            ..Collection::default()
        };
        save_collection(&collection);
        let env = Environment {
            id: 5,
            name: "dev".into(),
            vars: vec![Variable {
                key: "host".into(),
                value: "localhost".into(),
                ..Variable::default()
            }],
        };
        save_environments(std::slice::from_ref(&env), Some(5), 9);
        save_history(&[HistoryEntry {
            time: "2026-11-09 10:00:00".into(),
            request,
            status: Some(200),
            ms: 12,
            error: None,
        }]);
        let back = load();
        assert_eq!(back.collections, vec![collection]);
        assert_eq!(back.environments, vec![env]);
        assert_eq!(back.active_env, Some(5));
        assert_eq!(back.next_id, 9);
        assert_eq!(back.history.len(), 1);
        assert_eq!(back.history[0].status, Some(200));
    }

    #[test]
    fn a_secret_is_not_written_in_the_file_but_comes_back() {
        let _guard = lock();
        let env = Environment {
            id: 7,
            name: "prod".into(),
            vars: vec![
                Variable {
                    key: "token".into(),
                    value: "s3cret".into(),
                    secret: true,
                    ..Variable::default()
                },
                Variable {
                    key: "host".into(),
                    value: "api.test".into(),
                    ..Variable::default()
                },
            ],
        };
        save_environments(std::slice::from_ref(&env), None, 7);
        let text = std::fs::read_to_string(dir().unwrap().join("environments.json")).unwrap();
        assert!(!text.contains("s3cret"), "{text}");
        assert!(text.contains("api.test"));
        assert_eq!(load().environments, vec![env.clone()]);
        // Forgotten with its environment.
        forget_secrets(&env);
        let gone = crate::secrets::load(7, "api:token");
        assert!(gone.is_none() || gone.as_deref() == Some(""));
    }

    #[test]
    fn a_renamed_secret_is_forgotten_under_its_old_name_only_when_the_environments_are_written() {
        let _guard = lock();
        let var = |key: &str| Variable {
            key: key.into(),
            value: "s3cret".into(),
            secret: true,
            ..Variable::default()
        };
        let mut env = Environment {
            id: 31,
            name: "dev".into(),
            vars: vec![var("old")],
        };
        save_environments(std::slice::from_ref(&env), None, 32);
        assert_eq!(
            crate::secrets::load(31, "api:old").as_deref(),
            Some("s3cret")
        );
        // Typing the new name asks nothing of the keychain: the secret is
        // still there under the old name until the write.
        env.vars[0].key = "new".into();
        forget_secret(31, "old");
        assert_eq!(
            crate::secrets::load(31, "api:old").as_deref(),
            Some("s3cret")
        );
        save_environments(std::slice::from_ref(&env), None, 32);
        assert!(crate::secrets::load(31, "api:old").is_none_or(|v| v.is_empty()));
        assert_eq!(
            crate::secrets::load(31, "api:new").as_deref(),
            Some("s3cret")
        );
        forget_secrets(&env);
    }

    #[test]
    fn the_credentials_of_a_request_stay_out_of_the_files() {
        let _guard = lock();
        let mut request = Request::new("login");
        request.id = 77;
        request.auth.kind = crate::api::model::AuthKind::Bearer;
        request.auth.token = "tok-s3cret".into();
        request.auth.password = "{{pass}}".into();
        let collection = Collection {
            id: 8,
            name: "auth".into(),
            items: vec![Item::Request(request.clone())],
            ..Collection::default()
        };
        save_collection(&collection);
        save_history(&[HistoryEntry {
            request,
            ..HistoryEntry::default()
        }]);
        let root = dir().unwrap();
        let file = std::fs::read_to_string(root.join("collections/8.json")).unwrap();
        let history = std::fs::read_to_string(root.join("history.json")).unwrap();
        assert!(!file.contains("tok-s3cret") && !history.contains("tok-s3cret"));
        assert!(file.contains("{{pass}}") && history.contains("{{pass}}"));
        // It comes back from the keychain.
        assert_eq!(load().collections, vec![collection]);
        delete_collection(8);
        assert!(crate::secrets::load(77, "apiauth:token").is_none());
    }

    #[test]
    fn the_credentials_of_a_folder_and_of_a_collection_stay_out_of_the_files() {
        use crate::api::model::{AuthKind, Folder};
        let _guard = lock();
        let secret_auth = |kind| crate::api::model::Auth {
            kind,
            client_secret: "cs-s3cret".into(),
            secret_key: "sk-s3cret".into(),
            jwt_secret: "jwt-s3cret".into(),
            ..Default::default()
        };
        let mut collection = Collection {
            id: 12,
            name: "scoped".into(),
            items: vec![Item::Folder(Folder {
                id: 13,
                name: "f".into(),
                ..Folder::default()
            })],
            ..Collection::default()
        };
        collection.scope.auth = secret_auth(AuthKind::OAuth2);
        if let Item::Folder(f) = &mut collection.items[0] {
            f.scope.auth = secret_auth(AuthKind::Jwt);
        }
        save_collection(&collection);
        let file = std::fs::read_to_string(dir().unwrap().join("collections/12.json")).unwrap();
        for secret in ["cs-s3cret", "sk-s3cret", "jwt-s3cret"] {
            assert!(!file.contains(secret), "{secret} is in the file");
        }
        assert_eq!(
            load().collections.iter().find(|c| c.id == 12),
            Some(&collection)
        );
        delete_collection(12);
    }

    #[test]
    fn removing_the_plugin_with_its_data_takes_every_secret_out_of_the_keychain() {
        let _guard = lock();
        let mut request = Request::new("login");
        request.id = 91;
        request.auth.kind = crate::api::model::AuthKind::Bearer;
        request.auth.token = "tok-gone".into();
        let collection = Collection {
            id: 9,
            name: "auth".into(),
            items: vec![Item::Request(request)],
            ..Collection::default()
        };
        save_collection(&collection);
        assert_eq!(
            crate::secrets::load(91, "apiauth:token").as_deref(),
            Some("tok-gone")
        );
        let env = Environment {
            id: 92,
            name: "prod".into(),
            vars: vec![Variable {
                key: "key".into(),
                value: "k-gone".into(),
                secret: true,
                ..Variable::default()
            }],
        };
        save_environments(std::slice::from_ref(&env), None, 93);
        assert_eq!(
            crate::secrets::load(92, "api:key").as_deref(),
            Some("k-gone")
        );
        // Even a secret the keychain could not read is taken out.
        crate::secrets::pretend_unreadable(92, "api:key");
        let stored = load();
        forget_every_secret(&stored.collections, std::slice::from_ref(&env));
        assert!(crate::secrets::load(91, "apiauth:token").is_none());
        assert!(crate::secrets::load(92, "api:key").is_none());
        delete_collection(9);
    }

    #[test]
    fn the_history_keeps_no_token_typed_as_a_header_a_parameter_or_in_the_address() {
        let _guard = lock();
        let mut request = Request::new("call");
        request.id = 78;
        request.url = "https://bob:hunter2@api.test/v1?api_key=abc123&page=2&t={{tok}}".into();
        let pair = |key: &str, value: &str| crate::api::model::Pair {
            enabled: true,
            key: key.into(),
            value: value.into(),
        };
        request.headers = vec![
            pair("Authorization", "Bearer eyJ-secret"),
            pair("X-Api-Key", "k-secret"),
            pair("Cookie", "sid=cookie-secret"),
            pair("X-Token", "{{token}}"),
            pair("Accept", "application/json"),
        ];
        request.params = vec![pair("access_token", "p-secret"), pair("page", "2")];
        save_history(&[HistoryEntry {
            request,
            ..HistoryEntry::default()
        }]);
        let history = std::fs::read_to_string(dir().unwrap().join("history.json")).unwrap();
        for secret in [
            "eyJ-secret",
            "k-secret",
            "cookie-secret",
            "p-secret",
            "abc123",
            "hunter2",
        ] {
            assert!(!history.contains(secret), "{secret} was kept");
        }
        // What is not a credential, and the variables, stay.
        for kept in [
            "application/json",
            "{{token}}",
            "page=2",
            "t={{tok}}",
            "bob@api.test",
        ] {
            assert!(history.contains(kept), "{kept} was lost");
        }
        assert_eq!(scrub_url("https://h/p?x=1#top"), "https://h/p?x=1#top");
        assert_eq!(scrub_url("not a url"), "not a url");
    }

    #[test]
    fn a_deleted_collection_is_gone_and_the_numbers_go_on_after_the_biggest() {
        let _guard = lock();
        let mut request = Request::new("r");
        request.id = 40;
        for id in [1, 2] {
            save_collection(&Collection {
                id,
                name: format!("c{id}"),
                items: if id == 2 {
                    vec![Item::Request(request.clone())]
                } else {
                    Vec::new()
                },
                ..Collection::default()
            });
        }
        delete_collection(1);
        let back = load();
        assert_eq!(back.collections.len(), 1);
        assert_eq!(back.next_id, 40);
    }

    #[test]
    fn nothing_kept_gives_nothing_not_an_error() {
        let _guard = lock();
        let back = load();
        assert!(
            back.collections.is_empty() && back.environments.is_empty() && back.history.is_empty()
        );
        // A file that is not what it should be is left aside.
        let root = dir().unwrap();
        std::fs::create_dir_all(root.join("collections")).unwrap();
        std::fs::write(root.join("collections").join("9.json"), "not json").unwrap();
        assert!(load().collections.is_empty());
    }
}
