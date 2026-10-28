//! Command definitions and command-line parsing.
//!
//! Port of qutebrowser's `commands/parser.py`, the argument handling in `commands/command.py`
//! and `argparser.py`, and `replace_variables` from `commands/runners.py`. Commands are
//! declared as data (`CommandSpec`) so the same table drives parsing, completion, `:help`,
//! and remote registration over RPC.

use crate::modeman::KeyMode;
use crate::split;
use std::collections::BTreeMap;
use std::fmt;

/// Errors raised while parsing or dispatching a command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandError {
    /// Nothing but whitespace / colons.
    Empty,
    NoSuchCommand {
        name: String,
        similar: Option<String>,
    },
    /// A command 1.0.0 removed (`removed::REMOVED`): `message` says what to use instead.
    Removed { name: String, message: String },
    /// Argument parsing failed for `command`.
    Argument { command: String, message: String },
    /// Not allowed in the current mode etc.
    Prerequisites(String),
    /// Variable replacement failed, or any other runtime error.
    Other(String),
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::Empty => write!(f, "No command given"),
            CommandError::NoSuchCommand {
                name,
                similar: Some(s),
            } => {
                write!(f, "{name}: no such command (did you mean :{s}?)")
            }
            CommandError::NoSuchCommand {
                name,
                similar: None,
            } => write!(f, "{name}: no such command"),
            CommandError::Removed { message, .. } => f.write_str(message),
            CommandError::Argument { command, message } => write!(f, "{command}: {message}"),
            CommandError::Prerequisites(m) | CommandError::Other(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for CommandError {}

/// What kind of completion an argument wants (resolved by the completion layer).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    Command,
    Url,
    Setting,
    SettingValue,
    Bind,
    Session,
    Tab,
    Quickmark,
    Bookmark,
    Window,
    HelpTopic,
    Process,
    Custom(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArgKind {
    Positional {
        optional: bool,
    },
    /// Collects all remaining positionals (`*args`).
    Vararg {
        optional: bool,
    },
    Flag {
        short: Option<char>,
        takes_value: bool,
        default: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArgSpec {
    /// Name as written on the command line for flags (`--bg`), and the key in `ParsedArgs`.
    pub name: String,
    pub kind: ArgKind,
    pub desc: String,
    pub choices: Option<Vec<String>>,
    pub completion: Option<CompletionKind>,
    /// Integer-typed argument (validated at parse time).
    pub integer: bool,
}

impl ArgSpec {
    pub fn positional(name: &str, desc: &str) -> Self {
        Self::new(name, desc, ArgKind::Positional { optional: false })
    }
    pub fn optional(name: &str, desc: &str) -> Self {
        Self::new(name, desc, ArgKind::Positional { optional: true })
    }
    pub fn vararg(name: &str, desc: &str, optional: bool) -> Self {
        Self::new(name, desc, ArgKind::Vararg { optional })
    }
    pub fn flag(name: &str, short: char, desc: &str) -> Self {
        Self::new(
            name,
            desc,
            ArgKind::Flag {
                short: Some(short),
                takes_value: false,
                default: None,
            },
        )
    }
    pub fn option(name: &str, short: Option<char>, desc: &str) -> Self {
        Self::new(
            name,
            desc,
            ArgKind::Flag {
                short,
                takes_value: true,
                default: None,
            },
        )
    }
    fn new(name: &str, desc: &str, kind: ArgKind) -> Self {
        Self {
            name: name.to_string(),
            kind,
            desc: desc.to_string(),
            choices: None,
            completion: None,
            integer: false,
        }
    }
    pub fn choices(mut self, choices: &[&str]) -> Self {
        self.choices = Some(choices.iter().map(|s| s.to_string()).collect());
        self
    }
    pub fn completion(mut self, kind: CompletionKind) -> Self {
        self.completion = Some(kind);
        self
    }
    pub fn integer(mut self) -> Self {
        self.integer = true;
        self
    }
    pub fn default(mut self, value: &str) -> Self {
        if let ArgKind::Flag { default, .. } = &mut self.kind {
            *default = Some(value.to_string());
        }
        self
    }
    pub fn is_flag(&self) -> bool {
        matches!(self.kind, ArgKind::Flag { .. })
    }
    pub fn takes_value(&self) -> bool {
        matches!(
            self.kind,
            ArgKind::Flag {
                takes_value: true,
                ..
            }
        )
    }
}

/// Declarative description of a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSpec {
    pub name: String,
    pub desc: String,
    pub args: Vec<ArgSpec>,
    /// Maximum number of splits for positional arguments (`None` = shell-split everything).
    pub maxsplit: Option<usize>,
    /// Modes the command may run in (`None` = all).
    pub modes: Option<Vec<KeyMode>>,
    /// `;;` is not treated as a command separator (e.g. `:bind`, `:spawn`).
    pub no_cmd_split: bool,
    /// `{url}`-style variables are left alone.
    pub no_replace_variables: bool,
    pub takes_count: bool,
    pub debug: bool,
    /// Registered by an external script over RPC (invocations are forwarded to it).
    pub remote: Option<String>,
    /// Known but not implemented by this browser: hidden from completion.
    pub not_implemented: bool,
}

impl CommandSpec {
    pub fn new(name: &str, desc: &str) -> Self {
        Self {
            name: name.to_string(),
            desc: desc.to_string(),
            args: Vec::new(),
            maxsplit: None,
            modes: None,
            no_cmd_split: false,
            no_replace_variables: false,
            takes_count: false,
            debug: false,
            remote: None,
            not_implemented: false,
        }
    }
    pub fn arg(mut self, arg: ArgSpec) -> Self {
        self.args.push(arg);
        self
    }
    pub fn maxsplit(mut self, n: usize) -> Self {
        self.maxsplit = Some(n);
        self
    }
    pub fn modes(mut self, modes: &[KeyMode]) -> Self {
        self.modes = Some(modes.to_vec());
        self
    }
    pub fn not_modes(mut self, not: &[KeyMode]) -> Self {
        self.modes = Some(
            KeyMode::ALL
                .into_iter()
                .filter(|m| !not.contains(m))
                .collect(),
        );
        self
    }
    pub fn no_cmd_split(mut self) -> Self {
        self.no_cmd_split = true;
        self
    }
    pub fn no_replace_variables(mut self) -> Self {
        self.no_replace_variables = true;
        self
    }
    pub fn count(mut self) -> Self {
        self.takes_count = true;
        self
    }
    pub fn debug(mut self) -> Self {
        self.debug = true;
        self
    }

    /// Flags that consume the following token (`-s`, `--something`).
    pub fn flags_with_args(&self) -> Vec<String> {
        let mut out = Vec::new();
        for a in &self.args {
            if let ArgKind::Flag {
                short,
                takes_value: true,
                ..
            } = &a.kind
            {
                if let Some(s) = short {
                    out.push(format!("-{s}"));
                }
                out.push(format!("--{}", a.name));
            }
        }
        out
    }

    pub fn positional_args(&self) -> impl Iterator<Item = &ArgSpec> {
        self.args.iter().filter(|a| !a.is_flag())
    }

    pub fn validate_mode(&self, mode: KeyMode) -> Result<(), CommandError> {
        match &self.modes {
            Some(modes) if !modes.contains(&mode) => {
                let names: Vec<_> = modes.iter().map(|m| m.name()).collect();
                Err(CommandError::Prerequisites(format!(
                    "{}: This command is only allowed in {} mode, not {}.",
                    self.name,
                    names.join("/"),
                    mode
                )))
            }
            _ => Ok(()),
        }
    }

    fn arg_error(&self, message: impl Into<String>) -> CommandError {
        CommandError::Argument {
            command: self.name.clone(),
            message: message.into(),
        }
    }

    /// Parse split arguments against this spec (argparse semantics: `--flag`, `--flag=v`,
    /// `-f v`, `--` ends flags, positionals in order, `*args` collects the rest).
    pub fn parse_args(&self, args: &[String]) -> Result<ParsedArgs, CommandError> {
        let mut parsed = ParsedArgs::default();
        let mut positionals: Vec<String> = Vec::new();
        let mut only_positional = false;
        let mut i = 0;
        while i < args.len() {
            let tok = &args[i];
            i += 1;
            if only_positional || tok == "-" || !tok.starts_with('-') || looks_numeric(tok) {
                positionals.push(tok.clone());
                continue;
            }
            if tok == "--" {
                only_positional = true;
                continue;
            }
            if let Some(long) = tok.strip_prefix("--") {
                let (name, inline_value) = match long.split_once('=') {
                    Some((n, v)) => (n, Some(v.to_string())),
                    None => (long, None),
                };
                let spec = self
                    .args
                    .iter()
                    .find(|a| a.is_flag() && a.name == name)
                    .ok_or_else(|| self.arg_error(format!("unrecognized arguments: {tok}")))?;
                self.store_flag(&mut parsed, spec, inline_value, args, &mut i, tok)?;
                continue;
            }
            // Short flags, possibly combined (`-tb`) or with attached value (`-sfoo`).
            let shorts: Vec<char> = tok[1..].chars().collect();
            let mut j = 0;
            while j < shorts.len() {
                let c = shorts[j];
                let spec = self
                    .args
                    .iter()
                    .find(|a| matches!(&a.kind, ArgKind::Flag { short: Some(s), .. } if *s == c))
                    .ok_or_else(|| self.arg_error(format!("unrecognized arguments: {tok}")))?;
                if spec.takes_value() {
                    let rest: String = shorts[j + 1..].iter().collect();
                    let inline = (!rest.is_empty()).then_some(rest);
                    self.store_flag(&mut parsed, spec, inline, args, &mut i, tok)?;
                    break;
                }
                self.store_flag(&mut parsed, spec, None, args, &mut i, tok)?;
                j += 1;
            }
        }

        // Defaults for options that were not given.
        for a in &self.args {
            if let ArgKind::Flag {
                takes_value: true,
                default: Some(d),
                ..
            } = &a.kind
            {
                parsed
                    .flags
                    .entry(a.name.clone())
                    .or_insert_with(|| FlagValue::Value(d.clone()));
            }
        }

        // Assign positionals.
        let specs: Vec<&ArgSpec> = self.positional_args().collect();
        let mut it = positionals.into_iter().peekable();
        for spec in &specs {
            match &spec.kind {
                ArgKind::Positional { optional } => match it.next() {
                    Some(v) => {
                        self.check_value(spec, &v)?;
                        parsed.positional.push(v);
                    }
                    None if *optional => {}
                    None => {
                        let missing: Vec<String> = specs
                            .iter()
                            .skip(parsed.positional.len())
                            .filter(|s| {
                                matches!(
                                    s.kind,
                                    ArgKind::Positional { optional: false }
                                        | ArgKind::Vararg { optional: false }
                                )
                            })
                            .map(|s| s.name.clone())
                            .collect();
                        return Err(self.arg_error(format!(
                            "the following arguments are required: {}",
                            missing.join(", ")
                        )));
                    }
                },
                ArgKind::Vararg { optional } => {
                    let rest: Vec<String> = it.by_ref().collect();
                    if rest.is_empty() && !optional {
                        return Err(self.arg_error(format!(
                            "the following arguments are required: {}",
                            spec.name
                        )));
                    }
                    for v in &rest {
                        self.check_value(spec, v)?;
                    }
                    parsed.positional.extend(rest);
                }
                ArgKind::Flag { .. } => unreachable!(),
            }
        }
        let extra: Vec<String> = it.collect();
        if !extra.is_empty() {
            return Err(self.arg_error(format!("unrecognized arguments: {}", extra.join(" "))));
        }
        Ok(parsed)
    }

    fn store_flag(
        &self,
        parsed: &mut ParsedArgs,
        spec: &ArgSpec,
        inline_value: Option<String>,
        args: &[String],
        i: &mut usize,
        tok: &str,
    ) -> Result<(), CommandError> {
        if spec.takes_value() {
            let value = match inline_value {
                Some(v) => v,
                None => {
                    if *i >= args.len() {
                        return Err(
                            self.arg_error(format!("argument {tok}: expected one argument"))
                        );
                    }
                    *i += 1;
                    args[*i - 1].clone()
                }
            };
            self.check_value(spec, &value)?;
            parsed
                .flags
                .insert(spec.name.clone(), FlagValue::Value(value));
        } else {
            if inline_value.is_some() {
                return Err(self.arg_error(format!("argument {tok}: ignored explicit argument")));
            }
            parsed.flags.insert(spec.name.clone(), FlagValue::Set);
        }
        Ok(())
    }

    fn check_value(&self, spec: &ArgSpec, value: &str) -> Result<(), CommandError> {
        if let Some(choices) = &spec.choices
            && !choices.iter().any(|c| c == value)
        {
            return Err(self.arg_error(format!(
                "Invalid value {value} - expected one of: {}",
                choices.join(", ")
            )));
        }
        if spec.integer && value.parse::<i64>().is_err() {
            return Err(self.arg_error(format!("Invalid int value {value}")));
        }
        Ok(())
    }
}

/// `-1` style tokens are positionals, not flags (argparse's negative-number rule).
fn looks_numeric(tok: &str) -> bool {
    tok.starts_with('-')
        && tok.len() > 1
        && tok[1..].chars().all(|c| c.is_ascii_digit() || c == '.')
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlagValue {
    Set,
    Value(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedArgs {
    pub positional: Vec<String>,
    pub flags: BTreeMap<String, FlagValue>,
}

impl ParsedArgs {
    pub fn flag(&self, name: &str) -> bool {
        self.flags.contains_key(name)
    }
    pub fn value(&self, name: &str) -> Option<&str> {
        match self.flags.get(name) {
            Some(FlagValue::Value(v)) => Some(v),
            _ => None,
        }
    }
    pub fn int(&self, name: &str) -> Option<i64> {
        self.value(name).and_then(|v| v.parse().ok())
    }
    pub fn pos(&self, i: usize) -> Option<&str> {
        self.positional.get(i).map(String::as_str)
    }
    pub fn rest(&self, from: usize) -> &[String] {
        &self.positional[from.min(self.positional.len())..]
    }
}

/// All known commands.
#[derive(Clone, Debug, Default)]
pub struct CommandRegistry {
    commands: BTreeMap<String, CommandSpec>,
}

impl CommandRegistry {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn register(&mut self, spec: CommandSpec) {
        self.commands.insert(spec.name.clone(), spec);
    }
    pub fn unregister(&mut self, name: &str) -> Option<CommandSpec> {
        self.commands.remove(name)
    }
    pub fn get(&self, name: &str) -> Option<&CommandSpec> {
        self.commands.get(name)
    }
    pub fn specs(&self) -> impl Iterator<Item = &CommandSpec> {
        self.commands.values()
    }
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.commands.keys().map(String::as_str)
    }
    pub fn iter(&self) -> impl Iterator<Item = &CommandSpec> {
        self.commands.values()
    }
    pub fn len(&self) -> usize {
        self.commands.len()
    }
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Closest command name for "did you mean" (difflib-style cutoff of 0.6).
    pub fn closest(&self, name: &str) -> Option<String> {
        self.names()
            .map(|c| (similarity(name, c), c))
            .filter(|(r, _)| *r >= 0.6)
            .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap())
            .map(|(_, c)| c.to_string())
    }
}

/// Normalized similarity in `0.0..=1.0` based on the optimal string alignment distance
/// (Levenshtein plus adjacent transpositions, so `opne` is close to `open`).
pub fn similarity(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let w = b.len() + 1;
    let mut d = vec![0usize; (a.len() + 1) * w];
    for i in 0..=a.len() {
        d[i * w] = i;
    }
    for (j, cell) in d.iter_mut().enumerate().take(b.len() + 1) {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (d[(i - 1) * w + j] + 1)
                .min(d[i * w + j - 1] + 1)
                .min(d[(i - 1) * w + j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[(i - 2) * w + j - 2] + 1);
            }
            d[i * w + j] = v;
        }
    }
    1.0 - d[a.len() * w + b.len()] as f64 / a.len().max(b.len()) as f64
}

/// Settings the parser reads.
#[derive(Clone, Debug, Default)]
pub struct ParserConfig {
    pub aliases: BTreeMap<String, String>,
    /// `completion.use_best_match`.
    pub use_best_match: bool,
}

/// One parsed command of a command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseResult {
    pub name: String,
    /// Raw (split) arguments, before flag parsing and variable replacement.
    pub args: Vec<String>,
    /// `[name, arg, arg...]`, with separators kept when parsing with `keep`.
    pub cmdline: Vec<String>,
}

/// Splits a command line into commands and arguments.
#[derive(Clone, Copy, Debug, Default)]
pub struct CommandParser {
    /// Accept unambiguous prefixes (`:tab-fo` for `:tab-focus`), used by completion.
    pub partial_match: bool,
    /// Suggest similar commands in errors.
    pub find_similar: bool,
}

impl CommandParser {
    pub fn new(partial_match: bool, find_similar: bool) -> Self {
        Self {
            partial_match,
            find_similar,
        }
    }

    fn apply_alias(text: &str, aliases: &BTreeMap<String, String>) -> String {
        let trimmed = text.trim();
        let (first, rest) = match trimmed.split_once(char::is_whitespace) {
            Some((f, r)) => (f, Some(r.trim_start())),
            None => (trimmed, None),
        };
        let Some(alias) = aliases.get(first) else {
            return text.to_string();
        };
        let mut new_cmd = match rest {
            Some(r) => format!("{alias} {r}"),
            None => alias.clone(),
        };
        if text.ends_with(' ') {
            new_cmd.push(' ');
        }
        new_cmd
    }

    /// Split on `;;` (unless the first command has `no_cmd_split`) and parse every part.
    pub fn parse_all(
        &self,
        text: &str,
        registry: &CommandRegistry,
        config: &ParserConfig,
        use_aliases: bool,
        keep: bool,
    ) -> Result<Vec<ParseResult>, CommandError> {
        let text = text.trim().trim_start_matches(':').trim();
        if text.is_empty() {
            return Err(CommandError::Empty);
        }
        let text = if use_aliases {
            Self::apply_alias(text, &config.aliases)
        } else {
            text.to_string()
        };
        let sub_texts: Vec<String> = if text.contains(";;") {
            let first = text.split(";;").next().unwrap_or_default();
            let result = self.parse(first, registry, config, keep)?;
            let no_split = registry.get(&result.name).is_some_and(|c| c.no_cmd_split);
            if no_split {
                vec![text.clone()]
            } else {
                text.split(";;").map(|s| s.trim().to_string()).collect()
            }
        } else {
            vec![text.clone()]
        };
        sub_texts
            .iter()
            .map(|s| self.parse(s, registry, config, keep))
            .collect()
    }

    /// Parse one command (no `;;` handling).
    pub fn parse(
        &self,
        text: &str,
        registry: &CommandRegistry,
        config: &ParserConfig,
        keep: bool,
    ) -> Result<ParseResult, CommandError> {
        let (cmdstr, sep, argstr) = match text.find(' ') {
            Some(i) => (&text[..i], " ", &text[i + 1..]),
            None => (text, "", ""),
        };
        if cmdstr.is_empty() {
            return Err(CommandError::Empty);
        }
        let mut name = cmdstr.to_string();
        if self.partial_match {
            name = self.completion_match(&name, registry, config);
        }
        let Some(cmd) = registry.get(&name) else {
            if let Some(message) = crate::removed::command(cmdstr) {
                return Err(CommandError::Removed {
                    name: cmdstr.to_string(),
                    message,
                });
            }
            let similar = if self.find_similar {
                registry.closest(cmdstr)
            } else {
                None
            };
            return Err(CommandError::NoSuchCommand {
                name: cmdstr.to_string(),
                similar,
            });
        };
        let args = Self::split_args(cmd, argstr, keep);
        let cmdline = if keep && !args.is_empty() {
            let mut v = vec![name.clone(), format!("{sep}{}", args[0])];
            v.extend(args[1..].iter().cloned());
            v
        } else if keep {
            vec![name.clone(), sep.to_string()]
        } else {
            let mut v = vec![name.clone()];
            v.extend(args.iter().cloned());
            v
        };
        Ok(ParseResult {
            name,
            args,
            cmdline,
        })
    }

    fn completion_match(
        &self,
        cmdstr: &str,
        registry: &CommandRegistry,
        config: &ParserConfig,
    ) -> String {
        let mut matches: Vec<&str> = registry.names().filter(|c| c.contains(cmdstr)).collect();
        matches.sort_by_key(|c| c.len());
        if matches.len() == 1 || (matches.len() > 1 && config.use_best_match) {
            matches[0].to_string()
        } else {
            cmdstr.to_string()
        }
    }

    fn split_args(cmd: &CommandSpec, argstr: &str, keep: bool) -> Vec<String> {
        // Unlike qutebrowser, tolerate extra spaces between the command and its arguments
        // (`:open   -t foo`); with `keep` the exact text must survive for completion.
        let argstr = if keep { argstr } else { argstr.trim_start() };
        if argstr.is_empty() {
            return Vec::new();
        }
        let Some(maxsplit) = cmd.maxsplit else {
            return split::split(argstr, keep);
        };
        // Flags are still split individually; everything after the first non-flag argument is
        // kept together (up to maxsplit further splits).
        let split_args = split::simple_split(argstr, keep, None);
        let flags_with_args = cmd.flags_with_args();
        let mut flag_arg_count = 0;
        for (i, arg) in split_args.iter().enumerate() {
            let arg = arg.trim();
            if arg.starts_with('-') {
                if flags_with_args.iter().any(|f| f == arg) {
                    flag_arg_count += 1;
                }
            } else {
                return split::simple_split(argstr, keep, Some(i + maxsplit + flag_arg_count));
            }
        }
        split_args
    }
}

/// Variables usable in command arguments, e.g. `{url}` or `{clipboard}`.
pub const VARIABLES: &[&str] = &[
    "url",
    "url:pretty",
    "url:domain",
    "url:auth",
    "url:scheme",
    "url:username",
    "url:password",
    "url:host",
    "url:port",
    "url:path",
    "url:query",
    "url:yank",
    "title",
    "clipboard",
    "primary",
];

/// Replace `{var}` occurrences in `args` using `resolve`; `{{var}}` yields the literal `{var}`.
/// Each variable is resolved at most once, and values are not re-expanded.
pub fn replace_variables(
    args: &[String],
    mut resolve: impl FnMut(&str) -> Result<String, String>,
) -> Result<Vec<String>, CommandError> {
    let mut cache: BTreeMap<String, String> = BTreeMap::new();
    let mut out = Vec::with_capacity(args.len());
    for arg in args {
        let mut result = String::with_capacity(arg.len());
        let mut rest = arg.as_str();
        while let Some(start) = rest.find('{') {
            result.push_str(&rest[..start]);
            let after = &rest[start..];
            // Escaped form: {{var}}
            if let Some(inner) = after.strip_prefix("{{")
                && let Some(end) = inner.find("}}")
                && VARIABLES.contains(&&inner[..end])
            {
                result.push('{');
                result.push_str(&inner[..end]);
                result.push('}');
                rest = &inner[end + 2..];
                continue;
            }
            let inner = &after[1..];
            match inner.find('}') {
                Some(end) if VARIABLES.contains(&&inner[..end]) => {
                    let name = &inner[..end];
                    if !cache.contains_key(name) {
                        let v = resolve(name).map_err(CommandError::Other)?;
                        cache.insert(name.to_string(), v);
                    }
                    result.push_str(&cache[name]);
                    rest = &inner[end + 1..];
                }
                _ => {
                    result.push('{');
                    rest = inner;
                }
            }
        }
        result.push_str(rest);
        out.push(result);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> CommandRegistry {
        let mut r = CommandRegistry::new();
        r.register(
            CommandSpec::new("cmd-set-text", "Preset the statusbar to some text.")
                .arg(ArgSpec::flag("space", 's', "Add a space after the text."))
                .arg(ArgSpec::flag("append", 'a', "Append to the current text."))
                .arg(ArgSpec::flag(
                    "run-on-count",
                    'r',
                    "Run the command if a count is given.",
                ))
                .arg(ArgSpec::positional("text", "The commandline to set."))
                .maxsplit(0),
        );
        r.register(
            CommandSpec::new("open", "Open a URL.")
                .arg(ArgSpec::flag("bg", 'b', "Background tab."))
                .arg(ArgSpec::flag("tab", 't', "New tab."))
                .arg(ArgSpec::flag("window", 'w', "New window."))
                .arg(ArgSpec::flag("secure", 's', "https"))
                .arg(ArgSpec::flag("private", 'p', "Private window."))
                .arg(ArgSpec::flag("related", 'r', "Related tab."))
                .arg(ArgSpec::optional("url", "The URL to open.").completion(CompletionKind::Url))
                .maxsplit(0)
                .count(),
        );
        r.register(
            CommandSpec::new("tab-focus", "Focus a tab.")
                .arg(ArgSpec::optional("index", "Index").integer())
                .count(),
        );
        r.register(
            CommandSpec::new("tab-close", "Close tab.")
                .arg(ArgSpec::flag("prev", 'p', "prev"))
                .arg(ArgSpec::flag("next", 'n', "next")),
        );
        r.register(
            CommandSpec::new("bind", "Bind a key.")
                .arg(ArgSpec::option("mode", Some('m'), "Mode").default("normal"))
                .arg(ArgSpec::flag("default", 'd', "Restore default"))
                .arg(ArgSpec::positional("key", "Key"))
                .arg(ArgSpec::optional("command", "Command"))
                .maxsplit(1)
                .no_cmd_split(),
        );
        r.register(
            CommandSpec::new("spawn", "Spawn a process.")
                .arg(ArgSpec::flag("userscript", 'u', "Userscript"))
                .arg(ArgSpec::option("output-messages", Some('m'), "msgs"))
                .arg(ArgSpec::vararg("cmdline", "Command line", false))
                .no_cmd_split(),
        );
        r.register(
            CommandSpec::new("message-info", "Show info")
                .arg(ArgSpec::positional("text", "text"))
                .arg(ArgSpec::optional("count", "n").integer()),
        );
        r.register(
            CommandSpec::new("scroll", "Scroll")
                .arg(
                    ArgSpec::positional("direction", "dir")
                        .choices(&["up", "down", "left", "right", "top", "bottom"]),
                )
                .count(),
        );
        r.register(
            CommandSpec::new("set", "Set option")
                .arg(ArgSpec::flag("temp", 't', "temp"))
                .arg(ArgSpec::optional("option", "opt"))
                .arg(ArgSpec::optional("value", "val")),
        );
        r
    }

    fn parse_all(text: &str) -> Result<Vec<ParseResult>, CommandError> {
        CommandParser::new(false, true).parse_all(
            text,
            &registry(),
            &ParserConfig::default(),
            false,
            false,
        )
    }

    #[test]
    fn parse_result_cases() {
        let cases: &[(&str, &str, &[&str])] = &[
            ("cmd-set-text -s :open", "cmd-set-text", &["-s", ":open"]),
            (
                "cmd-set-text :open {url:pretty}",
                "cmd-set-text",
                &[":open {url:pretty}"],
            ),
            (
                "cmd-set-text -s :open -t",
                "cmd-set-text",
                &["-s", ":open -t"],
            ),
            (
                "cmd-set-text :open -t -r {url:pretty}",
                "cmd-set-text",
                &[":open -t -r {url:pretty}"],
            ),
            (
                "cmd-set-text -s :open -b",
                "cmd-set-text",
                &["-s", ":open -b"],
            ),
            (
                "cmd-set-text :open -b -r {url:pretty}",
                "cmd-set-text",
                &[":open -b -r {url:pretty}"],
            ),
            (
                "cmd-set-text -s :open -w",
                "cmd-set-text",
                &["-s", ":open -w"],
            ),
            (
                "cmd-set-text :open -w {url:pretty}",
                "cmd-set-text",
                &["-w", ":open -w {url:pretty}"][1..],
            ),
            ("cmd-set-text /", "cmd-set-text", &["/"]),
            ("cmd-set-text ?", "cmd-set-text", &["?"]),
            ("cmd-set-text :", "cmd-set-text", &[":"]),
            (
                ":open -t http://x.org/a b",
                "open",
                &["-t", "http://x.org/a b"],
            ),
            ("open   -t   foo bar", "open", &["-t", "foo bar"]),
            ("tab-focus 3", "tab-focus", &["3"]),
            (
                "bind --mode insert <Ctrl-x> open -t foo ;; back",
                "bind",
                &["--mode", "insert", "<Ctrl-x>", "open -t foo ;; back"],
            ),
            (
                "bind -m insert <Ctrl-x> open -t foo",
                "bind",
                &["-m", "insert", "<Ctrl-x>", "open -t foo"],
            ),
            (
                "spawn -u foo \"bar baz\"",
                "spawn",
                &["-u", "foo", "bar baz"],
            ),
        ];
        for (command, name, args) in cases {
            let results = parse_all(command).unwrap_or_else(|e| panic!("{command}: {e}"));
            assert_eq!(results.len(), 1, "{command}");
            assert_eq!(results[0].name, *name, "{command}");
            assert_eq!(results[0].args, *args, "{command}");
        }
    }

    #[test]
    fn chaining() {
        let results = parse_all("open foo ;; tab-close ;;scroll down").unwrap();
        let names: Vec<_> = results.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["open", "tab-close", "scroll"]);
        assert_eq!(results[0].args, ["foo"]);
        assert_eq!(results[2].args, ["down"]);
        assert!(matches!(
            parse_all("open foo ;; nope"),
            Err(CommandError::NoSuchCommand { .. })
        ));
    }

    #[test]
    fn empty_and_unknown() {
        for text in ["", " ", ":", " : "] {
            assert_eq!(parse_all(text), Err(CommandError::Empty), "{text:?}");
        }
        let err = parse_all("tabfocus").unwrap_err();
        assert_eq!(
            err.to_string(),
            "tabfocus: no such command (did you mean :tab-focus?)"
        );
        let err = CommandParser::new(false, false)
            .parse_all(
                "tabfocus",
                &registry(),
                &ParserConfig::default(),
                false,
                false,
            )
            .unwrap_err();
        assert_eq!(err.to_string(), "tabfocus: no such command");
    }

    #[test]
    fn aliases() {
        let mut config = ParserConfig::default();
        config.aliases.insert("o".into(), "open -t".into());
        config.aliases.insert("q".into(), "tab-close".into());
        let p = CommandParser::new(false, true);
        let r = p
            .parse_all("o foo bar", &registry(), &config, true, false)
            .unwrap();
        assert_eq!(r[0].name, "open");
        assert_eq!(r[0].args, ["-t", "foo bar"]);
        let r = p.parse_all("q", &registry(), &config, true, false).unwrap();
        assert_eq!(r[0].name, "tab-close");
        // Alias to an unknown command fails like the command would.
        config.aliases.insert("bad".into(), "nope".into());
        assert!(matches!(
            p.parse_all("bad", &registry(), &config, true, false),
            Err(CommandError::NoSuchCommand { .. })
        ));
        // Aliases are not applied when disabled.
        assert!(matches!(
            p.parse_all("o foo", &registry(), &config, false, false),
            Err(CommandError::NoSuchCommand { .. })
        ));
    }

    #[test]
    fn partial_matching() {
        let mut r = CommandRegistry::new();
        for n in ["one", "two", "two-foo"] {
            r.register(CommandSpec::new(n, ""));
        }
        let mut config = ParserConfig::default();
        let p = CommandParser::new(true, false);
        assert_eq!(p.parse("on", &r, &config, false).unwrap().name, "one");
        config.use_best_match = false;
        assert!(matches!(
            p.parse("tw", &r, &config, false),
            Err(CommandError::NoSuchCommand { .. })
        ));
        config.use_best_match = true;
        assert_eq!(p.parse("tw", &r, &config, false).unwrap().name, "two");
    }

    #[test]
    fn keep_preserves_text() {
        let p = CommandParser::new(false, false);
        for text in [
            "open  -t   foo bar ",
            "cmd-set-text -s :open",
            "spawn -u foo \"bar baz\"  ",
        ] {
            let r = p
                .parse(text, &registry(), &ParserConfig::default(), true)
                .unwrap();
            assert_eq!(r.cmdline.concat(), text, "{text:?}");
        }
    }

    #[test]
    fn arg_parsing() {
        let reg = registry();
        let open = reg.get("open").unwrap();
        let a = open.parse_args(&["-t".into(), "http://x".into()]).unwrap();
        assert!(a.flag("tab"));
        assert!(!a.flag("bg"));
        assert_eq!(a.pos(0), Some("http://x"));
        let a = open.parse_args(&["-bt".into()]).unwrap();
        assert!(a.flag("tab") && a.flag("bg"));
        assert_eq!(a.pos(0), None);
        let a = open.parse_args(&["--".into(), "-weird".into()]).unwrap();
        assert_eq!(a.pos(0), Some("-weird"));
        assert_eq!(
            open.parse_args(&["--nope".into()]).unwrap_err().to_string(),
            "open: unrecognized arguments: --nope"
        );
        assert_eq!(
            open.parse_args(&["a".into(), "b".into()])
                .unwrap_err()
                .to_string(),
            "open: unrecognized arguments: b"
        );

        let bind = reg.get("bind").unwrap();
        let a = bind
            .parse_args(&[
                "--mode".into(),
                "insert".into(),
                "<Ctrl-x>".into(),
                "open -t foo".into(),
            ])
            .unwrap();
        assert_eq!(a.value("mode"), Some("insert"));
        assert_eq!(a.pos(0), Some("<Ctrl-x>"));
        assert_eq!(a.pos(1), Some("open -t foo"));
        let a = bind
            .parse_args(&["--mode=caret".into(), "j".into()])
            .unwrap();
        assert_eq!(a.value("mode"), Some("caret"));
        let a = bind.parse_args(&["-minsert".into(), "j".into()]).unwrap();
        assert_eq!(a.value("mode"), Some("insert"));
        let a = bind.parse_args(&["j".into()]).unwrap();
        assert_eq!(a.value("mode"), Some("normal"));
        assert_eq!(
            bind.parse_args(&[]).unwrap_err().to_string(),
            "bind: the following arguments are required: key"
        );
        assert_eq!(
            bind.parse_args(&["--mode".into()]).unwrap_err().to_string(),
            "bind: argument --mode: expected one argument"
        );

        let spawn = reg.get("spawn").unwrap();
        assert_eq!(
            spawn.parse_args(&["-u".into()]).unwrap_err().to_string(),
            "spawn: the following arguments are required: cmdline"
        );

        let scroll = reg.get("scroll").unwrap();
        assert!(scroll.parse_args(&["down".into()]).is_ok());
        assert_eq!(
            scroll
                .parse_args(&["sideways".into()])
                .unwrap_err()
                .to_string(),
            "scroll: Invalid value sideways - expected one of: up, down, left, right, top, bottom"
        );
        let focus = reg.get("tab-focus").unwrap();
        assert_eq!(
            focus.parse_args(&["x".into()]).unwrap_err().to_string(),
            "tab-focus: Invalid int value x"
        );
        assert_eq!(focus.parse_args(&["-1".into()]).unwrap().pos(0), Some("-1"));

        // Flags after `--` and a lone `-` are positionals.
        let set = reg.get("set").unwrap();
        let a = set
            .parse_args(&["-t".into(), "a".into(), "-".into()])
            .unwrap();
        assert!(a.flag("temp"));
        assert_eq!(a.positional, ["a", "-"]);
    }

    #[test]
    fn mode_validation() {
        let spec = CommandSpec::new("x", "").modes(&[KeyMode::Normal, KeyMode::Insert]);
        assert!(spec.validate_mode(KeyMode::Normal).is_ok());
        assert_eq!(
            spec.validate_mode(KeyMode::Hint).unwrap_err().to_string(),
            "x: This command is only allowed in normal/insert mode, not hint."
        );
        let spec = CommandSpec::new("y", "").not_modes(&[KeyMode::Normal]);
        assert!(spec.validate_mode(KeyMode::Normal).is_err());
        assert!(spec.validate_mode(KeyMode::Insert).is_ok());
    }

    #[test]
    fn variables() {
        let args: Vec<String> = [
            "open",
            "{url}",
            "x{url:host}y",
            "{{url}}",
            "{nope}",
            "{clipboard}{clipboard}",
            "{url",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let mut calls = 0;
        let out = replace_variables(&args, |name| {
            calls += 1;
            Ok(match name {
                "url" => "https://e.com/{url}".to_string(),
                "url:host" => "e.com".to_string(),
                "clipboard" => "clip".to_string(),
                other => return Err(format!("unknown {other}")),
            })
        })
        .unwrap();
        assert_eq!(
            out,
            [
                "open",
                "https://e.com/{url}",
                "xe.comy",
                "{url}",
                "{nope}",
                "clipclip",
                "{url"
            ]
        );
        assert_eq!(calls, 3, "each variable resolved once");
        let err = replace_variables(&["{primary}".to_string()], |_| {
            Err("Clipboard is empty.".into())
        })
        .unwrap_err();
        assert_eq!(err.to_string(), "Clipboard is empty.");
    }

    #[test]
    fn closest_command() {
        let r = registry();
        assert_eq!(r.closest("tabfocus").as_deref(), Some("tab-focus"));
        assert_eq!(r.closest("opne").as_deref(), Some("open"));
        assert_eq!(r.closest("zzzzzzzz"), None);
    }
}
