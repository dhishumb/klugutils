//! DynamoDB condition expressions typed with literals.
//!
//! The user types `status = "active" AND age > 30 AND contains(tags, "x")`;
//! [`compile`] parses it (a small recursive-descent parser over the
//! DynamoDB condition grammar) and emits the placeholder form DynamoDB
//! wants - `#n0 = :v0 AND #n1 > :v1 AND contains(#n2, :v2)` - with
//! `ExpressionAttributeNames` / `ExpressionAttributeValues`. Every name is
//! aliased (`#n..`), so a reserved word (`status`, `name`, `size`, ...)
//! never needs thought.
//!
//! Grammar (keywords any case):
//!
//! ```text
//! cond     = or
//! or       = and { OR and }
//! and      = not { AND not }
//! not      = NOT not | primary
//! primary  = "(" cond ")"
//!          | attribute_exists(path) | attribute_not_exists(path)
//!          | attribute_type(path, "S")
//!          | begins_with(path, operand) | contains(path, operand)
//!          | operand cmp operand            cmp = "=" | "<>" | "!=" | "<" | "<=" | ">" | ">="
//!          | operand BETWEEN operand AND operand
//!          | operand IN "(" operand { "," operand } ")"
//! operand  = path | literal | size(path)
//! path     = name { "." name | "[" digits "]" }     name = [A-Za-z_][A-Za-z0-9_-]* | `any text`
//! literal  = "string" | 'string' | number | true | false | null
//! ```
//!
//! A parse error names the column (1-based, in characters). [`matches`]
//! evaluates a parsed condition against an item in DynamoDB JSON (the
//! mocks use it; nothing else does).

use std::cmp::Ordering;

use serde_json::{Map, Value, json};

/// One step of a document path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seg {
    Name(String),
    Index(u32),
}

/// `a.b[2].c`.
pub type Path = Vec<Seg>;

/// A typed literal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lit {
    S(String),
    /// The number as typed.
    N(String),
    Bool(bool),
    Null,
}

impl Lit {
    /// As a DynamoDB attribute value: `{"S": ..}`, `{"N": ..}`, ...
    pub fn attr(&self) -> Value {
        match self {
            Lit::S(s) => json!({ "S": s }),
            Lit::N(n) => json!({ "N": n }),
            Lit::Bool(b) => json!({ "BOOL": b }),
            Lit::Null => json!({ "NULL": true }),
        }
    }
}

/// A comparison's or a function's argument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operand {
    Path(Path),
    Lit(Lit),
    Size(Path),
}

/// A comparator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Cmp {
    /// As DynamoDB writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            Cmp::Eq => "=",
            Cmp::Ne => "<>",
            Cmp::Lt => "<",
            Cmp::Le => "<=",
            Cmp::Gt => ">",
            Cmp::Ge => ">=",
        }
    }
}

/// A function that is a condition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Func {
    Exists,
    NotExists,
    Type,
    BeginsWith,
    Contains,
}

impl Func {
    fn name(self) -> &'static str {
        match self {
            Func::Exists => "attribute_exists",
            Func::NotExists => "attribute_not_exists",
            Func::Type => "attribute_type",
            Func::BeginsWith => "begins_with",
            Func::Contains => "contains",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "attribute_exists" => Func::Exists,
            "attribute_not_exists" => Func::NotExists,
            "attribute_type" => Func::Type,
            "begins_with" => Func::BeginsWith,
            "contains" => Func::Contains,
            _ => return None,
        })
    }
}

/// A parsed condition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cond {
    Cmp(Operand, Cmp, Operand),
    Between(Operand, Operand, Operand),
    In(Operand, Vec<Operand>),
    /// The function, its path, and its second argument (if it has one).
    Func(Func, Path, Option<Operand>),
    And(Box<Cond>, Box<Cond>),
    Or(Box<Cond>, Box<Cond>),
    Not(Box<Cond>),
}

/// A parse error at `col` (1-based, characters).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub col: usize,
    pub msg: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "col {}: {}", self.col, self.msg)
    }
}

// ---------------------------------------------------------------- lexer

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    /// A bare word (a name, a keyword, a function).
    Word(String),
    /// A backtick-quoted name: never a keyword.
    Quoted(String),
    Str(String),
    Num(String),
    LParen,
    RParen,
    LBrack,
    RBrack,
    Comma,
    Dot,
    Op(Cmp),
    End,
}

impl Tok {
    fn what(&self) -> String {
        match self {
            Tok::Word(w) => format!("`{w}`"),
            Tok::Quoted(w) => format!("`{w}`"),
            Tok::Str(s) => format!("\"{s}\""),
            Tok::Num(n) => n.clone(),
            Tok::LParen => "`(`".into(),
            Tok::RParen => "`)`".into(),
            Tok::LBrack => "`[`".into(),
            Tok::RBrack => "`]`".into(),
            Tok::Comma => "`,`".into(),
            Tok::Dot => "`.`".into(),
            Tok::Op(c) => format!("`{}`", c.as_str()),
            Tok::End => "the end".into(),
        }
    }
}

fn err<T>(col: usize, msg: impl Into<String>) -> Result<T, ParseError> {
    Err(ParseError {
        col,
        msg: msg.into(),
    })
}

/// `(token, column)` pairs, ending with `End`.
fn lex(src: &str) -> Result<Vec<(Tok, usize)>, ParseError> {
    let cs: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        let col = i + 1;
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        let two = |a: char, b: char| c == a && cs.get(i + 1) == Some(&b);
        let (tok, len) = match c {
            '(' => (Tok::LParen, 1),
            ')' => (Tok::RParen, 1),
            '[' => (Tok::LBrack, 1),
            ']' => (Tok::RBrack, 1),
            ',' => (Tok::Comma, 1),
            '.' => (Tok::Dot, 1),
            _ if two('<', '>') || two('!', '=') => (Tok::Op(Cmp::Ne), 2),
            _ if two('<', '=') => (Tok::Op(Cmp::Le), 2),
            _ if two('>', '=') => (Tok::Op(Cmp::Ge), 2),
            _ if two('=', '=') => (Tok::Op(Cmp::Eq), 2),
            '=' => (Tok::Op(Cmp::Eq), 1),
            '<' => (Tok::Op(Cmp::Lt), 1),
            '>' => (Tok::Op(Cmp::Gt), 1),
            '"' | '\'' => {
                let mut s = String::new();
                let mut j = i + 1;
                loop {
                    match cs.get(j) {
                        None => return err(col, "a string without its closing quote"),
                        Some(&q) if q == c => break,
                        Some('\\') => {
                            match cs.get(j + 1) {
                                Some('n') => s.push('\n'),
                                Some('t') => s.push('\t'),
                                Some(&e) => s.push(e),
                                None => return err(j + 1, "a string ends in `\\`"),
                            }
                            j += 2;
                            continue;
                        }
                        Some(&ch) => s.push(ch),
                    }
                    j += 1;
                }
                (Tok::Str(s), j + 1 - i)
            }
            '`' => {
                let Some(end) = cs[i + 1..].iter().position(|&x| x == '`') else {
                    return err(col, "a `name` without its closing backtick");
                };
                let name: String = cs[i + 1..i + 1 + end].iter().collect();
                if name.is_empty() {
                    return err(col, "an empty `name`");
                }
                (Tok::Quoted(name), end + 2)
            }
            _ if c.is_ascii_digit()
                || (c == '-' && cs.get(i + 1).is_some_and(|d| d.is_ascii_digit())) =>
            {
                let mut j = i + 1;
                while cs.get(j).is_some_and(|d| d.is_ascii_digit()) {
                    j += 1;
                }
                if cs.get(j) == Some(&'.') && cs.get(j + 1).is_some_and(|d| d.is_ascii_digit()) {
                    j += 1;
                    while cs.get(j).is_some_and(|d| d.is_ascii_digit()) {
                        j += 1;
                    }
                }
                if matches!(cs.get(j), Some('e' | 'E')) {
                    let mut k = j + 1;
                    if matches!(cs.get(k), Some('+' | '-')) {
                        k += 1;
                    }
                    if cs.get(k).is_some_and(|d| d.is_ascii_digit()) {
                        while cs.get(k).is_some_and(|d| d.is_ascii_digit()) {
                            k += 1;
                        }
                        j = k;
                    }
                }
                if cs
                    .get(j)
                    .is_some_and(|d| d.is_ascii_alphabetic() || *d == '_')
                {
                    return err(j + 1, "a number runs into a name");
                }
                (Tok::Num(cs[i..j].iter().collect()), j - i)
            }
            _ if c.is_ascii_alphabetic() || c == '_' => {
                let mut j = i + 1;
                while cs
                    .get(j)
                    .is_some_and(|d| d.is_ascii_alphanumeric() || matches!(d, '_' | '-'))
                {
                    j += 1;
                }
                (Tok::Word(cs[i..j].iter().collect()), j - i)
            }
            other => return err(col, format!("unexpected `{other}`")),
        };
        out.push((tok, col));
        i += len;
    }
    out.push((Tok::End, cs.len() + 1));
    Ok(out)
}

// ---------------------------------------------------------------- parser

/// Nesting deeper than this is refused (the parser recurses).
const MAX_DEPTH: usize = 64;

struct Parser {
    toks: Vec<(Tok, usize)>,
    at: usize,
    depth: usize,
}

fn is_kw(t: &Tok, kw: &str) -> bool {
    matches!(t, Tok::Word(w) if w.eq_ignore_ascii_case(kw))
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.at].0
    }

    fn peek2(&self) -> &Tok {
        self.toks.get(self.at + 1).map_or(&Tok::End, |(t, _)| t)
    }

    fn col(&self) -> usize {
        self.toks[self.at].1
    }

    fn bump(&mut self) -> Tok {
        let t = self.toks[self.at].0.clone();
        if self.at + 1 < self.toks.len() {
            self.at += 1;
        }
        t
    }

    fn expect(&mut self, t: Tok, what: &str) -> Result<(), ParseError> {
        if *self.peek() == t {
            self.bump();
            Ok(())
        } else {
            err(
                self.col(),
                format!("expected {what}, found {}", self.peek().what()),
            )
        }
    }

    fn deeper(&mut self) -> Result<(), ParseError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return err(self.col(), "nested too deep");
        }
        Ok(())
    }

    fn cond(&mut self) -> Result<Cond, ParseError> {
        self.deeper()?;
        let mut left = self.and()?;
        while is_kw(self.peek(), "or") {
            self.bump();
            let right = self.and()?;
            left = Cond::Or(Box::new(left), Box::new(right));
        }
        self.depth -= 1;
        Ok(left)
    }

    fn and(&mut self) -> Result<Cond, ParseError> {
        let mut left = self.not()?;
        while is_kw(self.peek(), "and") {
            self.bump();
            let right = self.not()?;
            left = Cond::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn not(&mut self) -> Result<Cond, ParseError> {
        if is_kw(self.peek(), "not") {
            self.bump();
            self.deeper()?;
            let c = self.not()?;
            self.depth -= 1;
            return Ok(Cond::Not(Box::new(c)));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Cond, ParseError> {
        if *self.peek() == Tok::LParen {
            self.bump();
            let c = self.cond()?;
            self.expect(Tok::RParen, "`)`")?;
            return Ok(c);
        }
        if let Tok::Word(w) = self.peek()
            && *self.peek2() == Tok::LParen
            && let Some(f) = Func::parse(w)
        {
            return self.func(f);
        }
        if *self.peek() == Tok::End {
            return err(self.col(), "expected a condition");
        }
        let left = self.operand()?;
        let col = self.col();
        match self.bump() {
            Tok::Op(c) => Ok(Cond::Cmp(left, c, self.operand()?)),
            t if is_kw(&t, "between") => {
                let lo = self.operand()?;
                if !is_kw(self.peek(), "and") {
                    return err(
                        self.col(),
                        format!("expected AND in BETWEEN, found {}", self.peek().what()),
                    );
                }
                self.bump();
                Ok(Cond::Between(left, lo, self.operand()?))
            }
            t if is_kw(&t, "in") => {
                self.expect(Tok::LParen, "`(` after IN")?;
                let mut list = vec![self.operand()?];
                while *self.peek() == Tok::Comma {
                    self.bump();
                    list.push(self.operand()?);
                }
                self.expect(Tok::RParen, "`)` or `,` in IN (...)")?;
                Ok(Cond::In(left, list))
            }
            t => err(
                col,
                format!(
                    "expected a comparison (= <> < <= > >=), BETWEEN or IN, found {}",
                    t.what()
                ),
            ),
        }
    }

    fn func(&mut self, f: Func) -> Result<Cond, ParseError> {
        self.bump(); // the name
        self.bump(); // `(`
        let path = self.path()?;
        let arg = match f {
            Func::Exists | Func::NotExists => None,
            Func::Type => {
                self.expect(Tok::Comma, "`,` and a type (\"S\", \"N\", ...)")?;
                let col = self.col();
                match self.bump() {
                    Tok::Str(t)
                        if ["S", "SS", "N", "NS", "B", "BS", "BOOL", "NULL", "L", "M"]
                            .contains(&t.as_str()) =>
                    {
                        Some(Operand::Lit(Lit::S(t)))
                    }
                    t => {
                        return err(
                            col,
                            format!(
                                "attribute_type takes a type: \"S\" \"SS\" \"N\" \"NS\" \"B\" \"BS\" \"BOOL\" \"NULL\" \"L\" \"M\", not {}",
                                t.what()
                            ),
                        );
                    }
                }
            }
            Func::BeginsWith | Func::Contains => {
                self.expect(Tok::Comma, &format!("`,` in {}", f.name()))?;
                Some(self.operand()?)
            }
        };
        self.expect(Tok::RParen, &format!("`)` closing {}", f.name()))?;
        Ok(Cond::Func(f, path, arg))
    }

    fn operand(&mut self) -> Result<Operand, ParseError> {
        let col = self.col();
        match self.peek().clone() {
            Tok::Str(s) => {
                self.bump();
                Ok(Operand::Lit(Lit::S(s)))
            }
            Tok::Num(n) => {
                self.bump();
                Ok(Operand::Lit(Lit::N(n)))
            }
            Tok::Word(w) if w.eq_ignore_ascii_case("true") || w.eq_ignore_ascii_case("false") => {
                self.bump();
                Ok(Operand::Lit(Lit::Bool(w.eq_ignore_ascii_case("true"))))
            }
            Tok::Word(w) if w.eq_ignore_ascii_case("null") => {
                self.bump();
                Ok(Operand::Lit(Lit::Null))
            }
            Tok::Word(w) if w.eq_ignore_ascii_case("size") && *self.peek2() == Tok::LParen => {
                self.bump();
                self.bump();
                let p = self.path()?;
                self.expect(Tok::RParen, "`)` closing size")?;
                Ok(Operand::Size(p))
            }
            Tok::Word(_) | Tok::Quoted(_) => Ok(Operand::Path(self.path()?)),
            t => err(
                col,
                format!(
                    "expected a value (\"text\", a number, true, false, null) or an attribute, found {}",
                    t.what()
                ),
            ),
        }
    }

    fn name(&mut self) -> Result<String, ParseError> {
        let col = self.col();
        match self.bump() {
            Tok::Word(w) => {
                for kw in ["and", "or", "not", "between", "in"] {
                    if w.eq_ignore_ascii_case(kw) {
                        return err(
                            col,
                            format!(
                                "`{w}` is a keyword: write `{w}` in backticks for an attribute"
                            ),
                        );
                    }
                }
                Ok(w)
            }
            Tok::Quoted(w) => Ok(w),
            t => err(
                col,
                format!("expected an attribute name, found {}", t.what()),
            ),
        }
    }

    fn path(&mut self) -> Result<Path, ParseError> {
        let mut p = vec![Seg::Name(self.name()?)];
        loop {
            match self.peek() {
                Tok::Dot => {
                    self.bump();
                    p.push(Seg::Name(self.name()?));
                }
                Tok::LBrack => {
                    self.bump();
                    let col = self.col();
                    match self.bump() {
                        Tok::Num(n) => match n.parse::<u32>() {
                            Ok(i) => p.push(Seg::Index(i)),
                            Err(_) => return err(col, format!("a list index, not {n}")),
                        },
                        t => return err(col, format!("expected a list index, found {}", t.what())),
                    }
                    self.expect(Tok::RBrack, "`]`")?;
                }
                _ => return Ok(p),
            }
        }
    }
}

/// Parse a condition.
pub fn parse(src: &str) -> Result<Cond, ParseError> {
    let toks = lex(src)?;
    let mut p = Parser {
        toks,
        at: 0,
        depth: 0,
    };
    let c = p.cond()?;
    if *p.peek() != Tok::End {
        return err(
            p.col(),
            format!("expected AND, OR or the end, found {}", p.peek().what()),
        );
    }
    Ok(c)
}

// ---------------------------------------------------------------- output

/// The placeholders an expression uses: names deduplicated (`#n0`),
/// one value per literal (`:v0`).
#[derive(Clone, Debug, Default)]
pub struct Placeholders {
    name_prefix: &'static str,
    value_prefix: &'static str,
    names: Vec<String>,
    values: Vec<Value>,
}

impl Placeholders {
    /// Placeholders `#<names>0..` and `:<values>0..`.
    pub fn new(names: &'static str, values: &'static str) -> Self {
        Self {
            name_prefix: names,
            value_prefix: values,
            names: Vec::new(),
            values: Vec::new(),
        }
    }

    /// The placeholder of attribute `n`.
    pub fn name(&mut self, n: &str) -> String {
        let i = match self.names.iter().position(|x| x == n) {
            Some(i) => i,
            None => {
                self.names.push(n.to_string());
                self.names.len() - 1
            }
        };
        format!("#{}{i}", self.name_prefix)
    }

    /// The placeholder of attribute value `v`.
    pub fn value(&mut self, v: Value) -> String {
        self.values.push(v);
        format!(":{}{}", self.value_prefix, self.values.len() - 1)
    }

    fn path(&mut self, p: &Path) -> String {
        let mut out = String::new();
        for (i, s) in p.iter().enumerate() {
            match s {
                Seg::Name(n) => {
                    if i > 0 {
                        out.push('.');
                    }
                    out.push_str(&self.name(n));
                }
                Seg::Index(x) => out.push_str(&format!("[{x}]")),
            }
        }
        out
    }

    fn operand(&mut self, o: &Operand) -> String {
        match o {
            Operand::Path(p) => self.path(p),
            Operand::Lit(l) => self.value(l.attr()),
            Operand::Size(p) => format!("size({})", self.path(p)),
        }
    }

    /// `ExpressionAttributeNames` / `ExpressionAttributeValues` so far.
    pub fn maps(&self) -> (Map<String, Value>, Map<String, Value>) {
        let names = self
            .names
            .iter()
            .enumerate()
            .map(|(i, n)| (format!("#{}{i}", self.name_prefix), json!(n)))
            .collect();
        let values = self
            .values
            .iter()
            .enumerate()
            .map(|(i, v)| (format!(":{}{i}", self.value_prefix), v.clone()))
            .collect();
        (names, values)
    }
}

/// Binding strength: `OR` 0, `AND` 1, `NOT` 2, the rest 3.
fn level(c: &Cond) -> u8 {
    match c {
        Cond::Or(..) => 0,
        Cond::And(..) => 1,
        Cond::Not(_) => 2,
        _ => 3,
    }
}

/// `c` in the placeholder form, parenthesised where the grouping needs it.
pub fn render(c: &Cond, ph: &mut Placeholders) -> String {
    let sub = |inner: &Cond, min: u8, ph: &mut Placeholders| {
        let s = render(inner, ph);
        if level(inner) < min {
            format!("({s})")
        } else {
            s
        }
    };
    match c {
        Cond::Cmp(a, op, b) => {
            let a = ph.operand(a);
            format!("{a} {} {}", op.as_str(), ph.operand(b))
        }
        Cond::Between(a, lo, hi) => {
            let a = ph.operand(a);
            let lo = ph.operand(lo);
            format!("{a} BETWEEN {lo} AND {}", ph.operand(hi))
        }
        Cond::In(a, list) => {
            let a = ph.operand(a);
            let l: Vec<String> = list.iter().map(|o| ph.operand(o)).collect();
            format!("{a} IN ({})", l.join(", "))
        }
        Cond::Func(f, p, arg) => {
            let p = ph.path(p);
            match arg {
                Some(o) => format!("{}({p}, {})", f.name(), ph.operand(o)),
                None => format!("{}({p})", f.name()),
            }
        }
        Cond::And(a, b) => {
            let a = sub(a, 1, ph);
            format!("{a} AND {}", sub(b, 1, ph))
        }
        Cond::Or(a, b) => {
            let a = sub(a, 0, ph);
            format!("{a} OR {}", sub(b, 0, ph))
        }
        Cond::Not(a) => format!("NOT {}", sub(a, 2, ph)),
    }
}

/// A condition ready for a request: the placeholder expression, its
/// names and values, the parsed form and what the user typed.
#[derive(Clone, Debug, PartialEq)]
pub struct Compiled {
    pub expression: String,
    pub names: Map<String, Value>,
    pub values: Map<String, Value>,
    pub cond: Cond,
    pub source: String,
}

/// Parse `src` and lay it out with `#n` / `:v` placeholders. The error
/// names the column: `col 12: expected a value ...`.
pub fn compile(src: &str) -> Result<Compiled, String> {
    let cond = parse(src).map_err(|e| e.to_string())?;
    let mut ph = Placeholders::new("n", "v");
    let expression = render(&cond, &mut ph);
    let (names, values) = ph.maps();
    Ok(Compiled {
        expression,
        names,
        values,
        cond,
        source: src.trim().to_string(),
    })
}

// ---------------------------------------------------------------- eval

fn resolve<'a>(item: &'a Value, p: &Path) -> Option<&'a Value> {
    let mut segs = p.iter();
    let Some(Seg::Name(first)) = segs.next() else {
        return None;
    };
    let mut av = item.get(first)?;
    for s in segs {
        av = match s {
            Seg::Name(n) => av.get("M")?.get(n)?,
            Seg::Index(i) => av.get("L")?.get(*i as usize)?,
        };
    }
    Some(av)
}

fn type_of(av: &Value) -> Option<(&str, &Value)> {
    av.as_object()?.iter().next().map(|(k, v)| (k.as_str(), v))
}

fn size_of(av: &Value) -> Option<Value> {
    let (t, v) = type_of(av)?;
    let n = match t {
        "S" | "B" => v.as_str()?.chars().count(),
        "SS" | "NS" | "BS" | "L" => v.as_array()?.len(),
        "M" => v.as_object()?.len(),
        _ => return None,
    };
    Some(json!({ "N": n.to_string() }))
}

fn value_of(item: &Value, o: &Operand) -> Option<Value> {
    match o {
        Operand::Path(p) => resolve(item, p).cloned(),
        Operand::Lit(l) => Some(l.attr()),
        Operand::Size(p) => resolve(item, p).and_then(size_of),
    }
}

fn order(a: &Value, b: &Value) -> Option<Ordering> {
    let (ta, va) = type_of(a)?;
    let (tb, vb) = type_of(b)?;
    if ta != tb {
        return None;
    }
    match ta {
        "S" | "B" => Some(va.as_str()?.cmp(vb.as_str()?)),
        "N" => {
            let x: f64 = va.as_str()?.parse().ok()?;
            let y: f64 = vb.as_str()?.parse().ok()?;
            x.partial_cmp(&y)
        }
        _ => (va == vb).then_some(Ordering::Equal),
    }
}

fn compare(a: Option<Value>, op: Cmp, b: Option<Value>) -> bool {
    let (Some(a), Some(b)) = (a, b) else {
        return false;
    };
    match (op, order(&a, &b)) {
        (Cmp::Ne, o) => o != Some(Ordering::Equal),
        (_, None) => false,
        (Cmp::Eq, Some(o)) => o == Ordering::Equal,
        (Cmp::Lt, Some(o)) => o == Ordering::Less,
        (Cmp::Le, Some(o)) => o != Ordering::Greater,
        (Cmp::Gt, Some(o)) => o == Ordering::Greater,
        (Cmp::Ge, Some(o)) => o != Ordering::Less,
    }
}

/// Does `item` (DynamoDB JSON) satisfy `c`? DynamoDB's rules, roughly: a
/// missing attribute or a type mismatch makes a comparison false (`<>` on
/// two present values of different types is true).
pub fn matches(c: &Cond, item: &Value) -> bool {
    match c {
        Cond::Cmp(a, op, b) => compare(value_of(item, a), *op, value_of(item, b)),
        Cond::Between(a, lo, hi) => {
            let v = value_of(item, a);
            compare(v.clone(), Cmp::Ge, value_of(item, lo))
                && compare(v, Cmp::Le, value_of(item, hi))
        }
        Cond::In(a, list) => {
            let v = value_of(item, a);
            list.iter()
                .any(|o| compare(v.clone(), Cmp::Eq, value_of(item, o)))
        }
        Cond::Func(f, p, arg) => {
            let at = resolve(item, p);
            let arg = arg.as_ref().and_then(|o| value_of(item, o));
            match f {
                Func::Exists => at.is_some(),
                Func::NotExists => at.is_none(),
                Func::Type => {
                    let want = arg
                        .as_ref()
                        .and_then(|a| a.get("S")?.as_str().map(str::to_string));
                    at.and_then(type_of).map(|(t, _)| t.to_string()) == want
                }
                Func::BeginsWith => match (at.and_then(type_of), arg.as_ref().and_then(type_of)) {
                    (Some(("S", v)), Some(("S", p))) => v
                        .as_str()
                        .zip(p.as_str())
                        .is_some_and(|(v, p)| v.starts_with(p)),
                    _ => false,
                },
                Func::Contains => match (at.and_then(type_of), arg.as_ref().and_then(type_of)) {
                    (Some(("S", v)), Some(("S", p))) => v
                        .as_str()
                        .zip(p.as_str())
                        .is_some_and(|(v, p)| v.contains(p)),
                    (Some(("SS" | "NS" | "BS", v)), Some((_, p))) => {
                        v.as_array().is_some_and(|a| a.contains(p))
                    }
                    (Some(("L", v)), Some(_)) => v
                        .as_array()
                        .zip(arg.as_ref())
                        .is_some_and(|(a, x)| a.contains(x)),
                    _ => false,
                },
            }
        }
        Cond::And(a, b) => matches(a, item) && matches(b, item),
        Cond::Or(a, b) => matches(a, item) || matches(b, item),
        Cond::Not(a) => !matches(a, item),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(src: &str) -> Compiled {
        compile(src).unwrap_or_else(|e| panic!("{src}: {e}"))
    }

    fn names(c: &Compiled) -> Vec<(String, String)> {
        c.names
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
            .collect()
    }

    /// Plan test 1: the operators, literals and nesting.
    #[test]
    fn comparisons_and_literals() {
        let c = ok(r#"status = "active" AND age > 30 AND contains(tags, "x")"#);
        assert_eq!(
            c.expression,
            "#n0 = :v0 AND #n1 > :v1 AND contains(#n2, :v2)"
        );
        assert_eq!(
            names(&c),
            vec![
                ("#n0".into(), "status".into()),
                ("#n1".into(), "age".into()),
                ("#n2".into(), "tags".into())
            ]
        );
        assert_eq!(
            Value::Object(c.values.clone()),
            json!({":v0": {"S": "active"}, ":v1": {"N": "30"}, ":v2": {"S": "x"}})
        );
        for (op, out) in [
            ("=", "="),
            ("==", "="),
            ("<>", "<>"),
            ("!=", "<>"),
            ("<", "<"),
            ("<=", "<="),
            (">", ">"),
            (">=", ">="),
        ] {
            assert_eq!(
                ok(&format!("a {op} 1")).expression,
                format!("#n0 {out} :v0")
            );
        }
        let c = ok("ok = true AND gone = false AND x = null AND n = -1.5e3 AND s = 'single'");
        assert_eq!(
            Value::Object(c.values),
            json!({":v0": {"BOOL": true}, ":v1": {"BOOL": false}, ":v2": {"NULL": true},
                   ":v3": {"N": "-1.5e3"}, ":v4": {"S": "single"}})
        );
        // Two attributes compared; a value on the left.
        assert_eq!(ok("a < b").expression, "#n0 < #n1");
        assert_eq!(ok("3 <= a").expression, ":v0 <= #n0");
        // Escapes inside strings.
        let c = ok(r#"s = "say \"hi\"\n""#);
        assert_eq!(c.values[":v0"], json!({"S": "say \"hi\"\n"}));
    }

    #[test]
    fn between_in_functions_and_paths() {
        let c = ok("age BETWEEN 18 AND 65");
        assert_eq!(c.expression, "#n0 BETWEEN :v0 AND :v1");
        let c = ok(r#"kind IN ("a", "b", 3)"#);
        assert_eq!(c.expression, "#n0 IN (:v0, :v1, :v2)");
        assert_eq!(c.values[":v2"], json!({"N": "3"}));
        assert_eq!(
            ok("attribute_exists(email)").expression,
            "attribute_exists(#n0)"
        );
        assert_eq!(
            ok("attribute_not_exists(deleted_at)").expression,
            "attribute_not_exists(#n0)"
        );
        let c = ok(r#"attribute_type(score, "N")"#);
        assert_eq!(c.expression, "attribute_type(#n0, :v0)");
        assert_eq!(c.values[":v0"], json!({"S": "N"}));
        assert_eq!(
            ok(r#"begins_with(sk, "order#")"#).expression,
            "begins_with(#n0, :v0)"
        );
        assert_eq!(ok("size(tags) > 2").expression, "size(#n0) > :v0");
        // Dotted paths and list indexes; a name used twice is one alias.
        let c = ok(r#"meta.owner.name = "ada" AND items[2].name <> meta.owner.name"#);
        assert_eq!(
            c.expression,
            "#n0.#n1.#n2 = :v0 AND #n3[2].#n2 <> #n0.#n1.#n2"
        );
        assert_eq!(c.names.len(), 4);
        // A backtick name: any text, never a keyword.
        let c = ok("`first name` = \"Ada\" AND `and` = 1");
        assert_eq!(c.names["#n0"], json!("first name"));
        assert_eq!(c.names["#n1"], json!("and"));
        // Functions are case-insensitive, keywords too.
        assert_eq!(
            ok("Attribute_Exists(a) and not b = 1 Or c = 2").expression,
            "attribute_exists(#n0) AND NOT #n1 = :v0 OR #n2 = :v1"
        );
    }

    #[test]
    fn nesting_keeps_the_grouping() {
        assert_eq!(
            ok("a = 1 AND (b = 2 OR c = 3)").expression,
            "#n0 = :v0 AND (#n1 = :v1 OR #n2 = :v2)"
        );
        assert_eq!(
            ok("(a = 1 AND b = 2) OR c = 3").expression,
            "#n0 = :v0 AND #n1 = :v1 OR #n2 = :v2"
        );
        assert_eq!(
            ok("NOT (a = 1 OR b = 2)").expression,
            "NOT (#n0 = :v0 OR #n1 = :v1)"
        );
        assert_eq!(ok("NOT NOT a = 1").expression, "NOT NOT #n0 = :v0");
        assert_eq!(
            ok("((a = 1))").cond,
            Cond::Cmp(
                Operand::Path(vec![Seg::Name("a".into())]),
                Cmp::Eq,
                Operand::Lit(Lit::N("1".into()))
            )
        );
        // AND binds tighter than OR.
        assert!(matches!(ok("a = 1 OR b = 2 AND c = 3").cond, Cond::Or(..)));
    }

    /// Reserved words are names like any other: aliased.
    #[test]
    fn reserved_words_are_aliased() {
        let c = ok(r#"status = "x" AND name = "y" AND size = 3 AND size(size) > 1 AND date = 1"#);
        assert_eq!(
            c.expression,
            "#n0 = :v0 AND #n1 = :v1 AND #n2 = :v2 AND size(#n2) > :v3 AND #n3 = :v4"
        );
        assert_eq!(
            names(&c),
            vec![
                ("#n0".into(), "status".into()),
                ("#n1".into(), "name".into()),
                ("#n2".into(), "size".into()),
                ("#n3".into(), "date".into())
            ]
        );
        assert!(!c.expression.contains("status") && !c.expression.contains("name ="));
    }

    /// Bad input names the column.
    #[test]
    fn errors_name_the_column() {
        let e = |s: &str| compile(s).unwrap_err();
        assert_eq!(
            e("age >"),
            "col 6: expected a value (\"text\", a number, true, false, null) or an attribute, found the end"
        );
        assert!(
            e("status = \"active").starts_with("col 10: a string without"),
            "{}",
            e("status = \"active")
        );
        assert!(e("a = 1 b = 2").starts_with("col 7: expected AND, OR or the end"));
        assert!(e("a 1").starts_with("col 3: expected a comparison"));
        assert!(e("a BETWEEN 1 2").starts_with("col 13: expected AND in BETWEEN"));
        assert!(e("a IN (1, 2").starts_with("col 11: expected `)` or `,`"));
        assert!(e("(a = 1").starts_with("col 7: expected `)`"));
        assert!(e("a = 1 AND").starts_with("col 10: expected a condition"));
        assert!(e("a = $").starts_with("col 5: unexpected `$`"));
        assert!(e("attribute_type(a, \"X\")").starts_with("col 19: attribute_type takes a type"));
        assert!(e("contains(a)").starts_with("col 11: expected `,` in contains"));
        assert!(e("a[x] = 1").starts_with("col 3: expected a list index"));
        assert!(e("12ab = 1").starts_with("col 3: a number runs into a name"));
        assert!(
            e("and = 1").starts_with("col 1: expected a condition")
                || e("and = 1").starts_with("col 1: `and` is a keyword"),
            "{}",
            e("and = 1")
        );
        assert!(e("").starts_with("col 1: expected a condition"));
        let deep = format!("{}a = 1{}", "(".repeat(100), ")".repeat(100));
        assert!(e(&deep).contains("nested too deep"));
        // Plain words are not expressions (the scan filter's fallback).
        for plain in ["12.5", "user#2", "[\"x\"]", "ada", "a b"] {
            assert!(compile(plain).is_err(), "{plain}");
        }
    }

    #[test]
    fn evaluation_follows_dynamodb() {
        let item = json!({
            "pk": {"S": "user#1"}, "age": {"N": "36"}, "ok": {"BOOL": true},
            "tags": {"SS": ["a", "x"]}, "meta": {"M": {"owner": {"S": "ada"}}},
            "list": {"L": [{"N": "1"}, {"S": "two"}]}, "none": {"NULL": true}
        });
        let m = |s: &str| matches(&parse(s).unwrap(), &item);
        assert!(m("age > 30 AND age < 40"));
        assert!(m("age = 36.0"));
        assert!(!m("age = \"36\""), "a type mismatch is false");
        assert!(m("age <> \"36\""));
        assert!(!m("missing = 1") && !m("missing <> 1"));
        assert!(m("age BETWEEN 30 AND 36") && !m("age BETWEEN 37 AND 99"));
        assert!(m("pk IN (\"user#2\", \"user#1\")"));
        assert!(m("begins_with(pk, \"user#\")") && !m("begins_with(pk, \"order\")"));
        assert!(m("contains(tags, \"x\") AND contains(pk, \"er#\")"));
        assert!(m("contains(list, \"two\")"));
        assert!(m(
            "attribute_exists(meta.owner) AND attribute_not_exists(meta.nope)"
        ));
        assert!(m(
            "meta.owner = \"ada\" AND list[1] = \"two\" AND list[0] = 1"
        ));
        assert!(m(
            "attribute_type(tags, \"SS\") AND attribute_type(none, \"NULL\")"
        ));
        assert!(m("size(tags) = 2 AND size(pk) = 6"));
        assert!(m("ok = true AND none = null"));
        assert!(m("NOT ok = false"));
        assert!(m("age < 1 OR ok = true"));
    }
}
