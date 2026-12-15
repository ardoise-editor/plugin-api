//! Places in a JSON value (`data.items[0].id`, `items[-1]`, `items[*].id`,
//! `items[?(@.price < 10)].name`, `..id`) and a check of a value against a
//! JSON Schema.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
enum Seg {
    Key(String),
    Index(i64),
    /// Every member of a list or an object.
    All,
    /// The members for which the filter holds.
    Filter(String),
    /// The key, at any depth below.
    Descend(String),
}

fn parse(path: &str) -> Option<Vec<Seg>> {
    let path = path.trim();
    let path = path.strip_prefix('$').unwrap_or(path);
    let chars: Vec<char> = path.chars().collect();
    let mut segs = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '.' => {
                if chars.get(i + 1) == Some(&'.') {
                    i += 2;
                    let start = i;
                    while i < chars.len() && !matches!(chars[i], '.' | '[') {
                        i += 1;
                    }
                    let name: String = chars[start..i].iter().collect();
                    if name.is_empty() {
                        return None;
                    }
                    segs.push(Seg::Descend(name));
                } else {
                    i += 1;
                    let start = i;
                    while i < chars.len() && !matches!(chars[i], '.' | '[') {
                        i += 1;
                    }
                    let name: String = chars[start..i].iter().collect();
                    match name.as_str() {
                        "" => {
                            // `a..b` is read above; a lone dot at the very start
                            // (`$.a`) has just been skipped.
                            if i < chars.len() && chars[i] == '.' {
                                return None;
                            }
                        }
                        "*" => segs.push(Seg::All),
                        _ => segs.push(Seg::Key(name)),
                    }
                }
            }
            '[' => {
                // The matching bracket, outside the quotes.
                let mut depth = 0;
                let mut quote: Option<char> = None;
                let start = i + 1;
                let mut end = None;
                for (j, c) in chars.iter().enumerate().skip(i) {
                    match (quote, *c) {
                        (Some(q), c) if c == q => quote = None,
                        (Some(_), _) => {}
                        (None, '\'' | '"') => quote = Some(*c),
                        (None, '[') => depth += 1,
                        (None, ']') => {
                            depth -= 1;
                            if depth == 0 {
                                end = Some(j);
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                let end = end?;
                let inner: String = chars[start..end].iter().collect();
                let inner = inner.trim();
                if inner == "*" {
                    segs.push(Seg::All);
                } else if let Some(filter) =
                    inner.strip_prefix("?(").and_then(|f| f.strip_suffix(')'))
                {
                    segs.push(Seg::Filter(filter.to_string()));
                } else if let Some(name) = inner
                    .strip_prefix('\'')
                    .and_then(|n| n.strip_suffix('\''))
                    .or_else(|| inner.strip_prefix('"').and_then(|n| n.strip_suffix('"')))
                {
                    segs.push(Seg::Key(name.to_string()));
                } else {
                    segs.push(Seg::Index(inner.parse().ok()?));
                }
                i = end + 1;
            }
            _ => {
                // A name at the very start (`data.items`).
                let start = i;
                while i < chars.len() && !matches!(chars[i], '.' | '[') {
                    i += 1;
                }
                let name: String = chars[start..i].iter().collect();
                segs.push(if name == "*" {
                    Seg::All
                } else {
                    Seg::Key(name)
                });
            }
        }
    }
    Some(segs)
}

fn descend<'a>(value: &'a Value, name: &str, out: &mut Vec<&'a Value>) {
    match value {
        Value::Object(map) => {
            if let Some(found) = map.get(name) {
                out.push(found);
            }
            for v in map.values() {
                descend(v, name, out);
            }
        }
        Value::Array(list) => {
            for v in list {
                descend(v, name, out);
            }
        }
        _ => {}
    }
}

/// The text of a literal of a filter.
fn literal(text: &str) -> Value {
    let text = text.trim();
    if let Some(s) = text
        .strip_prefix('\'')
        .and_then(|t| t.strip_suffix('\''))
        .or_else(|| text.strip_prefix('"').and_then(|t| t.strip_suffix('"')))
    {
        return Value::String(s.to_string());
    }
    match text {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "null" => Value::Null,
        other => other
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(other.to_string())),
    }
}

fn compare(left: &Value, op: &str, right: &Value) -> bool {
    use std::cmp::Ordering;
    let order = match (left.as_f64(), right.as_f64()) {
        (Some(a), Some(b)) => a.partial_cmp(&b),
        _ => match (left, right) {
            (Value::String(a), Value::String(b)) => Some(a.cmp(b)),
            _ => None,
        },
    };
    match op {
        "==" => order == Some(Ordering::Equal) || left == right,
        "!=" => !(order == Some(Ordering::Equal) || left == right),
        "<" => order == Some(Ordering::Less),
        ">" => order == Some(Ordering::Greater),
        "<=" => matches!(order, Some(Ordering::Less | Ordering::Equal)),
        ">=" => matches!(order, Some(Ordering::Greater | Ordering::Equal)),
        "=~" => match (left, right.as_str()) {
            (Value::String(a), Some(pattern)) => regex::Regex::new(pattern.trim_matches('/'))
                .map(|re| re.is_match(a))
                .unwrap_or(false),
            _ => false,
        },
        _ => false,
    }
}

/// One comparison of a filter, on a member (`@.price < 10`, `@.name`).
fn holds_term(member: &Value, term: &str) -> bool {
    let term = term.trim();
    for op in ["==", "!=", "<=", ">=", "=~", "<", ">"] {
        if let Some((left, right)) = term.split_once(op) {
            let left = left.trim();
            let value = match left.strip_prefix('@') {
                Some(rest) => query(member, rest),
                None => Some(literal(left)),
            };
            return value.is_some_and(|v| compare(&v, op, &literal(right)));
        }
    }
    match term.strip_prefix('!') {
        Some(rest) => !holds_term(member, rest),
        None => match term.strip_prefix('@') {
            Some(rest) => {
                query(member, rest).is_some_and(|v| v != Value::Bool(false) && !v.is_null())
            }
            None => false,
        },
    }
}

fn holds_filter(member: &Value, filter: &str) -> bool {
    filter
        .split("||")
        .any(|any| any.split("&&").all(|term| holds_term(member, term)))
}

/// The value at a place of a JSON value. A place that can have several
/// answers (`*`, a filter, `..`) gives the list of them (none: nothing).
/// `length` gives the size of a list, a text or an object that has no such
/// name.
pub fn query(root: &Value, path: &str) -> Option<Value> {
    let segs = parse(path)?;
    if segs.is_empty() {
        return Some(root.clone());
    }
    let many = segs
        .iter()
        .any(|s| matches!(s, Seg::All | Seg::Filter(_) | Seg::Descend(_)));
    let mut current: Vec<&Value> = vec![root];
    for (n, seg) in segs.iter().enumerate() {
        let last = n + 1 == segs.len();
        let mut next: Vec<&Value> = Vec::new();
        for value in &current {
            match seg {
                Seg::Key(name) => match (value, name.as_str()) {
                    (Value::Object(map), _) if map.contains_key(name) => next.push(&map[name]),
                    (Value::Array(list), "length") if last && !many => {
                        return Some(Value::from(list.len()))
                    }
                    (Value::String(text), "length") if last && !many => {
                        return Some(Value::from(text.chars().count()))
                    }
                    (Value::Object(map), "length") if last && !many => {
                        return Some(Value::from(map.len()))
                    }
                    _ => {}
                },
                Seg::Index(i) => {
                    if let Value::Array(list) = value {
                        let at = if *i < 0 { list.len() as i64 + i } else { *i };
                        if let Some(found) = usize::try_from(at).ok().and_then(|at| list.get(at)) {
                            next.push(found);
                        }
                    }
                }
                Seg::All => match value {
                    Value::Array(list) => next.extend(list.iter()),
                    Value::Object(map) => next.extend(map.values()),
                    _ => {}
                },
                Seg::Filter(filter) => match value {
                    Value::Array(list) => {
                        next.extend(list.iter().filter(|m| holds_filter(m, filter)))
                    }
                    Value::Object(map) => {
                        next.extend(map.values().filter(|m| holds_filter(m, filter)))
                    }
                    _ => {}
                },
                Seg::Descend(name) => descend(value, name, &mut next),
            }
        }
        if next.is_empty() {
            return None;
        }
        current = next;
    }
    if many {
        Some(Value::Array(current.into_iter().cloned().collect()))
    } else {
        current.first().map(|v| (*v).clone())
    }
}

// ------------------------------------------------------------ JSON Schema

/// The name of the type of a value, as JSON Schema says it.
pub fn type_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 => "integer",
            _ => "number",
        },
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn type_matches(value: &Value, wanted: &str) -> bool {
    let actual = type_of(value);
    actual == wanted || (wanted == "number" && actual == "integer")
}

fn follow<'a>(root: &'a Value, reference: &str) -> Option<&'a Value> {
    let pointer = reference.strip_prefix('#')?;
    if pointer.is_empty() {
        return Some(root);
    }
    root.pointer(pointer)
}

fn check(
    value: &Value,
    schema: &Value,
    root: &Value,
    at: &str,
    depth: usize,
    errors: &mut Vec<String>,
) {
    if depth > 64 {
        return;
    }
    let place = if at.is_empty() {
        "$".to_string()
    } else {
        format!("${at}")
    };
    let schema = match schema {
        Value::Bool(true) => return,
        Value::Bool(false) => {
            errors.push(format!("{place}: not allowed"));
            return;
        }
        Value::Object(_) => schema,
        _ => return,
    };
    if let Some(target) = schema
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|r| follow(root, r))
    {
        check(value, target, root, at, depth + 1, errors);
    }
    if value.is_null() && schema.get("nullable") == Some(&Value::Bool(true)) {
        return;
    }
    if let Some(wanted) = schema.get("type") {
        let ok = match wanted {
            Value::String(t) => type_matches(value, t),
            Value::Array(list) => list
                .iter()
                .filter_map(Value::as_str)
                .any(|t| type_matches(value, t)),
            _ => true,
        };
        if !ok {
            errors.push(format!(
                "{place}: expected {}, got {}",
                match wanted {
                    Value::String(t) => t.clone(),
                    other => other.to_string(),
                },
                type_of(value)
            ));
            return;
        }
    }
    if let Some(list) = schema.get("enum").and_then(Value::as_array) {
        if !list.contains(value) {
            errors.push(format!(
                "{place}: not one of {}",
                Value::Array(list.clone())
            ));
        }
    }
    if let Some(expected) = schema.get("const") {
        if expected != value {
            errors.push(format!("{place}: expected {expected}"));
        }
    }
    if let Some(n) = value.as_f64() {
        let number = |key: &str| schema.get(key).and_then(Value::as_f64);
        if let Some(min) = number("minimum").filter(|m| n < *m) {
            errors.push(format!("{place}: {n} is below {min}"));
        }
        if let Some(max) = number("maximum").filter(|m| n > *m) {
            errors.push(format!("{place}: {n} is above {max}"));
        }
        if let Some(min) = number("exclusiveMinimum").filter(|m| n <= *m) {
            errors.push(format!("{place}: {n} is not above {min}"));
        }
        if let Some(max) = number("exclusiveMaximum").filter(|m| n >= *m) {
            errors.push(format!("{place}: {n} is not below {max}"));
        }
        if let Some(step) = number("multipleOf").filter(|s| *s > 0.0) {
            if (n / step).fract().abs() > 1e-9 {
                errors.push(format!("{place}: {n} is not a multiple of {step}"));
            }
        }
    }
    if let Value::String(text) = value {
        let length = text.chars().count() as u64;
        if let Some(min) = schema
            .get("minLength")
            .and_then(Value::as_u64)
            .filter(|m| length < *m)
        {
            errors.push(format!("{place}: shorter than {min}"));
        }
        if let Some(max) = schema
            .get("maxLength")
            .and_then(Value::as_u64)
            .filter(|m| length > *m)
        {
            errors.push(format!("{place}: longer than {max}"));
        }
        if let Some(pattern) = schema.get("pattern").and_then(Value::as_str) {
            if regex::Regex::new(pattern).is_ok_and(|re| !re.is_match(text)) {
                errors.push(format!("{place}: does not match {pattern}"));
            }
        }
    }
    if let Value::Array(list) = value {
        let count = list.len() as u64;
        if let Some(min) = schema
            .get("minItems")
            .and_then(Value::as_u64)
            .filter(|m| count < *m)
        {
            errors.push(format!("{place}: fewer than {min} items"));
        }
        if let Some(max) = schema
            .get("maxItems")
            .and_then(Value::as_u64)
            .filter(|m| count > *m)
        {
            errors.push(format!("{place}: more than {max} items"));
        }
        if schema.get("uniqueItems") == Some(&Value::Bool(true))
            && list.iter().enumerate().any(|(i, a)| list[..i].contains(a))
        {
            errors.push(format!("{place}: items are not unique"));
        }
        match schema.get("items") {
            Some(Value::Array(tuple)) => {
                for (i, (item, sub)) in list.iter().zip(tuple).enumerate() {
                    check(item, sub, root, &format!("{at}[{i}]"), depth + 1, errors);
                }
            }
            Some(sub) => {
                for (i, item) in list.iter().enumerate() {
                    check(item, sub, root, &format!("{at}[{i}]"), depth + 1, errors);
                }
            }
            None => {}
        }
    }
    if let Value::Object(map) = value {
        if let Some(required) = schema.get("required").and_then(Value::as_array) {
            for name in required.iter().filter_map(Value::as_str) {
                if !map.contains_key(name) {
                    errors.push(format!("{place}: missing {name}"));
                }
            }
        }
        let properties = schema.get("properties").and_then(Value::as_object);
        if let Some(properties) = properties {
            for (name, sub) in properties {
                if let Some(member) = map.get(name) {
                    check(
                        member,
                        sub,
                        root,
                        &format!("{at}.{name}"),
                        depth + 1,
                        errors,
                    );
                }
            }
        }
        match schema.get("additionalProperties") {
            Some(Value::Bool(false)) => {
                for name in map.keys() {
                    if !properties.is_some_and(|p| p.contains_key(name)) {
                        errors.push(format!("{place}: {name} is not allowed"));
                    }
                }
            }
            Some(sub @ Value::Object(_)) => {
                for (name, member) in map {
                    if !properties.is_some_and(|p| p.contains_key(name)) {
                        check(
                            member,
                            sub,
                            root,
                            &format!("{at}.{name}"),
                            depth + 1,
                            errors,
                        );
                    }
                }
            }
            _ => {}
        }
    }
    let valid = |sub: &Value| {
        let mut e = Vec::new();
        check(value, sub, root, at, depth + 1, &mut e);
        e.is_empty()
    };
    if let Some(list) = schema.get("allOf").and_then(Value::as_array) {
        for sub in list {
            check(value, sub, root, at, depth + 1, errors);
        }
    }
    if let Some(list) = schema.get("anyOf").and_then(Value::as_array) {
        if !list.iter().any(valid) {
            errors.push(format!("{place}: matches none of anyOf"));
        }
    }
    if let Some(list) = schema.get("oneOf").and_then(Value::as_array) {
        let n = list.iter().filter(|s| valid(s)).count();
        if n != 1 {
            errors.push(format!("{place}: matches {n} of oneOf, not one"));
        }
    }
    if let Some(sub) = schema.get("not") {
        if valid(sub) {
            errors.push(format!("{place}: matches a schema it must not"));
        }
    }
}

/// What is wrong with a value for a schema (nothing: it is valid).
pub fn validate(value: &Value, schema: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    check(value, schema, schema, "", 0, &mut errors);
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn shop() -> Value {
        json!({
            "items": [
                {"id": 1, "name": "pen", "price": 3.5, "tags": ["a", "b"]},
                {"id": 2, "name": "book", "price": 12, "tags": []},
                {"id": 3, "name": "lamp", "price": 40, "meta": {"id": 99}}
            ],
            "total": 3,
            "a.b": "dotted"
        })
    }

    #[test]
    fn a_plain_place_is_found_as_before() {
        let v = shop();
        assert_eq!(query(&v, "items[0].name"), Some(json!("pen")));
        assert_eq!(query(&v, "$.items[1].id"), Some(json!(2)));
        assert_eq!(query(&v, "items.length"), Some(json!(3)));
        assert_eq!(query(&v, "items[0].name.length"), Some(json!(3)));
        assert_eq!(query(&v, "items[9]"), None);
        assert_eq!(query(&v, "nope"), None);
        assert_eq!(query(&v, ""), Some(v.clone()));
        assert_eq!(query(&v, "['a.b']"), Some(json!("dotted")));
        assert_eq!(query(&v, "items[0]['name']"), Some(json!("pen")));
    }

    #[test]
    fn a_negative_index_counts_from_the_end() {
        let v = shop();
        assert_eq!(query(&v, "items[-1].name"), Some(json!("lamp")));
        assert_eq!(query(&v, "items[-3].id"), Some(json!(1)));
        assert_eq!(query(&v, "items[-4]"), None);
    }

    #[test]
    fn a_wildcard_gives_every_match() {
        let v = shop();
        assert_eq!(query(&v, "items[*].id"), Some(json!([1, 2, 3])));
        assert_eq!(
            query(&v, "items.*.name"),
            Some(json!(["pen", "book", "lamp"]))
        );
        assert_eq!(query(&v, "items[*].tags[0]"), Some(json!(["a"])));
        assert_eq!(query(&v, "items[*].nope"), None);
        assert_eq!(query(&v, "..id"), Some(json!([1, 2, 3, 99])));
    }

    #[test]
    fn a_filter_keeps_the_members_that_hold() {
        let v = shop();
        assert_eq!(
            query(&v, "items[?(@.price < 10)].name"),
            Some(json!(["pen"]))
        );
        assert_eq!(query(&v, "items[?(@.price >= 12)].id"), Some(json!([2, 3])));
        assert_eq!(query(&v, "items[?(@.name == 'book')].id"), Some(json!([2])));
        assert_eq!(query(&v, "items[?(@.meta)].id"), Some(json!([3])));
        assert_eq!(
            query(&v, "items[?(@.price > 1 && @.price < 20)].id"),
            Some(json!([1, 2]))
        );
        assert_eq!(
            query(&v, "items[?(@.id == 1 || @.id == 3)].id"),
            Some(json!([1, 3]))
        );
        assert_eq!(query(&v, "items[?(@.name =~ /^l/)].id"), Some(json!([3])));
        assert_eq!(query(&v, "items[?(@.price > 100)]"), None);
        assert_eq!(
            query(&v, "items[?(@.meta.id == 99)].name"),
            Some(json!(["lamp"]))
        );
    }

    #[test]
    fn a_bad_path_is_nothing_and_not_a_panic() {
        let v = shop();
        for path in ["items[", "items[x]", "a..", "items[?(@.x", "[]"] {
            let _ = query(&v, path);
        }
        assert_eq!(query(&v, "items[x]"), None);
    }

    #[test]
    fn a_schema_says_what_is_wrong() {
        let schema = json!({
            "type": "object",
            "required": ["id", "name"],
            "properties": {
                "id": {"type": "integer", "minimum": 1},
                "name": {"type": "string", "minLength": 2, "pattern": "^[a-z]+$"},
                "tags": {"type": "array", "items": {"type": "string"}, "maxItems": 2},
                "kind": {"enum": ["a", "b"]}
            },
            "additionalProperties": false
        });
        assert!(validate(
            &json!({"id": 1, "name": "pen", "tags": ["x"], "kind": "a"}),
            &schema
        )
        .is_empty());
        let bad = validate(
            &json!({"id": 0, "name": "P", "tags": ["x", 2, "z"], "kind": "c", "extra": 1}),
            &schema,
        );
        let all = bad.join("\n");
        for part in [
            "$.id: 0 is below 1",
            "$.name: shorter than 2",
            "$.tags[1]: expected string",
            "more than 2 items",
            "$.kind",
            "extra is not allowed",
        ] {
            assert!(all.contains(part), "{part} in {all}");
        }
        assert!(validate(&json!({"name": "ab"}), &schema)
            .iter()
            .any(|e| e.contains("missing id")));
        assert_eq!(type_of(&json!(1.0)), "integer");
        assert_eq!(type_of(&json!(1.5)), "number");
    }

    #[test]
    fn schemas_combine_and_refer() {
        let schema = json!({
            "definitions": {"id": {"type": "integer"}},
            "type": "object",
            "properties": {"a": {"$ref": "#/definitions/id"}, "b": {"oneOf": [{"type": "string"}, {"type": "integer"}]}},
            "anyOf": [{"required": ["a"]}, {"required": ["b"]}],
            "not": {"required": ["z"]}
        });
        assert!(validate(&json!({"a": 1}), &schema).is_empty());
        assert!(!validate(&json!({"a": "x"}), &schema).is_empty());
        assert!(!validate(&json!({"c": 1}), &schema).is_empty());
        assert!(!validate(&json!({"a": 1, "z": 1}), &schema).is_empty());
        assert!(!validate(&json!({"b": 1.5}), &schema).is_empty());
        assert!(validate(&json!(null), &json!({"type": "string", "nullable": true})).is_empty());
    }
}
