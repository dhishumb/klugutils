//! Tests for the JSON Schema sample (`providers/schema.rs`).

use super::*;

fn j(text: &str) -> Json {
    Json::parse(text).unwrap_or_else(|| panic!("not JSON: {text}"))
}

/// The sample of `schema`, as compact text.
fn s(schema: &str) -> String {
    sample(&j(schema)).to_text()
}

#[test]
fn given_values_win_in_order() {
    assert_eq!(
        s(
            r#"{"type": "string", "default": "d", "examples": ["e"], "example": "x", "const": "c", "enum": ["a"]}"#
        ),
        r#""d""#
    );
    assert_eq!(
        s(r#"{"type": "string", "examples": ["e", "f"], "example": "x", "const": "c"}"#),
        r#""e""#
    );
    assert_eq!(
        s(r#"{"type": "string", "example": "x", "const": "c"}"#),
        r#""x""#
    );
    assert_eq!(
        s(r#"{"type": "string", "const": "c", "enum": ["a"]}"#),
        r#""c""#
    );
    assert_eq!(s(r#"{"type": "string", "enum": ["a", "b"]}"#), r#""a""#);
    // Used as is, whatever its shape.
    assert_eq!(
        s(r#"{"type": "object", "default": {"z": 1, "a": [true]}}"#),
        r#"{"z":1,"a":[true]}"#
    );
}

#[test]
fn local_refs_resolve_against_the_root() {
    for (defs, r) in [("definitions", "#/definitions/X"), ("$defs", "#/$defs/X")] {
        let schema = format!(
            r#"{{"type": "object", "properties": {{"x": {{"$ref": "{r}"}}}}, "{defs}": {{"X": {{"type": "integer"}}}}}}"#
        );
        assert_eq!(s(&schema), r#"{"x":0}"#, "{r}");
    }
    let schema = r##"{"$ref": "#/components/schemas/Body", "components": {"schemas": {"Body": {"type": "object", "properties": {"ok": {"type": "boolean"}}}}}}"##;
    assert_eq!(s(schema), r#"{"ok":false}"#);
    // Any pointer, `~1` = `/`; an array index.
    let schema = r##"{"properties": {"a": {"$ref": "#/x~1y/1"}}, "x/y": [{"type": "string"}, {"type": "number"}]}"##;
    assert_eq!(s(schema), r#"{"a":0}"#);
    // Unresolvable or remote: null.
    assert_eq!(
        s(r##"{"properties": {"a": {"$ref": "#/nowhere"}, "b": {"$ref": "other.json#/X"}}}"##),
        r#"{"a":null,"b":null}"#
    );
}

#[test]
fn all_of_merges_and_one_of_any_of_take_the_first() {
    let schema = r#"{"allOf": [
        {"type": "object", "properties": {"a": {"type": "string"}, "b": {"type": "string"}}},
        {"type": "object", "properties": {"b": {"type": "integer"}, "c": {"type": "boolean"}}}
    ]}"#;
    assert_eq!(
        s(schema),
        r#"{"a":"","b":0,"c":false}"#,
        "later wins, in place"
    );
    // Not all objects: the first.
    assert_eq!(
        s(r#"{"allOf": [{"type": "string"}, {"type": "object"}]}"#),
        r#""""#
    );
    assert_eq!(
        s(r#"{"oneOf": [{"type": "integer"}, {"type": "string"}]}"#),
        "0"
    );
    assert_eq!(
        s(r#"{"anyOf": [{"type": "boolean"}, {"type": "string"}]}"#),
        "false"
    );
}

#[test]
fn types_by_name_array_or_shape() {
    assert_eq!(s(r#"{"type": ["string", "null"]}"#), r#""""#);
    assert_eq!(s(r#"{"type": ["null", "integer"]}"#), "0");
    assert_eq!(s(r#"{"type": ["null"]}"#), "null");
    assert_eq!(
        s(r#"{"properties": {"a": {"type": "number"}}}"#),
        r#"{"a":0}"#
    );
    assert_eq!(s(r#"{"items": {"type": "string"}}"#), r#"[""]"#);
    assert_eq!(s(r#"{"type": "object"}"#), "{}");
    assert_eq!(s(r#"{"type": "array"}"#), "[]");
    assert_eq!(
        s(r#"{"type": "array", "items": [{"type": "integer"}, {"type": "string"}]}"#),
        "[0]",
        "a tuple: its first"
    );
    assert_eq!(s(r#"{"type": "null"}"#), "null");
    assert_eq!(s(r#"{"type": "mystery"}"#), "null");
    assert_eq!(s(r#"{"description": "nothing"}"#), "null");
    // Every property, in the schema's order (not only `required`).
    assert_eq!(
        s(
            r#"{"type": "object", "required": ["m"], "properties": {"z": {"type": "string"}, "m": {"type": "integer"}, "a": {"type": "boolean"}}}"#
        ),
        r#"{"z":"","m":0,"a":false}"#
    );
}

#[test]
fn a_realistic_schema() {
    let schema = r##"{
        "$schema": "http://json-schema.org/draft-07/schema#",
        "type": "object",
        "required": ["symbols"],
        "properties": {
            "symbols": {"type": "string", "description": "comma separated"},
            "quotetype": {"type": "string", "enum": ["D", "R"]},
            "limit": {"type": "integer", "default": 25},
            "pro": {"type": ["boolean", "null"]},
            "account": {"$ref": "#/definitions/Account"},
            "legs": {"type": "array", "items": {"$ref": "#/definitions/Leg"}},
            "extra": {"allOf": [
                {"type": "object", "properties": {"note": {"type": "string"}}},
                {"type": "object", "properties": {"tags": {"type": "array", "items": {"type": "string"}}}}
            ]}
        },
        "definitions": {
            "Account": {"type": "object", "properties": {"id": {"type": "string"}, "type": {"type": "string", "const": "brokerage"}}},
            "Leg": {"type": "object", "properties": {"side": {"enum": ["buy", "sell"]}, "qty": {"type": "number"}}}
        }
    }"##;
    let v = sample(&j(schema));
    assert_eq!(
        v.to_text(),
        r#"{"symbols":"","quotetype":"D","limit":25,"pro":false,"account":{"id":"","type":"brokerage"},"legs":[{"side":"buy","qty":0}],"extra":{"note":"","tags":[""]}}"#
    );
    assert_eq!(v.leaves(), 10);
    assert!(is_json_schema(&j(schema)));
}

#[test]
fn a_self_referencing_ref_ends_at_the_cap() {
    let schema = r##"{"$ref": "#/$defs/Node", "$defs": {"Node": {"type": "object", "properties": {"name": {"type": "string"}, "child": {"$ref": "#/$defs/Node"}}}}}"##;
    let v = sample(&j(schema));
    // Count the nesting: it stops, and within the cap.
    let mut depth = 0;
    let mut at = &v;
    while let Some(c) = at.get("child") {
        depth += 1;
        at = c;
    }
    assert!(depth > 0 && depth <= DEPTH, "{depth}: {}", v.to_text());
    // A bare self-reference: nothing.
    assert_eq!(s(r##"{"$ref": "#"}"##), "null");
}

#[test]
fn what_counts_as_a_schema() {
    for yes in [
        r#"{"type": "object"}"#,
        r#"{"type": ["string", "null"]}"#,
        r#"{"properties": {}}"#,
        r##"{"$ref": "#/x"}"##,
        r#"{"$schema": "x"}"#,
        r#"{"oneOf": []}"#,
        r#"{"$defs": {}}"#,
        r#"{"items": {}}"#,
    ] {
        assert!(is_json_schema(&j(yes)), "{yes}");
    }
    for no in [
        r#"{"input": {"symbols": "x"}, "providername": "p"}"#,
        r#"{"type": "equity", "limit": 5}"#,
        r#"{"items": 3}"#,
        r#"["type"]"#,
        r#""type""#,
    ] {
        assert!(!is_json_schema(&j(no)), "{no}");
    }
}

#[test]
fn json_keeps_its_order_and_counts_leaves() {
    let v = j(r#"{"b": 1, "a": {"y": [1, null, "s"], "x": {}}, "c": []}"#);
    assert_eq!(
        v.to_text(),
        r#"{"b":1,"a":{"y":[1,null,"s"],"x":{}},"c":[]}"#
    );
    assert_eq!(v.leaves(), 4);
    assert_eq!(j("1.5").to_text(), "1.5");
    assert_eq!(j(r#""q\"\n""#).to_text(), r#""q\"\n""#);
    assert!(Json::parse("not json {").is_none());
}
