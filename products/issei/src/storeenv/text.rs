//! One env of a gitops project's store env as `KEY=value` text, and
//! such text back into the store: the mass edit, one env at a time.
//!
//! How the text is obtained is the caller's: the Env tab's `E` hands
//! [`export`]'s text to the editor and reads the file back, `I` and
//! `issei import` read a file. This module only turns text into
//! changes ([`parse`] → [`changes`] → [`apply`]), so another front end
//! can take the editor's place without touching it.
//!
//! - [`Mode::Edit`] (the text handed out, changed): a changed line is
//!   stored (origin `edited`), a new line is a new key, a line taken out
//!   removes its value (a secret goes back to a `- needs value`
//!   placeholder), a line left as it was changes nothing.
//! - [`Mode::Merge`] (a file from elsewhere): its values are stored, a
//!   key it adds is new, a key it does not name and a blank value in it
//!   change nothing.
//!
//! A text that does not parse changes nothing and names the line; the
//! line itself is never quoted (it may hold a secret). Nothing here
//! prints or logs a value.

use crate::{
    config::Config,
    db::Db,
    envfile::{self, EnvDoc, EnvLine},
    model::{App, Project},
    projenv,
};

use super::{Cell, Grid, Missing};

/// What a filled secret is written as while secrets are masked: a line
/// left with it keeps the value.
pub const MASK: &str = crate::db::browse::MASK;
/// The comment over a secret with no value (an empty `KEY=` line).
pub const MISSING: &str = "# missing secret";

/// One `KEY=value` line of the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// 1-based.
    pub line: usize,
    pub key: String,
    pub value: String,
}

/// The pairs of `text`, in order. Comments and blank lines are skipped;
/// a line that is not `KEY=value` (or `export KEY=value`) or a key given
/// twice is an error naming the line, never quoting it.
pub fn parse(text: &str) -> Result<Vec<Line>, String> {
    let doc = EnvDoc::parse(text);
    let mut out: Vec<Line> = Vec::new();
    for (i, l) in doc.lines.iter().enumerate() {
        match l {
            EnvLine::Invalid { error, .. } => {
                return Err(format!("line {}: {}", i + 1, reason(error)));
            }
            EnvLine::Pair { key, value, .. } => {
                if let Some(first) = out.iter().find(|x| &x.key == key) {
                    return Err(format!(
                        "line {}: {key} is given twice (first on line {})",
                        i + 1,
                        first.line
                    ));
                }
                out.push(Line {
                    line: i + 1,
                    key: key.clone(),
                    value: value.clone(),
                });
            }
            EnvLine::Blank | EnvLine::Comment(_) => {}
        }
    }
    Ok(out)
}

/// The parser's reason without the text it quotes.
fn reason(error: &str) -> String {
    if error.starts_with("expected KEY=value") {
        "not KEY=value".into()
    } else if error.starts_with("bad key") {
        "not a valid key (a letter or _, then letters, digits, _ . -)".into()
    } else if error.starts_with("unexpected") {
        "text after the closing quote".into()
    } else {
        error.split('`').next().unwrap_or(error).trim().to_string()
    }
}

/// How a text is read back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode<'a> {
    /// `base` (what [`export`] handed out) as changed: only what differs
    /// from it is applied, and a line taken out removes its value.
    Edit { base: &'a str },
    /// Merged over the env: values stored, new keys added; nothing
    /// removed, a blank never clears a value.
    Merge,
}

/// One change to one env.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Store this value (blank: a new key with no value yet).
    Set { key: String, value: String },
    /// Remove the value.
    Clear { key: String },
}

/// The cell of `key` in `col`, if the grid has the key.
fn cell_of<'a>(g: &'a Grid, col: usize, key: &str) -> Option<&'a Cell> {
    g.row(key).and_then(|r| g.cell(r, col))
}

/// Whether the env has nothing at all for a key: no value, no
/// placeholder, no stored blank.
fn absent(c: Option<&Cell>) -> bool {
    c.is_none_or(|c| c.value.is_none() && c.origin.is_none() && !c.needs_value)
}

/// What `text` changes in `env` of the grid `g`, by `mode`. Pure: reads
/// nothing but its arguments. An error names the line; nothing is to
/// be applied then.
pub fn changes(g: &Grid, env: &str, mode: Mode, text: &str) -> Result<Vec<Change>, String> {
    let col = g
        .col(env)
        .ok_or_else(|| format!("`{}` has no `{env}` environment", g.slug))?;
    let edited = parse(text)?;
    let mask_error = |l: &Line, what: &str| {
        format!(
            "line {}: {} holds the mask {MASK}, not a value: type the value, or {what} the line",
            l.line, l.key
        )
    };
    let mut out = Vec::new();
    match mode {
        Mode::Edit { base } => {
            let base = parse(base).map_err(|e| format!("the text handed out: {e}"))?;
            for l in &edited {
                match base.iter().find(|b| b.key == l.key) {
                    Some(b) if b.value == l.value => {}
                    Some(_) if l.value == MASK => return Err(mask_error(l, "take out")),
                    Some(_) if l.value.trim().is_empty() => {
                        out.push(Change::Clear { key: l.key.clone() })
                    }
                    Some(_) => out.push(Change::Set {
                        key: l.key.clone(),
                        value: l.value.clone(),
                    }),
                    None if l.value == MASK => return Err(mask_error(l, "take out")),
                    None if l.value.trim().is_empty() => {
                        if absent(cell_of(g, col, &l.key)) {
                            out.push(Change::Set {
                                key: l.key.clone(),
                                value: String::new(),
                            });
                        }
                    }
                    None => out.push(Change::Set {
                        key: l.key.clone(),
                        value: l.value.clone(),
                    }),
                }
            }
            for b in &base {
                if !edited.iter().any(|l| l.key == b.key) {
                    out.push(Change::Clear { key: b.key.clone() });
                }
            }
        }
        Mode::Merge => {
            for l in &edited {
                let c = cell_of(g, col, &l.key);
                let value = c.and_then(|c| c.value.as_deref());
                if l.value == MASK {
                    if value.is_none() {
                        return Err(mask_error(l, "leave out"));
                    }
                } else if l.value.trim().is_empty() {
                    if absent(c) {
                        out.push(Change::Set {
                            key: l.key.clone(),
                            value: String::new(),
                        });
                    }
                } else if value != Some(l.value.as_str()) {
                    out.push(Change::Set {
                        key: l.key.clone(),
                        value: l.value.clone(),
                    });
                }
            }
        }
    }
    Ok(out)
}

/// What [`apply`] did to one env.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    pub env: String,
    /// Values stored over another value or a placeholder.
    pub changed: usize,
    /// Of those, placeholders (secrets that had no value) filled.
    pub filled: usize,
    /// Keys the env did not have.
    pub added: usize,
    /// Values removed (a secret's: a placeholder again).
    pub removed: usize,
    /// The env's missing secrets afterwards.
    pub missing: Missing,
}

impl Applied {
    /// `xq1: 2 changed (2 secrets filled), 1 new, 0 removed; 1 of 3
    /// secrets missing for xq1`. Counts only, never a value.
    pub fn line(&self) -> String {
        let mut s = if self.changed + self.added + self.removed == 0 {
            format!("{}: nothing changed", self.env)
        } else {
            format!(
                "{}: {} changed{}, {} new, {} removed",
                self.env,
                self.changed,
                match self.filled {
                    0 => String::new(),
                    1 => " (1 secret filled)".into(),
                    n => format!(" ({n} secrets filled)"),
                },
                self.added,
                self.removed
            )
        };
        if self.missing.total > 0 {
            s.push_str("; ");
            if self.missing.missing == 0 {
                s.push_str(&format!("every secret has a value in {}", self.env));
            } else {
                s.push_str(&self.missing.line());
            }
        }
        s
    }
}

/// Apply `text` to `env` (a column name, or local / dev / qa / prod as
/// a launch maps them) of `project`, for `app` (which decides `local`'s
/// host and port and adds its secrets), by `mode`: all of it in one
/// transaction, or nothing. A text that does not parse is an error
/// starting `nothing changed:` that names the line.
pub fn apply(
    db: &Db,
    cfg: &Config,
    project: &Project,
    app: Option<&App>,
    env: &str,
    text: &str,
    mode: Mode,
) -> anyhow::Result<Applied> {
    let pid = project
        .id
        .ok_or_else(|| anyhow::anyhow!("project {} is not stored", project.slug))?;
    let env = super::env_name(db, cfg, project, env)?;
    let g = super::grid(db, cfg, project, app);
    let col = g
        .col(&env)
        .ok_or_else(|| anyhow::anyhow!("`{}` has no `{env}` environment", project.slug))?;
    let todo =
        changes(&g, &env, mode, text).map_err(|e| anyhow::anyhow!("nothing changed: {e}"))?;
    let mut done = Applied {
        env: env.clone(),
        ..Default::default()
    };
    let tx = db.conn().unchecked_transaction()?;
    for ch in &todo {
        match ch {
            Change::Set { key, value } => {
                let c = cell_of(&g, col, key);
                let new = absent(c);
                super::set(db, cfg, project, app, &env, key, value, None)?;
                if new {
                    done.added += 1;
                } else if !value.is_empty() {
                    done.changed += 1;
                    if c.is_some_and(|c| c.needs_value && c.value.is_none()) {
                        done.filled += 1;
                    }
                }
            }
            Change::Clear { key } => {
                if clear(db, cfg, project, app, pid, &env, key, cell_of(&g, col, key))? {
                    done.removed += 1;
                }
            }
        }
    }
    tx.commit()?;
    db.rebuild_master()?;
    let after = super::grid(db, cfg, project, app);
    done.missing = after
        .missing
        .iter()
        .find(|m| m.env == env)
        .cloned()
        .unwrap_or_default();
    Ok(done)
}

/// Remove the value of `key` in `env`; whether there was one. A secret
/// keeps its row, blank, so it is a placeholder again. A value gitops
/// gave (or once gave) is blanked, origin `edited`, rather than
/// deleted: a deleted row would be added back by the next refresh, and
/// the store, not gitops, decides; `t` takes gitops's value back. Any
/// other value's row is deleted, unless a value from beneath (`local`'s
/// from the dev env, the `*` secrets) would show again: then a blank
/// row holds the removal.
#[allow(clippy::too_many_arguments)]
fn clear(
    db: &Db,
    cfg: &Config,
    project: &Project,
    app: Option<&App>,
    pid: i64,
    env: &str,
    key: &str,
    cell: Option<&Cell>,
) -> anyhow::Result<bool> {
    let Some(cell) = cell.filter(|c| c.value.is_some()) else {
        // A placeholder, a blank or nothing: no value to remove.
        return Ok(false);
    };
    let row = db.project_var(pid, env, key)?;
    let keep_row = cell.secret || row.as_ref().is_none_or(|r| r.gitops_value.is_some());
    if !keep_row {
        db.delete_project_var(pid, env, key)?;
        let shows = projenv::resolve(db, cfg, project, app, env)?
            .vars
            .iter()
            .any(|v| v.key == key && !v.value.trim().is_empty());
        if !shows {
            return Ok(true);
        }
    }
    db.set_project_value(pid, env, key, "", cell.secret.then_some(true))?;
    Ok(true)
}

/// `env` of `project` (for `app`) as the text [`apply`] reads back in
/// [`Mode::Edit`]: a header saying how it is read, the keys with a value
/// (`KEY=value`, a secret's as [`MASK`] when `mask`; a stored blank as
/// `KEY=`), then each secret with no value as an empty `KEY=` under
/// [`MISSING`]. With `mask` off the file holds the secrets' values in
/// plain text, as the grid shows them after `*`.
pub fn export(
    db: &Db,
    cfg: &Config,
    project: &Project,
    app: Option<&App>,
    env: &str,
    mask: bool,
) -> anyhow::Result<String> {
    let env = super::env_name(db, cfg, project, env)?;
    let g = super::grid(db, cfg, project, app);
    let col = g
        .col(&env)
        .ok_or_else(|| anyhow::anyhow!("`{}` has no `{env}` environment", project.slug))?;
    let mut values = String::new();
    let mut missing = String::new();
    let mut masked = false;
    for (r, key) in g.keys.iter().enumerate() {
        let Some(c) = g.cell(r, col) else {
            continue;
        };
        match &c.value {
            Some(_) if c.secret && mask => {
                masked = true;
                values.push_str(&format!("{key}={MASK}\n"));
            }
            Some(v) => {
                values.push_str(&envfile::dotenv_line(key, v));
                values.push('\n');
            }
            None if c.needs_value => missing.push_str(&format!("\n{MISSING}\n{key}=\n")),
            None if c.origin.is_some() => values.push_str(&format!("{key}=\n")),
            None => {}
        }
    }
    let mut out = format!(
        "# issei: {}{}, env {env} in the store. Edit, save and close: only what you change is applied.\n\
         # A KEY= line under \"{MISSING}\" is a secret with no value: type it after the =.\n\
         # Taking a line out removes its value (a secret goes back to a placeholder).\n",
        project.slug,
        app.map(|a| format!(" / {}", a.app_id)).unwrap_or_default()
    );
    if masked {
        out.push_str(&format!(
            "# {MASK} stands for a secret's value: left as it is, the value is kept.\n"
        ));
    }
    out.push('\n');
    out.push_str(&values);
    out.push_str(&missing);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Grid {
        let cell = |value: Option<&str>, secret: bool, needs: bool, origin: bool| Cell {
            value: value.map(String::from),
            secret,
            origin: origin.then_some(projenv::Origin::Gitops),
            needs_value: needs,
            ..Default::default()
        };
        Grid {
            slug: "p".into(),
            envs: vec!["xq1".into()],
            keys: vec!["HOST".into(), "TOKEN".into(), "PW".into(), "BLANK".into()],
            cells: vec![
                vec![cell(Some("h"), false, false, true)],
                vec![cell(Some("fake-t"), true, false, true)],
                vec![cell(None, true, true, false)],
                vec![cell(None, false, false, true)],
            ],
            ..Default::default()
        }
    }

    const BASE: &str = "# head\n\nHOST=h\nTOKEN=********\nBLANK=\n\n# missing secret\nPW=\n";

    #[test]
    fn parse_names_the_line_never_its_text() {
        let e = parse("A=1\n# c\nfake-secret-line\n").unwrap_err();
        assert_eq!(e, "line 3: not KEY=value");
        let e = parse("A=\"fake-open\n").unwrap_err();
        assert!(e.starts_with("line 1: unterminated"), "{e}");
        assert!(!e.contains("fake"), "{e}");
        let e = parse("A='x' fake\n").unwrap_err();
        assert_eq!(e, "line 1: text after the closing quote");
        let e = parse("A=1\nB=2\nA=3\n").unwrap_err();
        assert_eq!(e, "line 3: A is given twice (first on line 1)");
        let ok = parse("# x\nexport A=1\n\nB=\"two words\"\n").unwrap();
        assert_eq!(
            ok,
            vec![
                Line {
                    line: 2,
                    key: "A".into(),
                    value: "1".into()
                },
                Line {
                    line: 4,
                    key: "B".into(),
                    value: "two words".into()
                }
            ]
        );
    }

    #[test]
    fn an_edit_applies_only_what_differs() {
        let g = grid();
        let edit = Mode::Edit { base: BASE };
        // Unchanged: nothing.
        assert_eq!(changes(&g, "xq1", edit, BASE).unwrap(), vec![]);
        // The placeholder filled, the mask kept, HOST changed, a new key,
        // BLANK taken out.
        let text = "HOST=h2\nTOKEN=********\nPW=fake-pw\nNEW=1\n";
        assert_eq!(
            changes(&g, "xq1", edit, text).unwrap(),
            vec![
                Change::Set {
                    key: "HOST".into(),
                    value: "h2".into()
                },
                Change::Set {
                    key: "PW".into(),
                    value: "fake-pw".into()
                },
                Change::Set {
                    key: "NEW".into(),
                    value: "1".into()
                },
                Change::Clear {
                    key: "BLANK".into()
                },
            ]
        );
        // A value emptied is a removal; a line taken out too.
        assert_eq!(
            changes(&g, "xq1", edit, "HOST=\nBLANK=\nPW=\n").unwrap(),
            vec![
                Change::Clear { key: "HOST".into() },
                Change::Clear {
                    key: "TOKEN".into()
                },
            ]
        );
        // The mask where there was no masked value: refused, the line named.
        let e = changes(&g, "xq1", edit, &format!("{BASE}NEW={MASK}\n")).unwrap_err();
        assert!(e.starts_with("line 9: NEW holds the mask"), "{e}");
        // A bad line: refused.
        let e = changes(&g, "xq1", edit, "HOST=h\nfake-oops\n").unwrap_err();
        assert_eq!(e, "line 2: not KEY=value");
    }

    #[test]
    fn a_merge_stores_values_and_never_removes() {
        let g = grid();
        let text = "HOST=h\nTOKEN=\nPW=fake-pw\nNEW=\nOTHER=2\n";
        assert_eq!(
            changes(&g, "xq1", Mode::Merge, text).unwrap(),
            vec![
                Change::Set {
                    key: "PW".into(),
                    value: "fake-pw".into()
                },
                Change::Set {
                    key: "NEW".into(),
                    value: String::new()
                },
                Change::Set {
                    key: "OTHER".into(),
                    value: "2".into()
                },
            ]
        );
        // The mask keeps a value; over no value it is refused.
        assert_eq!(
            changes(&g, "xq1", Mode::Merge, &format!("TOKEN={MASK}\n")).unwrap(),
            vec![]
        );
        assert!(changes(&g, "xq1", Mode::Merge, &format!("PW={MASK}\n")).is_err());
        assert!(changes(&g, "nope", Mode::Merge, "").is_err());
    }

    #[test]
    fn the_summary_line_has_counts_only() {
        let a = Applied {
            env: "xq1".into(),
            changed: 2,
            filled: 2,
            added: 1,
            removed: 0,
            missing: Missing {
                env: "xq1".into(),
                missing: 1,
                total: 3,
            },
        };
        assert_eq!(
            a.line(),
            "xq1: 2 changed (2 secrets filled), 1 new, 0 removed; 1 of 3 secrets missing for xq1"
        );
        let none = Applied {
            env: "dit".into(),
            missing: Missing {
                env: "dit".into(),
                missing: 0,
                total: 3,
            },
            ..Default::default()
        };
        assert_eq!(
            none.line(),
            "dit: nothing changed; every secret has a value in dit"
        );
    }
}
