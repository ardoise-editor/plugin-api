//! GraphQL: asking a server for its schema, and listing what can be asked.

use serde_json::Value;

use super::model::{Body, BodyKind, Method, Request};

/// The question every GraphQL server answers about itself.
pub const INTROSPECTION: &str = "query IntrospectionQuery { __schema { queryType { name } mutationType { name } subscriptionType { name } types { kind name fields { name args { name type { ...TypeRef } } type { ...TypeRef } } } } } fragment TypeRef on __Type { kind name ofType { kind name ofType { kind name ofType { kind name ofType { kind name } } } } }";

/// The request that asks the server of `request` for its schema.
pub fn introspection_request(request: &Request) -> Request {
    let mut asking = request.clone();
    asking.method = Method::Post;
    asking.body = Body {
        kind: BodyKind::GraphQl,
        text: INTROSPECTION.to_string(),
        ..Body::default()
    };
    asking.checks.clear();
    asking.extracts.clear();
    asking.pre_script.clear();
    asking.post_script.clear();
    asking
}

/// An entry of the schema: what to show and what to put in the query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub label: String,
    pub snippet: String,
}

fn type_name(t: &Value) -> String {
    match t["kind"].as_str() {
        Some("NON_NULL") => format!("{}!", type_name(&t["ofType"])),
        Some("LIST") => format!("[{}]", type_name(&t["ofType"])),
        _ => t["name"].as_str().unwrap_or("?").to_string(),
    }
}

/// The fields of the root types (queries, mutations, subscriptions) and of
/// the other types, of an answer to the introspection query.
pub fn entries(answer: &Value) -> Vec<Entry> {
    let schema = &answer["data"]["__schema"];
    let Some(types) = schema["types"].as_array() else {
        return Vec::new();
    };
    let root = |key: &str| schema[key]["name"].as_str().map(str::to_string);
    let roots: Vec<(Option<String>, &str)> = vec![
        (root("queryType"), "query"),
        (root("mutationType"), "mutation"),
        (root("subscriptionType"), "subscription"),
    ];
    let mut out = Vec::new();
    let mut ordered: Vec<&Value> = types.iter().collect();
    // The roots first, then the others by name.
    ordered.sort_by_key(|t| {
        let name = t["name"].as_str().unwrap_or("");
        (
            !roots.iter().any(|(r, _)| r.as_deref() == Some(name)),
            name.to_string(),
        )
    });
    for t in ordered {
        let name = t["name"].as_str().unwrap_or("");
        if name.starts_with("__") || t["fields"].is_null() {
            continue;
        }
        let operation = roots
            .iter()
            .find(|(r, _)| r.as_deref() == Some(name))
            .map(|(_, op)| *op);
        for field in t["fields"].as_array().into_iter().flatten() {
            let field_name = field["name"].as_str().unwrap_or("");
            let args: Vec<String> = field["args"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| {
                    format!(
                        "{}: {}",
                        a["name"].as_str().unwrap_or("?"),
                        type_name(&a["type"])
                    )
                })
                .collect();
            let signature = if args.is_empty() {
                field_name.to_string()
            } else {
                format!("{field_name}({})", args.join(", "))
            };
            let label = format!("{name}.{signature}: {}", type_name(&field["type"]));
            let snippet = match operation {
                Some(op) => {
                    let call = if args.is_empty() {
                        field_name.to_string()
                    } else {
                        format!("{field_name}()")
                    };
                    let head = if op == "query" {
                        String::new()
                    } else {
                        format!("{op} ")
                    };
                    format!("{head}{{\n  {call}\n}}")
                }
                None => field_name.to_string(),
            };
            out.push(Entry { label, snippet });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_question_goes_to_the_same_server_with_the_same_sign_in() {
        let mut request = Request::new("q");
        request.url = "https://x.test/graphql".into();
        request
            .headers
            .push(super::super::model::Pair::new("X-A", "1"));
        request.post_script = "test(\"x\", true)".into();
        let asking = introspection_request(&request);
        assert_eq!(asking.method, Method::Post);
        assert_eq!(asking.body.kind, BodyKind::GraphQl);
        assert!(asking.body.text.contains("__schema"));
        assert_eq!(asking.url, request.url);
        assert_eq!(asking.headers, request.headers);
        assert!(asking.post_script.is_empty());
        let resolved = asking.resolve(&Default::default());
        let super::super::model::ResolvedBody::Bytes(bytes) = resolved.body else {
            panic!("bytes")
        };
        let sent: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(sent["query"]
            .as_str()
            .unwrap()
            .contains("IntrospectionQuery"));
    }

    #[test]
    fn the_fields_of_a_schema_are_listed_roots_first() {
        let answer = json!({"data": {"__schema": {
            "queryType": {"name": "Query"}, "mutationType": {"name": "Mutation"}, "subscriptionType": null,
            "types": [
                {"kind": "OBJECT", "name": "User", "fields": [
                    {"name": "name", "args": [], "type": {"kind": "NON_NULL", "ofType": {"kind": "SCALAR", "name": "String"}}}
                ]},
                {"kind": "OBJECT", "name": "Mutation", "fields": [
                    {"name": "addUser", "args": [{"name": "name", "type": {"kind": "SCALAR", "name": "String"}}], "type": {"kind": "OBJECT", "name": "User"}}
                ]},
                {"kind": "OBJECT", "name": "Query", "fields": [
                    {"name": "users", "args": [], "type": {"kind": "LIST", "ofType": {"kind": "OBJECT", "name": "User"}}},
                    {"name": "user", "args": [{"name": "id", "type": {"kind": "NON_NULL", "ofType": {"kind": "SCALAR", "name": "ID"}}}], "type": {"kind": "OBJECT", "name": "User"}}
                ]},
                {"kind": "SCALAR", "name": "String", "fields": null},
                {"kind": "OBJECT", "name": "__Type", "fields": [{"name": "kind", "args": [], "type": {"kind": "SCALAR", "name": "String"}}]}
            ]
        }}});
        let list = entries(&answer);
        let labels: Vec<&str> = list.iter().map(|e| e.label.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "Mutation.addUser(name: String): User",
                "Query.users: [User]",
                "Query.user(id: ID!): User",
                "User.name: String!"
            ]
        );
        assert_eq!(list[0].snippet, "mutation {\n  addUser()\n}");
        assert_eq!(list[1].snippet, "{\n  users\n}");
        assert_eq!(list[3].snippet, "name");
        assert!(entries(&json!({"errors": []})).is_empty());
    }
}
