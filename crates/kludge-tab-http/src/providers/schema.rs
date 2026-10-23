//! A sample body from a provider's JSON Schema (pure, no I/O).
//!
//! The provider's `schema` field is a JSON Schema; [`sample`] walks it and
//! builds the value a user fills in: `default` / `examples[0]` / `example`
//! / `const` / `enum[0]` as given, local `$ref`s resolved against the
//! root, `allOf` merged, the first of `oneOf` / `anyOf`, every property of
//! an object in the schema's order, one element for an array, and an
//! empty value per scalar type. A `$ref` cycle ends at [`DEPTH`].
//!
//! The values are [`Json`], not `serde_json::Value`: this crate's
//! `serde_json` has no `preserve_order`, so a `Value` object re-sorts its
//! keys and the sample would lose the schema's property order (turning
//! the feature on would change every crate's `Map` through feature
//! unification).

use std::fmt;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

/// How deep [`sample`] walks (a `$ref` cycle stops here): past it an
/// object is `{}`, an array `[]`, anything else `null`.
pub(crate) const DEPTH: usize = 12;

/// The keys that make an object a JSON Schema.
const SCHEMA_KEYS: &[&str] = &[
    "$schema",
    "type",
    "properties",
    "items",
    "$ref",
    "oneOf",
    "anyOf",
    "allOf",
    "$defs",
    "definitions",
];

/// The JSON Schema type names (`type` must be one, or an array of them).
const TYPES: &[&str] = &[
    "object", "array", "string", "number", "integer", "boolean", "null",
];

/// A JSON value whose objects keep their keys in source order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    Num(serde_json::Number),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    /// `text` parsed, `None` when it is not JSON.
    pub(crate) fn parse(text: &str) -> Option<Json> {
        serde_json::from_str(text).ok()
    }

    /// Member `key` of an object (the last one of that name, as a JSON
    /// parser keeps).
    pub(crate) fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(m) => m.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    fn as_arr(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }

    /// Compact JSON text, keys in order.
    pub(crate) fn to_text(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        let quote = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Num(n) => out.push_str(&n.to_string()),
            Json::Str(s) => out.push_str(&quote(s)),
            Json::Arr(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    v.write(out);
                }
                out.push(']');
            }
            Json::Obj(m) => {
                out.push('{');
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&quote(k));
                    out.push(':');
                    v.write(out);
                }
                out.push('}');
            }
        }
    }

    /// The leaf (scalar) values under this one: a scalar is 1, an empty
    /// object or array 0.
    pub(crate) fn leaves(&self) -> usize {
        match self {
            Json::Arr(a) => a.iter().map(Json::leaves).sum(),
            Json::Obj(m) => m.iter().map(|(_, v)| v.leaves()).sum(),
            _ => 1,
        }
    }
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Json, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Json;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("JSON")
            }
            fn visit_unit<E>(self) -> Result<Json, E> {
                Ok(Json::Null)
            }
            fn visit_none<E>(self) -> Result<Json, E> {
                Ok(Json::Null)
            }
            fn visit_bool<E>(self, b: bool) -> Result<Json, E> {
                Ok(Json::Bool(b))
            }
            fn visit_i64<E>(self, n: i64) -> Result<Json, E> {
                Ok(Json::Num(n.into()))
            }
            fn visit_u64<E>(self, n: u64) -> Result<Json, E> {
                Ok(Json::Num(n.into()))
            }
            fn visit_f64<E>(self, n: f64) -> Result<Json, E> {
                Ok(serde_json::Number::from_f64(n).map_or(Json::Null, Json::Num))
            }
            fn visit_str<E: de::Error>(self, s: &str) -> Result<Json, E> {
                Ok(Json::Str(s.to_string()))
            }
            fn visit_string<E>(self, s: String) -> Result<Json, E> {
                Ok(Json::Str(s))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Json, A::Error> {
                let mut v = Vec::new();
                while let Some(x) = seq.next_element()? {
                    v.push(x);
                }
                Ok(Json::Arr(v))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Json, A::Error> {
                let mut v = Vec::new();
                while let Some((k, x)) = map.next_entry::<String, Json>()? {
                    v.push((k, x));
                }
                Ok(Json::Obj(v))
            }
        }
        d.deserialize_any(V)
    }
}

/// Whether `v` reads as a JSON Schema: an object with any of `$schema`,
/// `type`, `properties`, `items`, `$ref`, `oneOf`, `anyOf`, `allOf`,
/// `$defs`, `definitions` - each holding what a schema holds there (a
/// sample body's `"type": "equity"` is not one).
pub(crate) fn is_json_schema(v: &Json) -> bool {
    let Json::Obj(m) = v else {
        return false;
    };
    m.iter().any(|(k, x)| {
        SCHEMA_KEYS.contains(&k.as_str())
            && match k.as_str() {
                "type" => type_names(x).is_some(),
                "properties" | "$defs" | "definitions" => matches!(x, Json::Obj(_)),
                "items" => matches!(x, Json::Obj(_) | Json::Arr(_)),
                "$ref" | "$schema" => matches!(x, Json::Str(_)),
                _ => matches!(x, Json::Arr(_)),
            }
    })
}

/// `type` as schema type names: a name, or an array of names.
fn type_names(t: &Json) -> Option<Vec<&str>> {
    let names: Vec<&str> = match t {
        Json::Str(s) => vec![s.as_str()],
        Json::Arr(a) => a.iter().map(Json::as_str).collect::<Option<_>>()?,
        _ => return None,
    };
    (!names.is_empty() && names.iter().all(|n| TYPES.contains(n))).then_some(names)
}

/// A sample value for `schema` (its root resolves the local `$ref`s).
pub(crate) fn sample(schema: &Json) -> Json {
    node(schema, schema, 0)
}

fn node(s: &Json, root: &Json, depth: usize) -> Json {
    if !matches!(s, Json::Obj(_)) {
        // `true` / `false` schemas, or anything else: nothing to say.
        return Json::Null;
    }
    // 1. A value the schema gives.
    if let Some(v) = given(s) {
        return v;
    }
    if depth >= DEPTH {
        return match kind(s) {
            Some("object") => Json::Obj(Vec::new()),
            Some("array") => Json::Arr(Vec::new()),
            _ => Json::Null,
        };
    }
    // 2. A local `$ref`.
    if let Some(r) = s.get("$ref").and_then(Json::as_str) {
        return match resolve(root, r) {
            Some(t) => node(t, root, depth + 1),
            None => Json::Null,
        };
    }
    // 3. `allOf` merged; the first of `oneOf` / `anyOf`.
    if let Some(all) = s.get("allOf").and_then(Json::as_arr)
        && !all.is_empty()
    {
        let parts = all.iter().map(|m| node(m, root, depth + 1)).collect();
        return merge(parts);
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(first) = s.get(key).and_then(Json::as_arr).and_then(|a| a.first()) {
            return node(first, root, depth + 1);
        }
    }
    // 4. / 5. By type.
    match kind(s) {
        Some("object") => Json::Obj(match s.get("properties") {
            Some(Json::Obj(props)) => props
                .iter()
                .map(|(k, p)| (k.clone(), node(p, root, depth + 1)))
                .collect(),
            _ => Vec::new(),
        }),
        Some("array") => Json::Arr(match s.get("items") {
            Some(i @ Json::Obj(_)) => vec![node(i, root, depth + 1)],
            Some(Json::Arr(tuple)) => tuple
                .first()
                .map(|f| vec![node(f, root, depth + 1)])
                .unwrap_or_default(),
            _ => Vec::new(),
        }),
        Some("string") => Json::Str(String::new()),
        Some("number" | "integer") => Json::Num(0.into()),
        Some("boolean") => Json::Bool(false),
        _ => Json::Null,
    }
}

/// `default`, else `examples[0]`, else `example`, else `const`, else
/// `enum[0]`.
fn given(s: &Json) -> Option<Json> {
    if let Some(v) = s.get("default") {
        return Some(v.clone());
    }
    if let Some(v) = s
        .get("examples")
        .and_then(Json::as_arr)
        .and_then(|a| a.first())
    {
        return Some(v.clone());
    }
    for key in ["example", "const"] {
        if let Some(v) = s.get(key) {
            return Some(v.clone());
        }
    }
    s.get("enum")
        .and_then(Json::as_arr)
        .and_then(|a| a.first())
        .cloned()
}

/// The node's type: `type` (the first name that is not `null` in an
/// array, else `null`), else `object` with `properties`, `array` with
/// `items`.
fn kind(s: &Json) -> Option<&str> {
    if let Some(t) = s.get("type") {
        return match t {
            Json::Str(name) => Some(name.as_str()),
            Json::Arr(a) => {
                let names: Vec<&str> = a.iter().filter_map(Json::as_str).collect();
                names
                    .iter()
                    .find(|n| **n != "null")
                    .or(names.first())
                    .copied()
            }
            _ => None,
        };
    }
    if s.get("properties").is_some() {
        Some("object")
    } else if s.get("items").is_some() {
        Some("array")
    } else {
        None
    }
}

/// A local `$ref` (`#`, `#/definitions/X`, `#/$defs/X`,
/// `#/components/schemas/X`, any JSON pointer) against `root`.
fn resolve<'a>(root: &'a Json, r: &str) -> Option<&'a Json> {
    let pointer = r.strip_prefix('#')?;
    if pointer.is_empty() {
        return Some(root);
    }
    let pointer = pointer.strip_prefix('/')?;
    let mut at = root;
    for raw in pointer.split('/') {
        let seg = raw.replace("~1", "/").replace("~0", "~");
        at = match at {
            Json::Obj(_) => at.get(&seg)?,
            Json::Arr(a) => a.get(seg.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(at)
}

/// `allOf`'s samples as one: objects merged key by key (a later member's
/// key wins, in place), otherwise the first.
fn merge(parts: Vec<Json>) -> Json {
    if !parts.iter().all(|p| matches!(p, Json::Obj(_))) {
        return parts.into_iter().next().unwrap_or(Json::Null);
    }
    let mut out: Vec<(String, Json)> = Vec::new();
    for p in parts {
        let Json::Obj(m) = p else { continue };
        for (k, v) in m {
            match out.iter_mut().find(|(ok, _)| *ok == k) {
                Some(slot) => slot.1 = v,
                None => out.push((k, v)),
            }
        }
    }
    Json::Obj(out)
}

#[cfg(test)]
#[path = "schema_tests.rs"]
mod tests;
