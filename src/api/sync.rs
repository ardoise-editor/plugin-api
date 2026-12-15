//! Bringing a collection made from an OpenAPI description up to date with a
//! new version of it, without losing what was changed by hand: a three-way
//! merge of each request (what the description made last time, what the
//! request is now, what the description makes now).

use super::model::{Collection, Folder, Item, Request};
use super::postman::Imported;

/// What a synchronization did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Synced {
    pub added: Vec<String>,
    /// Requests the description changed (and nothing by hand was lost).
    pub updated: Vec<String>,
    /// Requests changed by hand and by the description: the hand won.
    pub kept: Vec<String>,
    /// Requests the description no longer has (they are left where they are).
    pub gone: Vec<String>,
}

impl Synced {
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.updated.is_empty()
            && self.kept.is_empty()
            && self.gone.is_empty()
    }
}

/// One part of a request, merged: `Some(true)` the new one was taken,
/// `Some(false)` the request's own was kept in spite of a change,
/// `None` nothing to say.
fn merge<T: Clone + PartialEq>(base: Option<&T>, mine: &mut T, theirs: &T) -> Option<bool> {
    if *mine == *theirs {
        return None;
    }
    match base {
        // Not touched by hand: the description wins.
        Some(b) if b == mine => {
            *mine = theirs.clone();
            Some(true)
        }
        // The description did not change it: the hand stays.
        Some(b) if b == theirs => None,
        // Both changed it, or there is no memory of the last time.
        _ => Some(false),
    }
}

fn each_request<'a>(items: &'a mut [Item], out: &mut Vec<&'a mut Request>) {
    for item in items {
        match item {
            Item::Request(r) => out.push(r),
            Item::Folder(f) => each_request(&mut f.items, out),
        }
    }
}

/// Merges `new` into `collection`.
pub fn sync(collection: &mut Collection, new: Imported, next_id: &mut u64) -> Synced {
    let mut report = Synced::default();
    let mut fresh: Vec<(Option<String>, Request)> = Vec::new();
    fn flatten(items: Vec<Item>, folder: Option<String>, out: &mut Vec<(Option<String>, Request)>) {
        for item in items {
            match item {
                Item::Request(r) => out.push((folder.clone(), r)),
                Item::Folder(f) => flatten(f.items, Some(f.name), out),
            }
        }
    }
    flatten(new.collection.items, None, &mut fresh);
    let mut seen: Vec<String> = Vec::new();
    let mut missing: Vec<(Option<String>, Request)> = Vec::new();
    {
        let mut mine: Vec<&mut Request> = Vec::new();
        each_request(&mut collection.items, &mut mine);
        for (folder, theirs) in fresh {
            seen.push(theirs.sync_key.clone());
            let Some(own) = mine
                .iter_mut()
                .find(|r| !r.sync_key.is_empty() && r.sync_key == theirs.sync_key)
            else {
                missing.push((folder, theirs));
                continue;
            };
            let base = own.sync_base.clone();
            let b = base.as_deref();
            let results = [
                merge(b.map(|b| &b.name), &mut own.name, &theirs.name),
                merge(b.map(|b| &b.url), &mut own.url, &theirs.url),
                merge(b.map(|b| &b.params), &mut own.params, &theirs.params),
                merge(b.map(|b| &b.headers), &mut own.headers, &theirs.headers),
                merge(b.map(|b| &b.body), &mut own.body, &theirs.body),
                merge(b.map(|b| &b.auth), &mut own.auth, &theirs.auth),
            ];
            let title = own.title();
            if results.contains(&Some(false)) {
                report.kept.push(title);
            } else if results.contains(&Some(true)) {
                report.updated.push(title);
            }
            // The description as it is now is what the next time starts from.
            own.sync_base = Some(Box::new(Request {
                sync_base: None,
                ..theirs
            }));
        }
        for r in mine {
            if !r.sync_key.is_empty() && !seen.contains(&r.sync_key) {
                report.gone.push(r.title());
            }
        }
    }
    for (folder, mut request) in missing {
        report.added.push(request.title());
        let mut base = request.clone();
        base.sync_base = None;
        request.sync_base = Some(Box::new(base));
        let list = match folder {
            None => &mut collection.items,
            Some(name) => {
                let at = collection
                    .items
                    .iter()
                    .position(|i| matches!(i, Item::Folder(f) if f.name == name));
                let at = at.unwrap_or_else(|| {
                    *next_id += 1;
                    collection.items.push(Item::Folder(Folder {
                        id: *next_id,
                        name,
                        ..Folder::default()
                    }));
                    collection.items.len() - 1
                });
                match &mut collection.items[at] {
                    Item::Folder(f) => &mut f.items,
                    Item::Request(_) => unreachable!("a folder was found or made"),
                }
            }
        };
        *next_id += 1;
        request.id = *next_id;
        list.push(Item::Request(request));
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::openapi;

    fn spec(extra_path: &str, list_param: &str, title: &str) -> String {
        format!(
            r#"{{"openapi":"3.0.0","info":{{"title":"Pets"}},"servers":[{{"url":"https://pets.test"}}],
              "paths":{{
                "/pets":{{"get":{{"summary":"{title}","tags":["pets"],
                  "parameters":[{{"name":"{list_param}","in":"query","required":true,"schema":{{"type":"integer"}}}}],
                  "responses":{{"200":{{"description":"list","content":{{"application/json":{{"example":[{{"id":1}}]}}}}}}}}}}}},
                "/pets/{{id}}":{{"get":{{"summary":"One pet","tags":["pets"],"responses":{{"404":{{"description":"gone"}},"200":{{"description":"ok","content":{{"application/json":{{"example":{{"id":1}}}}}}}}}}}}}}
                {extra_path}
              }}}}"#
        )
    }

    fn collection_of(text: &str) -> (Collection, u64) {
        let mut imported = openapi::import(text).unwrap();
        let mut next = 0;
        imported.collection.id = 1;
        imported.collection.number(&mut next);
        (imported.collection, next)
    }

    fn requests(c: &Collection) -> Vec<Request> {
        let mut c = c.clone();
        let mut v = Vec::new();
        each_request(&mut c.items, &mut v);
        v.into_iter().map(|r| r.clone()).collect()
    }

    #[test]
    fn an_import_remembers_what_it_made_and_what_the_answers_are() {
        let (c, _) = collection_of(&spec("", "limit", "List pets"));
        let all = requests(&c);
        assert_eq!(all.len(), 2);
        let list = all.iter().find(|r| r.sync_key == "GET /pets").unwrap();
        assert!(list.sync_base.is_some());
        assert_eq!(list.examples[0].status, 200);
        assert!(list.examples[0].body.contains("\"id\": 1"));
        // The successful answer comes first, whatever the order of the file.
        let one = all.iter().find(|r| r.sync_key == "GET /pets/{id}").unwrap();
        assert_eq!(
            one.examples.iter().map(|e| e.status).collect::<Vec<_>>(),
            vec![200, 404]
        );
    }

    #[test]
    fn what_the_description_changes_comes_in_and_what_was_done_by_hand_stays() {
        let (mut c, mut next) = collection_of(&spec("", "limit", "List pets"));
        // By hand: a test and a header on the list, another name for the other.
        {
            let mut all: Vec<&mut Request> = Vec::new();
            each_request(&mut c.items, &mut all);
            for r in all {
                if r.sync_key == "GET /pets" {
                    r.headers.push(crate::api::model::Pair::new("X-Mine", "1"));
                    r.checks.push(crate::api::model::Check::default());
                }
                if r.sync_key == "GET /pets/{id}" {
                    r.name = "My name".into();
                }
            }
        }
        // The description: the list takes another parameter, "One pet" is
        // renamed (and so was it by hand), a new operation comes.
        let new = spec(
            r#","/owners":{"post":{"summary":"Add owner","tags":["owners"]}}"#,
            "page",
            "List all pets",
        )
        .replace("\"One pet\"", "\"Pet by id\"");
        let report = sync(&mut c, openapi::import(&new).unwrap(), &mut next);
        let all = requests(&c);
        let list = all.iter().find(|r| r.sync_key == "GET /pets").unwrap();
        // Taken from the description: the name and the parameter.
        assert_eq!(list.name, "List all pets");
        assert_eq!(list.params[0].key, "page");
        // Kept: what was added by hand.
        assert!(list.headers.iter().any(|h| h.key == "X-Mine"));
        assert_eq!(list.checks.len(), 1);
        // Both changed the name: the hand wins and it is said.
        let one = all.iter().find(|r| r.sync_key == "GET /pets/{id}").unwrap();
        assert_eq!(one.name, "My name");
        assert_eq!(report.updated, vec!["List all pets"]);
        assert_eq!(report.kept, vec!["My name"]);
        assert_eq!(report.added, vec!["Add owner"]);
        assert!(report.gone.is_empty());
        // The new operation is in a folder of its tag, with a number.
        let owners = c
            .items
            .iter()
            .find_map(|i| match i {
                Item::Folder(f) if f.name == "owners" => Some(f),
                _ => None,
            })
            .unwrap();
        assert_eq!(owners.items.len(), 1);
        assert!(owners.id > 0 && owners.items[0].id() > owners.id);
        // A second time with the same description changes nothing.
        let again = sync(&mut c, openapi::import(&new).unwrap(), &mut next);
        assert_eq!(
            again.added.len() + again.updated.len() + again.gone.len(),
            0
        );
        // And one that has lost an operation says so, and keeps the request.
        let fewer = spec("", "page", "List all pets").replace(
            r#""/pets/{id}":{"get""#,
            r#""/pets/{id}":{"x-nothing":{}, "head""#,
        );
        let report = sync(&mut c, openapi::import(&fewer).unwrap(), &mut next);
        assert!(report.gone.contains(&"My name".to_string()), "{report:?}");
        assert!(requests(&c).iter().any(|r| r.sync_key == "GET /pets/{id}"));
    }

    #[test]
    fn a_request_made_by_hand_is_never_touched() {
        let (mut c, mut next) = collection_of(&spec("", "limit", "List pets"));
        c.items.push(Item::Request(Request::new("mine")));
        let report = sync(
            &mut c,
            openapi::import(&spec("", "limit", "List pets")).unwrap(),
            &mut next,
        );
        assert!(report.is_empty(), "{report:?}");
        assert_eq!(requests(&c).len(), 3);
    }
}
