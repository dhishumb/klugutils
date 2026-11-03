//! JSON-schema enforcement for constrained decoding.
//!
//! A request's schema (`format: {...}` on the Ollama wire,
//! `response_format.json_schema.schema` on the OpenAI one) is compiled
//! once into a small automaton ([`Schema`]), and a typed layer ([`Typed`])
//! follows the reply through it byte by byte, on top of the syntactic
//! pushdown in [`crate::json`]. A byte is accepted when JSON syntax allows
//! it *and* the schema does; the validator reports what each byte did
//! ([`Ev`]) so the typed layer never parses the text a second time.
//!
//! ## The subset
//!
//! Enforced: `type` (one name or a list), `properties`, `required`,
//! `additionalProperties` (a boolean or a schema), `items`, `minItems`,
//! `maxItems`, `enum`, `const`, `anyOf`, `oneOf` (as `anyOf`), and `$ref`
//! into `#/$defs/...` or `#/definitions/...` (or `#`, the root). Ignored
//! as annotations: `title`, `description`, `default`, `examples`,
//! `$schema`, `$id`, `$comment` (and `$defs` / `definitions`, which only
//! hold what `$ref` points at).
//!
//! Accepted and not enforced ([`UNENFORCED`]): `format`, `minimum`,
//! `maximum`, `exclusiveMinimum`, `exclusiveMaximum`, `multipleOf`,
//! `minLength`, `maxLength`, `pattern`, `uniqueItems`, `readOnly`, `writeOnly`,
//! `deprecated`, and OpenAPI's `nullable`. Schema generators (schemars
//! puts `format: "uint32"` and `minimum: 0` on every integer) emit them
//! on every schema, so refusing them would refuse every such client; the
//! shape is still enforced, the bounds are the caller's to check.
//! `pattern` constrains a string's characters, not its shape, exactly as
//! `minLength` and `maxLength` do, so it is accepted the same way: the
//! string is still a string, its characters are the caller's to check.
//! `nullable: true` beside a `type` adds `null` to it (OpenAPI 3.0.3:
//! without a `type` it has no effect). `uniqueItems` happens to hold
//! anyway: the syntactic layer refuses a repeated array element.
//!
//! Every other keyword is refused with a [`SchemaError`] naming it and
//! where it is (`patternProperties`, `allOf`, `not`, `if`,
//! `then`, `else`, `dependentRequired`, `dependentSchemas`,
//! `propertyNames`, `contains`, `unevaluatedProperties`, `prefixItems`,
//! a list under `items`, ...): a schema whose *shape* is enforced in
//! part would be worse than an honest refusal.
//!
//! Choices a caller can observe:
//!
//! - **Keys in any order**, each at most once, and `}` only once every
//!   `required` key is in. The key being written must be a prefix of a
//!   property not yet seen, or, where `additionalProperties` allows other
//!   keys, any key without a backslash escape (so an extra key can never
//!   spell a declared property in disguise).
//! - **No `type`** with object keywords (`properties`, `required`,
//!   `additionalProperties`) means an object, with array keywords an
//!   array; with neither, any value.
//! - **`integer`** refuses `.`, `e` and `E`, a `0` right after a leading
//!   `-` (`-0` reads back as the float `-0.0`), and a nineteenth digit
//!   ([`MAX_INTEGER_DIGITS`]): every integer the automaton lets through
//!   fits an `i64`.
//! - **`enum` / `const`** match the value's compact spelling as
//!   serde_json writes it: `"a\"b"` for a string with a quote, keys in
//!   sorted order and no whitespace inside an object value.
//! - **`anyOf`**: alternatives that begin with different bytes are told
//!   apart by the first byte; those that share it (two object shapes)
//!   are followed side by side until one fails. At most
//!   [`MAX_ALTERNATIVES`] may share a first byte; a schema needing more
//!   is refused. `anyOf`, `oneOf`, `$ref` and `enum` take no sibling
//!   keywords other than annotations (`enum` and `const` may sit beside
//!   `type`).
//! - **Discriminated unions**: object alternatives that all require one
//!   property whose schema is a single value (`const`, or a one-value
//!   `enum`), a different value in each — what serde's
//!   `#[serde(tag = "type")]` and schemars emit — compile to one object
//!   frame instead of side-by-side readings, so they are not held to
//!   [`MAX_ALTERNATIVES`] (up to [`MAX_UNION_ALTERNATIVES`]
//!   alternatives, [`MAX_UNION_KEYS`] distinct keys between them). Keys
//!   may come in any order: until the tag's value is read, a key is
//!   offered when some alternative still consistent with the keys so far
//!   allows it, and each key narrows that set; once one alternative is
//!   left, the frame is that alternative's object. A key no live
//!   alternative allows is refused, as is `}` before some live
//!   alternative has all its required keys.
//! - **The top level** must allow an object or an array.
//! - The syntactic layer's own bounds still hold: 32 levels of nesting,
//!   128 elements per array, 4096 bytes per string, distinct array
//!   elements. `minItems` above 128 is refused (it could not be met).

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;

use crate::json::{Ev, Evs, JsonValidator};

/// Most properties one object schema may declare (`required` names not
/// in `properties` included): seen keys are a 64-bit set.
pub const MAX_PROPERTIES: usize = 64;

/// Most `anyOf` alternatives that may begin with the same byte (and so
/// be followed side by side).
pub const MAX_ALTERNATIVES: usize = 8;

/// Most object alternatives one discriminated union may have (the live
/// set is a 64-bit mask).
pub const MAX_UNION_ALTERNATIVES: usize = 64;

/// Most distinct property names across one discriminated union's
/// alternatives (the keys seen are a 128-bit set).
pub const MAX_UNION_KEYS: usize = 128;

/// Deepest a schema may nest, and longest a chain of `$ref`s may be.
pub const MAX_DEPTH: usize = 32;

/// Most alternative readings followed at once over the whole document.
/// Each level is held to [`MAX_ALTERNATIVES`], and a discriminated
/// union's readings to its alternatives (one each while its tag's value
/// is being read, at most [`MAX_UNION_ALTERNATIVES`]); nested unions
/// could multiply past this, and the readings beyond it are dropped (the
/// reply is still never accepted outside the schema).
const MAX_THREADS: usize = 2 * MAX_UNION_ALTERNATIVES;

/// Most digits an `integer` may have: every such value fits an `i64`
/// (a 19-digit one may not, and serde reads it back as a float).
pub const MAX_INTEGER_DIGITS: u8 = 18;

/// Longest string the syntactic layer lets a value hold.
const MAX_STRING_BYTES: usize = 4096;

/// Most elements the syntactic layer lets an array hold.
const MAX_ARRAY_ELEMENTS: u32 = 128;

/// Keywords that only describe; they do not constrain.
const ANNOTATIONS: &[&str] = &[
    "title",
    "description",
    "default",
    "examples",
    "$schema",
    "$id",
    "$comment",
    "$defs",
    "definitions",
];

/// Keywords accepted and not enforced: value constraints the automaton
/// does not check (bounds, lengths, formats) and OpenAPI's metadata.
/// `nullable` is the one with an effect: beside a `type` it adds `null`.
pub const UNENFORCED: &[&str] = &[
    "format",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
    "minLength",
    "maxLength",
    "pattern",
    "uniqueItems",
    "readOnly",
    "writeOnly",
    "deprecated",
    "nullable",
];

/// A keyword that does not shape the value: an annotation, or one
/// accepted without being enforced.
fn ignored(k: &str) -> bool {
    ANNOTATIONS.contains(&k) || UNENFORCED.contains(&k)
}

/// Keywords enforced.
const SUPPORTED: &[&str] = &[
    "type",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "minItems",
    "maxItems",
    "enum",
    "const",
    "anyOf",
    "oneOf",
    "$ref",
];

/// Why a schema was refused. `Display` is the whole message, naming the
/// keyword and its JSON-pointer path, as a 400 should carry it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaError {
    /// The keyword at fault (`patternProperties`, `minItems`, `$ref`, ...).
    pub keyword: String,
    /// Where: a JSON pointer into the schema (`#/properties/name`).
    pub path: String,
    /// The full message.
    pub message: String,
}

impl std::fmt::Display for SchemaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SchemaError {}

impl SchemaError {
    fn unsupported(keyword: &str, path: &str) -> Self {
        Self {
            keyword: keyword.to_string(),
            path: path.to_string(),
            message: format!(
                "unsupported JSON schema keyword `{keyword}` at `{path}`: only type, properties, \
                 required, additionalProperties, items, minItems, maxItems, enum, const, anyOf, \
                 oneOf and $ref are enforced (format, minimum, maximum, exclusiveMinimum, \
                 exclusiveMaximum, multipleOf, minLength, maxLength, pattern, uniqueItems, readOnly, \
                 writeOnly, deprecated and nullable are accepted and not enforced)"
            ),
        }
    }

    fn invalid(keyword: &str, path: &str, why: impl std::fmt::Display) -> Self {
        Self {
            keyword: keyword.to_string(),
            path: path.to_string(),
            message: format!("invalid JSON schema: `{keyword}` at `{path}`: {why}"),
        }
    }
}

type NodeId = u32;

/// One way a value may look. A schema node is a list of these.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Alt {
    /// Any JSON value.
    Any,
    Object(u32),
    Array(u32),
    String,
    Number {
        integer: bool,
    },
    Bool,
    Null,
    /// One of a fixed set of values (`enum` / `const`), by spelling.
    Literal(u32),
    /// An object that is one of a discriminated union's alternatives.
    Union(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Prop {
    /// The key as it appears between the quotes (JSON-escaped).
    name: Vec<u8>,
    node: NodeId,
    /// The property's schema is `false`: the key may not appear.
    never: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Additional {
    No,
    Node(NodeId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ObjSpec {
    props: Vec<Prop>,
    required: u64,
    additional: Additional,
}

impl ObjSpec {
    fn can_add_key(&self, seen: u64) -> bool {
        self.additional != Additional::No
            || self
                .props
                .iter()
                .enumerate()
                .any(|(i, p)| !p.never && seen & (1 << i) == 0)
    }
}

/// What one key is to one alternative of a discriminated union.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    /// Not declared: an extra key, if the alternative takes them.
    Absent,
    /// The alternative's property at this index.
    Prop(u8),
    /// Declared with the schema `false`: never allowed.
    Never,
}

/// A discriminated union of object alternatives, followed as one frame
/// (see the module docs).
#[derive(Debug, Clone, PartialEq, Eq)]
struct UnionSpec {
    /// Each alternative's object.
    objs: Vec<u32>,
    /// Every property name any alternative declares (JSON-escaped).
    keys: Vec<Vec<u8>>,
    /// `slots[a][k]`: what `keys[k]` is to alternative `a`.
    slots: Vec<Vec<Slot>>,
    /// Per key, the alternatives that declare it (and allow it).
    declares: Vec<u64>,
    /// Per alternative, the keys it requires.
    required: Vec<u128>,
    /// The alternatives that take keys they do not declare.
    extra: u64,
}

impl UnionSpec {
    fn can_add_key(&self, live: u64, seen: u128) -> bool {
        live & self.extra != 0
            || self
                .declares
                .iter()
                .enumerate()
                .any(|(k, d)| d & live != 0 && seen & (1 << k) == 0)
    }

    fn can_close(&self, live: u64, seen: u128) -> bool {
        bits(live).any(|a| self.required[a] & !seen == 0)
    }

    /// The keys seen, as alternative `a`'s object frame counts them.
    fn narrow(&self, a: usize, seen: u128) -> u64 {
        let mut out = 0u64;
        for (k, slot) in self.slots[a].iter().enumerate() {
            if let (true, Slot::Prop(i)) = (seen & (1 << k) != 0, slot) {
                out |= 1 << i;
            }
        }
        out
    }
}

/// The indices of the set bits of `m`, lowest first.
fn bits(m: u64) -> impl Iterator<Item = usize> {
    (0..64).filter(move |i| m & (1 << i) != 0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ArrSpec {
    items: NodeId,
    min: u32,
    max: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct TrieNode {
    edges: Vec<(u8, u32)>,
    terminal: bool,
}

/// The spellings of an `enum` / `const` value set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Trie {
    nodes: Vec<TrieNode>,
    /// The spellings it was built from (to merge tries in a union).
    values: Vec<Vec<u8>>,
}

impl Trie {
    fn from_values(mut values: Vec<Vec<u8>>) -> Self {
        values.sort();
        values.dedup();
        let mut t = Trie {
            nodes: vec![TrieNode::default()],
            values: Vec::new(),
        };
        for v in &values {
            let mut at = 0usize;
            for &b in v {
                at = match t.nodes[at].edges.iter().find(|e| e.0 == b) {
                    Some(&(_, next)) => next as usize,
                    None => {
                        t.nodes.push(TrieNode::default());
                        let next = t.nodes.len() - 1;
                        t.nodes[at].edges.push((b, next as u32));
                        next
                    }
                };
            }
            t.nodes[at].terminal = true;
        }
        t.values = values;
        t
    }

    fn step(&self, at: u32, b: u8) -> Option<u32> {
        self.nodes[at as usize]
            .edges
            .iter()
            .find(|e| e.0 == b)
            .map(|e| e.1)
    }

    fn starts_with(&self, b: u8) -> bool {
        self.step(0, b).is_some()
    }
}

/// A compiled schema: the automaton a [`Typed`] layer walks. Built by
/// [`Schema::compile`]; shared across a request's trial copies by `Arc`.
#[derive(Debug, Clone)]
pub struct Schema {
    nodes: Vec<Vec<Alt>>,
    objs: Vec<ObjSpec>,
    arrs: Vec<ArrSpec>,
    tries: Vec<Trie>,
    unions: Vec<UnionSpec>,
    root: NodeId,
    /// The schema as compact JSON (keys sorted): what the audit hashes.
    source: String,
}

impl PartialEq for Schema {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
    }
}

impl Eq for Schema {}

impl Schema {
    /// Compile `schema`, or refuse it naming the keyword and path that
    /// cannot be enforced.
    pub fn compile(schema: &Value) -> Result<Self, SchemaError> {
        let mut c = Compiler {
            doc: schema,
            s: Schema {
                nodes: Vec::new(),
                objs: Vec::new(),
                arrs: Vec::new(),
                tries: Vec::new(),
                unions: Vec::new(),
                root: 0,
                source: serde_json::to_string(schema).unwrap_or_default(),
            },
            refs: HashMap::new(),
            in_progress: Vec::new(),
            any: 0,
        };
        c.any = c.alloc(vec![Alt::Any]);
        let root = c.node(schema, "#", 0, 0)?;
        c.s.root = root;
        let (object, array) = c.s.top_kinds();
        if !object && !array {
            return Err(SchemaError::invalid(
                "type",
                "#",
                "the top level must allow an object or an array",
            ));
        }
        Ok(c.s)
    }

    /// How many discriminated unions the schema compiled to (each one
    /// object frame instead of side-by-side readings). For tests.
    #[doc(hidden)]
    pub fn discriminated_unions(&self) -> usize {
        self.unions.len()
    }

    /// The schema as compact JSON with keys sorted: the text the audit
    /// record's `schema_sha256` is the hash of.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Whether the top-level value may be an object, and an array. Any
    /// value (`{}`) at the top means an object, as plain JSON mode does.
    pub fn top_kinds(&self) -> (bool, bool) {
        let alts = &self.nodes[self.root as usize];
        let object = alts.iter().any(|a| match a {
            Alt::Any | Alt::Object(_) | Alt::Union(_) => true,
            Alt::Literal(t) => self.tries[*t as usize].starts_with(b'{'),
            _ => false,
        });
        let array = alts.iter().any(|a| match a {
            Alt::Array(_) => true,
            Alt::Literal(t) => self.tries[*t as usize].starts_with(b'['),
            _ => false,
        });
        (object, array)
    }

    /// Check a parsed value against the schema, as the automaton would
    /// judge its compact spelling (`integer` as a number without a
    /// fraction or exponent in its spelling, `enum` by spelling). For
    /// tests and for checking a finished reply; not on the decode path.
    pub fn validate(&self, value: &Value) -> bool {
        self.validate_node(self.root, value)
    }

    fn validate_node(&self, node: NodeId, v: &Value) -> bool {
        self.nodes[node as usize].iter().any(|alt| match (alt, v) {
            (Alt::Any, _) => true,
            (Alt::Null, Value::Null) => true,
            (Alt::Bool, Value::Bool(_)) => true,
            (Alt::String, Value::String(_)) => true,
            (Alt::Number { integer }, Value::Number(n)) => {
                !integer || !n.to_string().contains(['.', 'e', 'E'])
            }
            (Alt::Literal(t), _) => {
                let spelled = serde_json::to_vec(v).unwrap_or_default();
                self.tries[*t as usize].values.contains(&spelled)
            }
            (Alt::Array(a), Value::Array(items)) => {
                let spec = &self.arrs[*a as usize];
                let n = items.len() as u32;
                n >= spec.min
                    && n <= spec.max
                    && items.iter().all(|i| self.validate_node(spec.items, i))
            }
            (Alt::Object(o), Value::Object(map)) => self.validate_object(*o, map),
            (Alt::Union(u), Value::Object(map)) => self.unions[*u as usize]
                .objs
                .iter()
                .any(|&o| self.validate_object(o, map)),
            _ => false,
        })
    }

    fn validate_object(&self, obj: u32, map: &serde_json::Map<String, Value>) -> bool {
        let spec = &self.objs[obj as usize];
        let mut seen = 0u64;
        for (k, val) in map {
            let name = escaped(k);
            let node = match spec.props.iter().position(|p| p.name == name) {
                Some(i) if spec.props[i].never => return false,
                Some(i) => {
                    seen |= 1 << i;
                    spec.props[i].node
                }
                None => match spec.additional {
                    Additional::No => return false,
                    Additional::Node(n) => n,
                },
            };
            if !self.validate_node(node, val) {
                return false;
            }
        }
        spec.required & !seen == 0
    }
}

/// A string as it appears between the quotes in compact JSON.
fn escaped(s: &str) -> Vec<u8> {
    let quoted = serde_json::to_vec(s).unwrap_or_default();
    quoted[1..quoted.len() - 1].to_vec()
}

struct Compiler<'a> {
    doc: &'a Value,
    s: Schema,
    /// Each `$ref` target compiled so far, by pointer.
    refs: HashMap<String, NodeId>,
    /// `$ref` targets whose alternatives are being worked out: reaching
    /// one again without an object or array in between is a cycle.
    in_progress: Vec<String>,
    /// The node that is any value.
    any: NodeId,
}

impl<'a> Compiler<'a> {
    fn alloc(&mut self, alts: Vec<Alt>) -> NodeId {
        self.s.nodes.push(alts);
        (self.s.nodes.len() - 1) as NodeId
    }

    /// The node for the schema `v` at `path`: a `$ref` alone is its
    /// target's node (shared, so recursion through containers closes on
    /// itself); anything else a new node.
    fn node(
        &mut self,
        v: &Value,
        path: &str,
        depth: usize,
        hops: usize,
    ) -> Result<NodeId, SchemaError> {
        if let Some(ptr) = lone_ref(v) {
            let id = self.ref_node(&ptr, path, depth, hops)?;
            return Ok(id);
        }
        let alts = self.alts(v, path, depth, hops)?;
        Ok(self.alloc(alts))
    }

    fn ref_node(
        &mut self,
        ptr: &str,
        path: &str,
        depth: usize,
        hops: usize,
    ) -> Result<NodeId, SchemaError> {
        if let Some(&id) = self.refs.get(ptr) {
            return Ok(id);
        }
        if hops >= MAX_DEPTH {
            return Err(SchemaError::invalid(
                "$ref",
                path,
                format!("more than {MAX_DEPTH} `$ref`s in a chain"),
            ));
        }
        let target = self.resolve(ptr, path)?;
        let id = self.alloc(Vec::new());
        self.refs.insert(ptr.to_string(), id);
        self.in_progress.push(ptr.to_string());
        let alts = self.alts(target, ptr, depth + 1, hops + 1);
        self.in_progress.pop();
        self.s.nodes[id as usize] = alts?;
        Ok(id)
    }

    fn resolve(&self, ptr: &str, path: &str) -> Result<&'a Value, SchemaError> {
        let doc: &'a Value = self.doc;
        if ptr == "#" {
            return Ok(doc);
        }
        let ok = ptr.starts_with("#/$defs/") || ptr.starts_with("#/definitions/");
        if !ok {
            return Err(SchemaError::invalid(
                "$ref",
                path,
                format!("`{ptr}`: only `#`, `#/$defs/...` and `#/definitions/...` are followed"),
            ));
        }
        let mut at = doc;
        for part in ptr[2..].split('/') {
            let key = part.replace("~1", "/").replace("~0", "~");
            at = at.get(&key).ok_or_else(|| {
                SchemaError::invalid("$ref", path, format!("`{ptr}` points at nothing"))
            })?;
        }
        Ok(at)
    }

    /// The alternatives of the schema `v`, flattened through `anyOf`,
    /// `oneOf` and `$ref`.
    fn alts(
        &mut self,
        v: &Value,
        path: &str,
        depth: usize,
        hops: usize,
    ) -> Result<Vec<Alt>, SchemaError> {
        if depth > MAX_DEPTH {
            // Name what did the nesting: `$ref`s if any were followed,
            // else the innermost nesting keyword on the path.
            let keyword = if hops > 0 {
                "$ref"
            } else {
                path.rsplit('/')
                    .find(|s| {
                        matches!(
                            *s,
                            "properties" | "items" | "additionalProperties" | "anyOf" | "oneOf"
                        )
                    })
                    .unwrap_or("type")
            };
            return Err(SchemaError::invalid(
                keyword,
                path,
                format!("the schema nests deeper than {MAX_DEPTH} levels"),
            ));
        }
        let map = match v {
            Value::Bool(true) => return Ok(vec![Alt::Any]),
            Value::Bool(false) => return Ok(Vec::new()),
            Value::Object(m) => m,
            _ => {
                return Err(SchemaError::invalid(
                    "type",
                    path,
                    "a schema must be an object or a boolean",
                ));
            }
        };
        for k in map.keys() {
            if !ignored(k) && !SUPPORTED.contains(&k.as_str()) {
                return Err(SchemaError::unsupported(k, path));
            }
        }
        let constraining: Vec<&str> = map
            .keys()
            .map(String::as_str)
            .filter(|k| !ignored(k))
            .collect();
        let alone = |kw: &str, allowed: &[&str]| -> Result<(), SchemaError> {
            match constraining
                .iter()
                .find(|k| **k != kw && !allowed.contains(k))
            {
                Some(other) => Err(SchemaError::invalid(
                    other,
                    path,
                    format!("`{other}` beside `{kw}` is not supported; put it inside"),
                )),
                None => Ok(()),
            }
        };

        if let Some(r) = map.get("$ref") {
            alone("$ref", &[])?;
            let Some(ptr) = r.as_str() else {
                return Err(SchemaError::invalid("$ref", path, "must be a string"));
            };
            let id = self.ref_node(ptr, path, depth, hops)?;
            if self.in_progress.iter().any(|p| p == ptr) {
                return Err(SchemaError::invalid(
                    "$ref",
                    path,
                    format!("`{ptr}` refers back to itself with no object or array in between"),
                ));
            }
            return Ok(self.s.nodes[id as usize].clone());
        }

        let union = match (map.get("anyOf"), map.get("oneOf")) {
            (Some(_), Some(_)) => {
                return Err(SchemaError::invalid(
                    "oneOf",
                    path,
                    "`anyOf` and `oneOf` together are not supported",
                ));
            }
            (Some(u), None) => Some(("anyOf", u)),
            (None, Some(u)) => Some(("oneOf", u)),
            (None, None) => None,
        };
        if let Some((kw, list)) = union {
            alone(kw, &[])?;
            let Some(list) = list.as_array().filter(|l| !l.is_empty()) else {
                return Err(SchemaError::invalid(kw, path, "must be a non-empty array"));
            };
            let mut out = Vec::new();
            for (i, alt) in list.iter().enumerate() {
                let sub = format!("{path}/{kw}/{i}");
                out.extend(self.alts(alt, &sub, depth + 1, hops)?);
            }
            let out = self.discriminate(out, kw, path)?;
            let out = self.normalize(out);
            self.check_lockstep(&out, kw, path)?;
            return Ok(out);
        }

        let types = match map.get("type") {
            None => None,
            Some(Value::String(t)) => Some(vec![t.clone()]),
            Some(Value::Array(ts)) if !ts.is_empty() => {
                let mut out = Vec::new();
                for t in ts {
                    match t.as_str() {
                        Some(t) => out.push(t.to_string()),
                        None => {
                            return Err(SchemaError::invalid(
                                "type",
                                path,
                                "names must be strings",
                            ));
                        }
                    }
                }
                Some(out)
            }
            Some(_) => {
                return Err(SchemaError::invalid(
                    "type",
                    path,
                    "must be a type name or a non-empty list of them",
                ));
            }
        };
        if let Some(ts) = &types {
            for t in ts {
                if !matches!(
                    t.as_str(),
                    "object" | "array" | "string" | "integer" | "number" | "boolean" | "null"
                ) {
                    return Err(SchemaError::invalid(
                        "type",
                        path,
                        format!("unknown type `{t}`"),
                    ));
                }
            }
        }
        // OpenAPI's `nullable: true` adds `null` to an explicit `type`
        // (and has no effect without one, as OpenAPI 3.0.3 says).
        let types = match (types, map.get("nullable")) {
            (Some(mut ts), Some(Value::Bool(true))) => {
                if !ts.iter().any(|t| t == "null") {
                    ts.push("null".to_string());
                }
                Some(ts)
            }
            (types, _) => types,
        };

        let literal = match (map.get("enum"), map.get("const")) {
            (Some(_), Some(_)) => {
                return Err(SchemaError::invalid(
                    "const",
                    path,
                    "`enum` and `const` together are not supported",
                ));
            }
            (Some(e), None) => {
                alone("enum", &["type"])?;
                let Some(values) = e.as_array() else {
                    return Err(SchemaError::invalid("enum", path, "must be an array"));
                };
                Some(("enum", values.clone()))
            }
            (None, Some(c)) => {
                alone("const", &["type"])?;
                Some(("const", vec![c.clone()]))
            }
            (None, None) => None,
        };
        if let Some((kw, values)) = literal {
            let mut spellings = Vec::new();
            for v in &values {
                if let Some(ts) = &types {
                    if !ts.iter().any(|t| value_has_type(v, t)) {
                        continue;
                    }
                }
                let spelled = serde_json::to_vec(v).unwrap_or_default();
                if spelled.len() > MAX_STRING_BYTES {
                    return Err(SchemaError::invalid(
                        kw,
                        path,
                        format!("a value longer than {MAX_STRING_BYTES} bytes cannot be written"),
                    ));
                }
                spellings.push(spelled);
            }
            if spellings.is_empty() {
                return Ok(Vec::new());
            }
            self.s.tries.push(Trie::from_values(spellings));
            return Ok(vec![Alt::Literal((self.s.tries.len() - 1) as u32)]);
        }

        let has = |k: &str| map.contains_key(k);
        let object_kw = has("properties") || has("required") || has("additionalProperties");
        let array_kw = has("items") || has("minItems") || has("maxItems");
        let types = match types {
            Some(ts) => ts,
            None if object_kw && array_kw => {
                return Err(SchemaError::invalid(
                    "type",
                    path,
                    "object and array keywords without a `type` saying which",
                ));
            }
            None if object_kw => vec!["object".to_string()],
            None if array_kw => vec!["array".to_string()],
            None => return Ok(vec![Alt::Any]),
        };
        let mut out = Vec::new();
        for t in &types {
            out.push(match t.as_str() {
                "object" => Alt::Object(self.object(map, path, depth, hops)?),
                "array" => Alt::Array(self.array(map, path, depth, hops)?),
                "string" => Alt::String,
                "integer" => Alt::Number { integer: true },
                "number" => Alt::Number { integer: false },
                "boolean" => Alt::Bool,
                _ => Alt::Null,
            });
        }
        Ok(self.normalize(out))
    }

    fn object(
        &mut self,
        map: &serde_json::Map<String, Value>,
        path: &str,
        depth: usize,
        hops: usize,
    ) -> Result<u32, SchemaError> {
        let additional = match map.get("additionalProperties") {
            None | Some(Value::Bool(true)) => Additional::Node(self.any),
            Some(Value::Bool(false)) => Additional::No,
            Some(v @ Value::Object(_)) => {
                let sub = format!("{path}/additionalProperties");
                let n = self.node(v, &sub, depth + 1, hops)?;
                if self.s.nodes[n as usize].is_empty() && lone_ref(v).is_none() {
                    Additional::No
                } else {
                    Additional::Node(n)
                }
            }
            Some(_) => {
                return Err(SchemaError::invalid(
                    "additionalProperties",
                    path,
                    "must be a boolean or a schema",
                ));
            }
        };
        let mut props: Vec<Prop> = Vec::new();
        match map.get("properties") {
            None => {}
            Some(Value::Object(ps)) => {
                if ps.len() > MAX_PROPERTIES {
                    return Err(SchemaError::invalid(
                        "properties",
                        path,
                        format!("more than {MAX_PROPERTIES} properties in one object"),
                    ));
                }
                for (name, v) in ps {
                    let sub = format!(
                        "{path}/properties/{}",
                        name.replace('~', "~0").replace('/', "~1")
                    );
                    let node = self.node(v, &sub, depth + 1, hops)?;
                    let never = matches!(v, Value::Bool(false))
                        || (lone_ref(v).is_none() && self.s.nodes[node as usize].is_empty());
                    props.push(Prop {
                        name: escaped(name),
                        node,
                        never,
                    });
                }
            }
            Some(_) => {
                return Err(SchemaError::invalid(
                    "properties",
                    path,
                    "must be an object",
                ));
            }
        }
        let mut required = 0u64;
        match map.get("required") {
            None => {}
            Some(Value::Array(names)) => {
                for n in names {
                    let Some(n) = n.as_str() else {
                        return Err(SchemaError::invalid(
                            "required",
                            path,
                            "names must be strings",
                        ));
                    };
                    let name = escaped(n);
                    let i = match props.iter().position(|p| p.name == name) {
                        Some(i) => i,
                        None => {
                            let Additional::Node(node) = additional else {
                                return Err(SchemaError::invalid(
                                    "required",
                                    path,
                                    format!(
                                        "`{n}` is required but not in `properties`, and \
                                         `additionalProperties` is false"
                                    ),
                                ));
                            };
                            props.push(Prop {
                                name,
                                node,
                                never: false,
                            });
                            props.len() - 1
                        }
                    };
                    if props[i].never {
                        return Err(SchemaError::invalid(
                            "required",
                            path,
                            format!("`{n}` is required but its schema is false"),
                        ));
                    }
                    if i >= MAX_PROPERTIES {
                        return Err(SchemaError::invalid(
                            "required",
                            path,
                            format!("more than {MAX_PROPERTIES} properties in one object"),
                        ));
                    }
                    required |= 1 << i;
                }
            }
            Some(_) => {
                return Err(SchemaError::invalid(
                    "required",
                    path,
                    "must be an array of names",
                ));
            }
        }
        self.s.objs.push(ObjSpec {
            props,
            required,
            additional,
        });
        Ok((self.s.objs.len() - 1) as u32)
    }

    fn array(
        &mut self,
        map: &serde_json::Map<String, Value>,
        path: &str,
        depth: usize,
        hops: usize,
    ) -> Result<u32, SchemaError> {
        let count = |kw: &str| -> Result<Option<u32>, SchemaError> {
            match map.get(kw) {
                None => Ok(None),
                Some(v) => v
                    .as_u64()
                    .map(|n| Some(n.min(u32::MAX as u64) as u32))
                    .ok_or_else(|| {
                        SchemaError::invalid(kw, path, "must be a non-negative integer")
                    }),
            }
        };
        let min = count("minItems")?.unwrap_or(0);
        let mut max = count("maxItems")?.unwrap_or(u32::MAX);
        if min > max {
            return Err(SchemaError::invalid(
                "minItems",
                path,
                "is above `maxItems`",
            ));
        }
        if min > MAX_ARRAY_ELEMENTS {
            return Err(SchemaError::invalid(
                "minItems",
                path,
                format!(
                    "above {MAX_ARRAY_ELEMENTS} cannot be met (arrays hold at most {MAX_ARRAY_ELEMENTS} elements)"
                ),
            ));
        }
        let items = match map.get("items") {
            None | Some(Value::Bool(true)) => self.any,
            Some(Value::Bool(false)) => {
                max = 0;
                self.any
            }
            Some(v @ Value::Object(_)) => {
                let sub = format!("{path}/items");
                let n = self.node(v, &sub, depth + 1, hops)?;
                if self.s.nodes[n as usize].is_empty() && lone_ref(v).is_none() {
                    max = 0;
                }
                n
            }
            Some(Value::Array(_)) => {
                return Err(SchemaError::invalid(
                    "items",
                    path,
                    "a list of schemas (tuple validation) is not supported",
                ));
            }
            Some(_) => {
                return Err(SchemaError::invalid("items", path, "must be a schema"));
            }
        };
        if min > max {
            return Err(SchemaError::invalid(
                "minItems",
                path,
                "cannot be met: the items' schema admits nothing",
            ));
        }
        self.s.arrs.push(ArrSpec { items, min, max });
        Ok((self.s.arrs.len() - 1) as u32)
    }

    /// Simplify a union: any value swallows the rest, `number` swallows
    /// `integer`, value sets merge, duplicates go.
    fn normalize(&mut self, alts: Vec<Alt>) -> Vec<Alt> {
        if alts.contains(&Alt::Any) {
            return vec![Alt::Any];
        }
        let number = alts.contains(&Alt::Number { integer: false });
        let mut values: Vec<Vec<u8>> = Vec::new();
        let mut lits = 0;
        let mut out: Vec<Alt> = Vec::new();
        for a in alts {
            match a {
                Alt::Literal(t) => {
                    lits += 1;
                    values.extend(self.s.tries[t as usize].values.iter().cloned());
                    if lits == 1 {
                        out.push(Alt::Literal(t));
                    }
                }
                Alt::Number { integer: true } if number => {}
                a => {
                    if !out.contains(&a) {
                        out.push(a);
                    }
                }
            }
        }
        if lits > 1 {
            self.s.tries.push(Trie::from_values(values));
            let merged = (self.s.tries.len() - 1) as u32;
            for a in &mut out {
                if let Alt::Literal(t) = a {
                    *t = merged;
                }
            }
        }
        out
    }

    /// Merge a union's object alternatives into one discriminated union
    /// when they have a tag: a property every one of them requires whose
    /// schema is a single value, a different one in each. The other
    /// alternatives (and objects without a tag) are left as they are.
    fn discriminate(
        &mut self,
        alts: Vec<Alt>,
        kw: &str,
        path: &str,
    ) -> Result<Vec<Alt>, SchemaError> {
        let objs: Vec<u32> = alts
            .iter()
            .filter_map(|a| match a {
                Alt::Object(o) => Some(*o),
                _ => None,
            })
            .collect();
        if objs.len() < 2 || !self.has_tag(&objs) {
            return Ok(alts);
        }
        if objs.len() > MAX_UNION_ALTERNATIVES {
            return Err(SchemaError::invalid(
                kw,
                path,
                format!(
                    "{} object alternatives; a discriminated union takes at most \
                     {MAX_UNION_ALTERNATIVES}",
                    objs.len()
                ),
            ));
        }
        let mut keys: Vec<Vec<u8>> = Vec::new();
        for &o in &objs {
            for p in &self.s.objs[o as usize].props {
                if !keys.contains(&p.name) {
                    keys.push(p.name.clone());
                }
            }
        }
        if keys.len() > MAX_UNION_KEYS {
            return Err(SchemaError::invalid(
                kw,
                path,
                format!(
                    "{} distinct keys across the alternatives; a discriminated union takes at \
                     most {MAX_UNION_KEYS}",
                    keys.len()
                ),
            ));
        }
        let mut spec = UnionSpec {
            objs: objs.clone(),
            keys,
            slots: Vec::new(),
            declares: Vec::new(),
            required: Vec::new(),
            extra: 0,
        };
        spec.declares = vec![0; spec.keys.len()];
        for (a, &o) in objs.iter().enumerate() {
            let obj = &self.s.objs[o as usize];
            let mut slots = vec![Slot::Absent; spec.keys.len()];
            let mut required = 0u128;
            for (i, p) in obj.props.iter().enumerate() {
                let k = spec.keys.iter().position(|n| *n == p.name).unwrap_or(0);
                if p.never {
                    slots[k] = Slot::Never;
                } else {
                    slots[k] = Slot::Prop(i as u8);
                    spec.declares[k] |= 1 << a;
                }
                if obj.required & (1 << i) != 0 {
                    required |= 1 << k;
                }
            }
            if obj.additional != Additional::No {
                spec.extra |= 1 << a;
            }
            spec.slots.push(slots);
            spec.required.push(required);
        }
        self.s.unions.push(spec);
        let union = Alt::Union((self.s.unions.len() - 1) as u32);
        let mut out = vec![union];
        out.extend(alts.into_iter().filter(|a| !matches!(a, Alt::Object(_))));
        Ok(out)
    }

    /// Whether a set of object alternatives has a tag: a property every
    /// alternative requires with a single-value schema, the values all
    /// different.
    fn has_tag(&self, objs: &[u32]) -> bool {
        let first = &self.s.objs[objs[0] as usize];
        'candidate: for (i, p) in first.props.iter().enumerate() {
            if first.required & (1 << i) == 0 {
                continue;
            }
            let mut values: Vec<&[u8]> = Vec::new();
            for &o in objs {
                let obj = &self.s.objs[o as usize];
                let Some(j) = obj.props.iter().position(|q| q.name == p.name) else {
                    continue 'candidate;
                };
                if obj.required & (1 << j) == 0 || obj.props[j].never {
                    continue 'candidate;
                }
                let value = match self.s.nodes[obj.props[j].node as usize].as_slice() {
                    [Alt::Literal(t)] => match self.s.tries[*t as usize].values.as_slice() {
                        [v] => v.as_slice(),
                        _ => continue 'candidate,
                    },
                    _ => continue 'candidate,
                };
                if values.contains(&value) {
                    continue 'candidate;
                }
                values.push(value);
            }
            return true;
        }
        false
    }

    /// Refuse a union with more than [`MAX_ALTERNATIVES`] alternatives
    /// that begin with the same byte.
    fn check_lockstep(&self, alts: &[Alt], kw: &str, path: &str) -> Result<(), SchemaError> {
        for (b, what) in [(b'{', "`{`"), (b'[', "`[`"), (b'"', "a quote")] {
            let n = alts
                .iter()
                .filter(|a| match a {
                    Alt::Object(_) | Alt::Union(_) => b == b'{',
                    Alt::Array(_) => b == b'[',
                    Alt::String => b == b'"',
                    Alt::Literal(t) => self.s.tries[*t as usize].starts_with(b),
                    _ => false,
                })
                .count();
            if n > MAX_ALTERNATIVES {
                return Err(SchemaError::invalid(
                    kw,
                    path,
                    format!(
                        "{n} alternatives begin with {what}; at most {MAX_ALTERNATIVES} can be \
                         followed side by side"
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// The pointer of a schema that is a `$ref` and nothing else but
/// annotations.
fn lone_ref(v: &Value) -> Option<String> {
    let map = v.as_object()?;
    let ptr = map.get("$ref")?.as_str()?;
    map.keys()
        .all(|k| k == "$ref" || ignored(k))
        .then(|| ptr.to_string())
}

fn value_has_type(v: &Value, t: &str) -> bool {
    match (t, v) {
        ("null", Value::Null) => true,
        ("boolean", Value::Bool(_)) => true,
        ("string", Value::String(_)) => true,
        ("number", Value::Number(_)) => true,
        ("integer", Value::Number(n)) => {
            n.is_i64() || n.is_u64() || n.as_f64().is_some_and(|f| f.fract() == 0.0)
        }
        ("array", Value::Array(_)) => true,
        ("object", Value::Object(_)) => true,
        _ => false,
    }
}

// ---------------------------------------------------------------------
// The validator: syntax plus, under a schema, the typed layer.

/// A reply being checked byte by byte: the syntactic validator of
/// [`crate::json`] and, under a schema, the typed layer over it. What
/// [`crate::OutputConstraint`] shapes a reply with; public so tests can
/// drive it a byte at a time.
#[derive(Debug, Clone)]
pub struct SchemaValidator {
    json: JsonValidator,
    typed: Option<Typed>,
}

impl SchemaValidator {
    /// Plain JSON mode: a top-level object, no schema.
    pub fn json() -> Self {
        Self {
            json: JsonValidator::new(),
            typed: None,
        }
    }

    /// A value `schema` admits.
    pub fn schema(schema: Arc<Schema>) -> Self {
        let (object, array) = schema.top_kinds();
        Self {
            json: JsonValidator::with_top(object, array),
            typed: Some(Typed::new(schema)),
        }
    }

    /// The schema enforced, if any.
    pub fn schema_ref(&self) -> Option<&Arc<Schema>> {
        self.typed.as_ref().map(|t| &t.schema)
    }

    /// Feed bytes; `false` when one is refused, by JSON syntax or by the
    /// schema (the state is then unspecified: try on a clone).
    pub fn push(&mut self, bytes: &[u8]) -> bool {
        let Some(typed) = self.typed.as_mut() else {
            return self.json.push(bytes);
        };
        let json = &mut self.json;
        bytes.iter().all(|&b| {
            if !json.push_byte_events(b).is_some_and(|evs| typed.push(evs)) {
                return false;
            }
            // Whitespace that leaves only the closer to follow (after a
            // value, or a second run in an empty container) is taken only
            // where the schema lets the container close now: a required
            // key still missing, or too few elements, would leave no way
            // on. llama.cpp's grammar has that whitespace only there.
            match json.only_closer_next() {
                Some(close) => {
                    let (mut j, mut t) = (json.clone(), typed.clone());
                    j.push_byte_events(close).is_some_and(|evs| t.push(evs))
                }
                None => true,
            }
        })
    }

    /// Feed bytes that are going out whatever the validators say (a
    /// committed token): if the schema refuses one, it stops checking
    /// ([`Self::satisfied`] turns false for good) instead of refusing
    /// the rest. `false` when JSON syntax refused a byte.
    pub fn commit(&mut self, bytes: &[u8]) -> bool {
        let Some(typed) = self.typed.as_mut() else {
            return self.json.push(bytes);
        };
        for &b in bytes {
            let Some(evs) = self.json.push_byte_events(b) else {
                typed.lose();
                return false;
            };
            if !typed.push(evs) {
                typed.lose();
            }
        }
        true
    }

    /// The bytes that complete the value as JSON (see
    /// [`JsonValidator::closing`]); not necessarily inside the schema.
    pub fn closing(&self) -> Vec<u8> {
        self.json.closing()
    }

    /// The top-level value is complete as JSON.
    pub fn is_complete(&self) -> bool {
        self.json.is_complete()
    }

    /// Complete, and inside the schema throughout (`true` for a complete
    /// value without a schema).
    pub fn satisfied(&self) -> bool {
        self.is_complete() && self.typed.as_ref().is_none_or(Typed::satisfied)
    }

    /// The close is being forced: the syntactic layer's anti-runaway
    /// rules are off, and a byte the schema refuses gets in (and the
    /// schema is no longer satisfied).
    pub fn relax(&mut self) {
        self.json.relax();
        if let Some(t) = self.typed.as_mut() {
            t.relax();
        }
    }
}

// ---------------------------------------------------------------------
// The typed layer.

#[derive(Debug, Clone, PartialEq, Eq)]
enum Frame {
    Obj {
        obj: u32,
        seen: u64,
    },
    Arr {
        arr: u32,
        count: u32,
    },
    /// An object of a discriminated union with more than one alternative
    /// still consistent with it: `live` alternatives, `seen` keys (by
    /// their index in the union's key table).
    Union {
        uni: u32,
        live: u64,
        seen: u128,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pos {
    /// A value of this node is due.
    Value(NodeId),
    /// After `[`: an element or `]`.
    Elem,
    /// After `{`: a key or `}`.
    KeyOrEnd,
    /// After `,` in an object: a key.
    Key,
    /// Inside a key (its bytes so far are [`Typed::key`]).
    InKey,
    /// After a key: `:`, then a value of this node.
    Colon(NodeId),
    /// A value is complete inside a container.
    After,
    /// Inside a string, number or literal the schema took whole.
    Scalar { integer: bool },
    /// An `integer` that so far is only its `-`: a `0` may not follow,
    /// since `-0` is not a value an integer type can hold (serde reads it
    /// as the float `-0.0`).
    IntSign,
    /// An `integer` with this many digits so far: at most
    /// [`MAX_INTEGER_DIGITS`], so the value fits a 64-bit integer.
    IntDigits(u8),
    /// Inside an `enum` / `const` value: the trie, the node reached,
    /// and how many containers are open inside the value.
    Lit { trie: u32, at: u32, depth: u32 },
    /// Inside an unconstrained value, `depth` containers open in it.
    AnyVal { depth: u32 },
    /// The top-level value is complete.
    Done,
}

/// One reading of the document so far: which schema node each open
/// container is, and the position inside the innermost.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Thread {
    stack: Vec<Frame>,
    pos: Pos,
}

/// The typed layer: every reading of the reply still consistent with
/// the schema (one, unless `anyOf` alternatives share a first byte).
/// Fed the syntactic layer's events; accepts a byte while some reading
/// survives it.
#[derive(Debug, Clone)]
pub(crate) struct Typed {
    schema: Arc<Schema>,
    threads: Vec<Thread>,
    /// The raw bytes of the key being read.
    key: Vec<u8>,
    /// The close is being forced: a byte the schema refuses is let
    /// through, and the layer gives up ([`Typed::lost`]).
    relaxed: bool,
    /// A byte outside the schema got in (a forced close, or the
    /// sampler's last resort): the reply no longer satisfies it, and the
    /// layer stops checking.
    lost: bool,
}

impl Typed {
    pub(crate) fn new(schema: Arc<Schema>) -> Self {
        let root = schema.root;
        Self {
            schema,
            threads: vec![Thread {
                stack: Vec::new(),
                pos: Pos::Value(root),
            }],
            key: Vec::new(),
            relaxed: false,
            lost: false,
        }
    }

    pub(crate) fn relax(&mut self) {
        self.relaxed = true;
    }

    /// Give up checking: the reply has left the schema.
    pub(crate) fn lose(&mut self) {
        self.lost = true;
        self.threads.clear();
    }

    /// True once the value is complete and every byte of it was inside
    /// the schema.
    pub(crate) fn satisfied(&self) -> bool {
        !self.lost && self.threads.iter().any(|t| t.pos == Pos::Done)
    }

    /// Feed the events of one byte the syntactic layer accepted. `false`
    /// when no reading survives (the state is then unspecified, as the
    /// syntactic layer's is after a refusal) — unless relaxed, when the
    /// layer gives up and lets the byte through.
    pub(crate) fn push(&mut self, evs: Evs) -> bool {
        if self.lost {
            return true;
        }
        for &ev in evs.as_slice() {
            match ev {
                Ev::KeyOpen => self.key.clear(),
                Ev::KeyByte(b) => self.key.push(b),
                _ => {}
            }
            let mut out: Vec<Thread> = Vec::with_capacity(self.threads.len());
            for t in std::mem::take(&mut self.threads) {
                step(t, ev, &self.schema, &self.key, &mut out);
            }
            dedup(&mut out);
            out.truncate(MAX_THREADS);
            if out.is_empty() {
                if self.relaxed {
                    self.lose();
                    return true;
                }
                return false;
            }
            self.threads = out;
        }
        true
    }
}

fn dedup(threads: &mut Vec<Thread>) {
    if threads.len() < 2 {
        return;
    }
    let mut i = 1;
    while i < threads.len() {
        if threads[..i].contains(&threads[i]) {
            threads.remove(i);
        } else {
            i += 1;
        }
    }
}

/// A complete value: the container it sits in moves on.
fn value_done(mut t: Thread, out: &mut Vec<Thread>) {
    t.pos = match t.stack.last_mut() {
        None => Pos::Done,
        Some(Frame::Arr { count, .. }) => {
            *count += 1;
            Pos::After
        }
        Some(Frame::Obj { .. } | Frame::Union { .. }) => Pos::After,
    };
    out.push(t);
}

/// The byte an event carries, if any.
fn ev_byte(ev: Ev) -> Option<u8> {
    match ev {
        Ev::Ws | Ev::ScalarEnd => None,
        Ev::Open(b) | Ev::Close(b) | Ev::KeyByte(b) | Ev::ScalarStart(b) | Ev::ScalarByte(b) => {
            Some(b)
        }
        Ev::KeyOpen | Ev::KeyClose => Some(b'"'),
        Ev::Colon => Some(b':'),
        Ev::Comma => Some(b','),
    }
}

/// Advance one reading by one event, pushing what survives.
fn step(mut t: Thread, ev: Ev, s: &Schema, key: &[u8], out: &mut Vec<Thread>) {
    match t.pos {
        Pos::Value(node) => {
            if ev == Ev::Ws {
                out.push(t);
                return;
            }
            start_value(&t, node, ev, s, out);
        }
        Pos::Elem => {
            let Some(&Frame::Arr { arr, count }) = t.stack.last() else {
                return;
            };
            let spec = &s.arrs[arr as usize];
            match ev {
                Ev::Ws => out.push(t),
                Ev::Close(b']') => {
                    if count >= spec.min {
                        t.stack.pop();
                        value_done(t, out);
                    }
                }
                _ => {
                    if count < spec.max {
                        start_value(&t, spec.items, ev, s, out);
                    }
                }
            }
        }
        Pos::KeyOrEnd | Pos::Key => {
            if let Some(&Frame::Union { uni, live, seen }) = t.stack.last() {
                let u = &s.unions[uni as usize];
                match ev {
                    Ev::Ws => out.push(t),
                    Ev::KeyOpen if u.can_add_key(live, seen) => {
                        t.pos = Pos::InKey;
                        out.push(t);
                    }
                    Ev::Close(b'}') if t.pos == Pos::KeyOrEnd && u.can_close(live, seen) => {
                        t.stack.pop();
                        value_done(t, out);
                    }
                    _ => {}
                }
                return;
            }
            let Some(&Frame::Obj { obj, seen }) = t.stack.last() else {
                return;
            };
            let spec = &s.objs[obj as usize];
            match ev {
                Ev::Ws => out.push(t),
                Ev::KeyOpen if spec.can_add_key(seen) => {
                    t.pos = Pos::InKey;
                    out.push(t);
                }
                Ev::Close(b'}') if t.pos == Pos::KeyOrEnd && spec.required & !seen == 0 => {
                    t.stack.pop();
                    value_done(t, out);
                }
                _ => {}
            }
        }
        Pos::InKey => {
            if let Some(&Frame::Union { uni, live, seen }) = t.stack.last() {
                union_key(t, ev, s, key, uni, live, seen, out);
                return;
            }
            let Some(Frame::Obj { obj, seen }) = t.stack.last_mut() else {
                return;
            };
            let spec = &s.objs[*obj as usize];
            let extra_ok = spec.additional != Additional::No && !key.contains(&b'\\');
            match ev {
                Ev::KeyByte(_) => {
                    let declared =
                        spec.props.iter().enumerate().any(|(i, p)| {
                            !p.never && *seen & (1 << i) == 0 && p.name.starts_with(key)
                        });
                    if declared || extra_ok {
                        out.push(t);
                    }
                }
                Ev::KeyClose => match spec.props.iter().position(|p| p.name == key) {
                    Some(i) => {
                        let p = &spec.props[i];
                        if !p.never && *seen & (1 << i) == 0 {
                            *seen |= 1 << i;
                            t.pos = Pos::Colon(p.node);
                            out.push(t);
                        }
                    }
                    None => {
                        if let (true, Additional::Node(n)) = (extra_ok, spec.additional) {
                            t.pos = Pos::Colon(n);
                            out.push(t);
                        }
                    }
                },
                _ => {}
            }
        }
        Pos::Colon(node) => match ev {
            Ev::Ws => out.push(t),
            Ev::Colon => {
                t.pos = Pos::Value(node);
                out.push(t);
            }
            _ => {}
        },
        Pos::After => match (ev, t.stack.last()) {
            (Ev::Ws, _) => out.push(t),
            (Ev::Comma, Some(&Frame::Obj { obj, seen }))
                if s.objs[obj as usize].can_add_key(seen) =>
            {
                t.pos = Pos::Key;
                out.push(t);
            }
            (Ev::Comma, Some(&Frame::Arr { arr, count })) if count < s.arrs[arr as usize].max => {
                t.pos = Pos::Value(s.arrs[arr as usize].items);
                out.push(t);
            }
            (Ev::Close(b'}'), Some(&Frame::Obj { obj, seen }))
                if s.objs[obj as usize].required & !seen == 0 =>
            {
                t.stack.pop();
                value_done(t, out);
            }
            (Ev::Comma, Some(&Frame::Union { uni, live, seen }))
                if s.unions[uni as usize].can_add_key(live, seen) =>
            {
                t.pos = Pos::Key;
                out.push(t);
            }
            (Ev::Close(b'}'), Some(&Frame::Union { uni, live, seen }))
                if s.unions[uni as usize].can_close(live, seen) =>
            {
                t.stack.pop();
                value_done(t, out);
            }
            (Ev::Close(b']'), Some(&Frame::Arr { arr, count }))
                if count >= s.arrs[arr as usize].min =>
            {
                t.stack.pop();
                value_done(t, out);
            }
            _ => {}
        },
        Pos::Scalar { integer } => match ev {
            Ev::ScalarByte(b) => {
                if !(integer && matches!(b, b'.' | b'e' | b'E')) {
                    out.push(t);
                }
            }
            Ev::ScalarEnd => value_done(t, out),
            _ => {}
        },
        Pos::IntSign => {
            if let Ev::ScalarByte(b @ b'1'..=b'9') = ev {
                let _ = b;
                t.pos = Pos::IntDigits(1);
                out.push(t);
            }
        }
        Pos::IntDigits(n) => match ev {
            Ev::ScalarByte(b'0'..=b'9') if n < MAX_INTEGER_DIGITS => {
                t.pos = Pos::IntDigits(n + 1);
                out.push(t);
            }
            Ev::ScalarEnd => value_done(t, out),
            _ => {}
        },
        Pos::Lit { trie, at, depth } => {
            let tr = &s.tries[trie as usize];
            if ev == Ev::ScalarEnd {
                if depth > 0 {
                    out.push(t);
                } else if tr.nodes[at as usize].terminal {
                    value_done(t, out);
                }
                return;
            }
            // Whitespace is never inside a compact spelling.
            let Some(b) = ev_byte(ev) else { return };
            let Some(next) = tr.step(at, b) else { return };
            let depth = match ev {
                Ev::Open(_) => depth + 1,
                Ev::Close(_) => depth - 1,
                _ => depth,
            };
            if matches!(ev, Ev::Close(_)) && depth == 0 {
                if tr.nodes[next as usize].terminal {
                    value_done(t, out);
                }
                return;
            }
            t.pos = Pos::Lit {
                trie,
                at: next,
                depth,
            };
            out.push(t);
        }
        Pos::AnyVal { depth } => match ev {
            Ev::Open(_) => {
                t.pos = Pos::AnyVal { depth: depth + 1 };
                out.push(t);
            }
            Ev::Close(_) => {
                if depth <= 1 {
                    value_done(t, out);
                } else {
                    t.pos = Pos::AnyVal { depth: depth - 1 };
                    out.push(t);
                }
            }
            Ev::ScalarEnd if depth == 0 => value_done(t, out),
            _ => out.push(t),
        },
        Pos::Done => {}
    }
}

/// A byte of a key in a discriminated union's object. While the key is
/// being written it must be a prefix of a key some live alternative
/// declares and has not seen, or any key (without an escape) when a live
/// alternative takes extra keys. At the closing quote the live set
/// narrows to the alternatives that allow the key, split by the schema
/// they give its value (one reading per distinct schema, so the tag's
/// value, a different single value in each, leaves one reading per
/// alternative until its bytes tell them apart). A reading left with one
/// alternative becomes that alternative's plain object frame.
#[allow(clippy::too_many_arguments)]
fn union_key(
    mut t: Thread,
    ev: Ev,
    s: &Schema,
    key: &[u8],
    uni: u32,
    live: u64,
    seen: u128,
    out: &mut Vec<Thread>,
) {
    let u = &s.unions[uni as usize];
    let plain = !key.contains(&b'\\');
    match ev {
        Ev::KeyByte(_) => {
            let declared = u.keys.iter().enumerate().any(|(k, name)| {
                u.declares[k] & live != 0 && seen & (1 << k) == 0 && name.starts_with(key)
            });
            if declared || (plain && live & u.extra != 0) {
                out.push(t);
            }
        }
        Ev::KeyClose => {
            let k = u.keys.iter().position(|n| n == key);
            if k.is_some_and(|k| seen & (1 << k) != 0) {
                return;
            }
            // (value schema, alternatives giving it)
            let mut groups: Vec<(NodeId, u64)> = Vec::new();
            for a in bits(live) {
                let spec = &s.objs[u.objs[a] as usize];
                let node = match k.map(|k| u.slots[a][k]) {
                    Some(Slot::Prop(i)) => Some(spec.props[i as usize].node),
                    Some(Slot::Never) => None,
                    Some(Slot::Absent) | None => match spec.additional {
                        Additional::Node(n) if plain => Some(n),
                        _ => None,
                    },
                };
                let Some(node) = node else { continue };
                match groups
                    .iter_mut()
                    .find(|g| g.0 == node || s.nodes[g.0 as usize] == s.nodes[node as usize])
                {
                    Some(g) => g.1 |= 1 << a,
                    None => groups.push((node, 1 << a)),
                }
            }
            let seen = seen | k.map_or(0, |k| 1u128 << k);
            let Some(last) = groups.pop() else { return };
            for (node, live) in groups {
                let mut n = t.clone();
                narrow_union(&mut n, u, uni, live, seen, node);
                out.push(n);
            }
            narrow_union(&mut t, u, uni, last.1, seen, last.0);
            out.push(t);
        }
        _ => {}
    }
}

/// Set the innermost frame of `t` to the union `uni` held to `live`
/// (or, with one alternative left, to that alternative's object), with
/// the value of `node` due after the colon.
fn narrow_union(t: &mut Thread, u: &UnionSpec, uni: u32, live: u64, seen: u128, node: NodeId) {
    let frame = if live.count_ones() == 1 {
        let a = live.trailing_zeros() as usize;
        Frame::Obj {
            obj: u.objs[a],
            seen: u.narrow(a, seen),
        }
    } else {
        Frame::Union { uni, live, seen }
    };
    if let Some(top) = t.stack.last_mut() {
        *top = frame;
    }
    t.pos = Pos::Colon(node);
}

/// The first byte of a value of `node`: one reading per alternative the
/// byte can begin.
fn start_value(t: &Thread, node: NodeId, ev: Ev, s: &Schema, out: &mut Vec<Thread>) {
    for alt in &s.nodes[node as usize] {
        let mut n = t.clone();
        let ok = match (alt, ev) {
            (Alt::Any, Ev::Open(_)) => {
                n.pos = Pos::AnyVal { depth: 1 };
                true
            }
            (Alt::Any, Ev::ScalarStart(_)) => {
                n.pos = Pos::AnyVal { depth: 0 };
                true
            }
            (Alt::Object(o), Ev::Open(b'{')) => {
                n.stack.push(Frame::Obj { obj: *o, seen: 0 });
                n.pos = Pos::KeyOrEnd;
                true
            }
            (Alt::Union(u), Ev::Open(b'{')) => {
                let alts = s.unions[*u as usize].objs.len();
                let live = if alts == 64 {
                    u64::MAX
                } else {
                    (1u64 << alts) - 1
                };
                n.stack.push(Frame::Union {
                    uni: *u,
                    live,
                    seen: 0,
                });
                n.pos = Pos::KeyOrEnd;
                true
            }
            (Alt::Array(a), Ev::Open(b'[')) => {
                n.stack.push(Frame::Arr { arr: *a, count: 0 });
                n.pos = Pos::Elem;
                true
            }
            (Alt::String, Ev::ScalarStart(b'"')) => {
                n.pos = Pos::Scalar { integer: false };
                true
            }
            (Alt::Number { integer: true }, Ev::ScalarStart(b'-')) => {
                n.pos = Pos::IntSign;
                true
            }
            (Alt::Number { integer: true }, Ev::ScalarStart(b'0'..=b'9')) => {
                n.pos = Pos::IntDigits(1);
                true
            }
            (Alt::Number { integer }, Ev::ScalarStart(b'-' | b'0'..=b'9')) => {
                n.pos = Pos::Scalar { integer: *integer };
                true
            }
            (Alt::Bool, Ev::ScalarStart(b't' | b'f')) | (Alt::Null, Ev::ScalarStart(b'n')) => {
                n.pos = Pos::Scalar { integer: false };
                true
            }
            (Alt::Literal(trie), Ev::Open(b) | Ev::ScalarStart(b)) => {
                match s.tries[*trie as usize].step(0, b) {
                    Some(at) => {
                        n.pos = Pos::Lit {
                            trie: *trie,
                            at,
                            depth: u32::from(matches!(ev, Ev::Open(_))),
                        };
                        true
                    }
                    None => false,
                }
            }
            _ => false,
        };
        if ok {
            out.push(n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn annotations_are_ignored_and_unknown_keywords_refused() {
        let ok = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "title": "t", "description": "d", "$comment": "c", "$id": "x",
            "type": "object", "properties": {"a": {"type": "string", "default": "x", "examples": ["y"]}}
        });
        assert!(Schema::compile(&ok).is_ok());
        let e = Schema::compile(
            &json!({"type": "object", "properties": {"a/b": {"type": "string", "patternProperties": {}}}}),
        )
        .unwrap_err();
        assert_eq!(e.keyword, "patternProperties");
        assert_eq!(e.path, "#/properties/a~1b");
        assert!(
            e.message.contains("`patternProperties`") && e.message.contains("#/properties/a~1b"),
            "{e}"
        );
    }

    #[test]
    fn the_top_level_must_allow_an_object_or_an_array() {
        assert!(Schema::compile(&json!({"type": "string"})).is_err());
        let s = Schema::compile(&json!({"type": "array"})).unwrap();
        assert_eq!(s.top_kinds(), (false, true));
        let s = Schema::compile(&json!({})).unwrap();
        assert_eq!(s.top_kinds(), (true, false));
    }

    #[test]
    fn validate_follows_the_subset() {
        let s = Schema::compile(&json!({
            "type": "object",
            "properties": {"n": {"type": "integer"}, "e": {"enum": ["a\"b", 1, null]}},
            "required": ["n"],
            "additionalProperties": false
        }))
        .unwrap();
        assert!(s.validate(&json!({"n": 3, "e": "a\"b"})));
        assert!(s.validate(&json!({"n": 3, "e": null})));
        assert!(!s.validate(&json!({"n": 3.5})));
        assert!(!s.validate(&json!({"e": 1})));
        assert!(!s.validate(&json!({"n": 1, "x": 1})));
    }
}
