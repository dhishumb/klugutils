//! The ending every `setup`, `update`, `install` and `migrate` run prints
//! after everything else: one line per product it touched, what needs the
//! owner, and one `next:` line. Made to be read from a photo of the
//! terminal: whatever stopped the run is in it, not only somewhere above.
//!
//! The steps record into [`Summary`] (on [`Ctx`]) as they go; `klug
//! update` runs migrate and install inside it, so the block is printed
//! once, by the outer command ([`finish`]). The last block is also kept
//! in `<root>/logs/last-ending.txt` for `klug report`.

use std::io::Write;
use std::path::PathBuf;

use crate::Ctx;
use crate::registry::Registry;
use crate::util::{Result, write_private};

/// How one product's part of the run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Installed or upgraded: the version.
    Ok(String),
    /// Moved into the new layout (and installed): the version.
    Moved(String),
    /// Installed outside klug at its pin, now recorded.
    Adopted(String),
    /// Why, with its log.
    Failed(String),
    /// Its installer asked to wait: why.
    Waiting(String),
    /// Not run: why.
    NotRun(String),
}

/// Priorities of a recorded `next:`; the highest wins.
pub const NEXT_FAILED: u8 = 50;
/// What the precheck found missing (src/precheck.rs): a product left out.
pub const NEXT_PRECHECK: u8 = 45;
pub const NEXT_KEYRING: u8 = 40;
pub const NEXT_PLY: u8 = 30;
/// What the closing check could not put right by itself.
pub const NEXT_CHECK: u8 = 20;
/// A build that may not read its Keychain items yet (`./klug grant
/// --fix`, src/grant.rs): before the privacy repair, which needs a click.
pub const NEXT_KEYCHAIN: u8 = 15;
pub const NEXT_PRIVACY: u8 = 10;

/// What a run did, for its ending.
#[derive(Debug, Default)]
pub struct Summary {
    /// The command the user typed (`update` when update runs migrate).
    pub verb: Option<String>,
    /// The run got past its arguments: an ending is due.
    pub started: bool,
    /// The new klug carried on in this one's place and printed its own.
    pub handed_off: bool,
    rows: Vec<(String, Outcome)>,
    needs: Vec<String>,
    /// What the run's check repaired by itself, one line each.
    repaired: Vec<String>,
    stops: Vec<String>,
    next: Option<(u8, String)>,
    current: Vec<String>,
}

impl Summary {
    /// The command, set by the outermost one only.
    pub fn begin(&mut self, verb: &str) {
        if self.verb.is_none() {
            self.verb = Some(verb.to_string());
        }
    }

    /// The command the user typed, for "run it again" lines.
    pub fn verb(&self) -> &str {
        self.verb.as_deref().unwrap_or("update")
    }

    /// How `name` ended; a later word replaces an earlier one (Ply waiting,
    /// then moved after its restart).
    pub fn product(&mut self, name: &str, o: Outcome) {
        match self.rows.iter_mut().find(|(n, _)| n == name) {
            Some(row) => row.1 = o,
            None => self.rows.push((name.to_string(), o)),
        }
    }

    /// What was said of `name` so far.
    pub fn outcome(&self, name: &str) -> Option<Outcome> {
        self.rows
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, o)| o.clone())
    }

    /// Each of `names` not run, unless it already has a word.
    pub fn not_run(&mut self, names: &[String], why: &str) {
        for n in names {
            if !self.rows.iter().any(|(r, _)| r == n) {
                self.rows
                    .push((n.clone(), Outcome::NotRun(why.to_string())));
            }
        }
    }

    /// Something only the owner can do (a click, a prompt to answer).
    pub fn need(&mut self, what: &str) {
        if !self.needs.iter().any(|n| n == what) {
            self.needs.push(what.to_string());
        }
    }

    /// Whether `what` is already one of the ending's `needs you` lines.
    pub fn has_need(&self, what: &str) -> bool {
        self.needs.iter().any(|n| n == what)
    }

    /// Something the run's check put right by itself (src/check.rs).
    pub fn repaired(&mut self, what: &str) {
        if !self.repaired.iter().any(|n| n == what) {
            self.repaired.push(what.to_string());
        }
    }

    /// Why the run stopped, when no product line says it.
    pub fn stop(&mut self, why: &str) {
        if !self.stops.iter().any(|s| s == why) {
            self.stops.push(why.to_string());
        }
    }

    /// The command to run next; the highest priority wins, the first of
    /// equals.
    pub fn next(&mut self, priority: u8, cmd: &str) {
        if self.next.as_ref().is_none_or(|(p, _)| priority > *p) {
            self.next = Some((priority, cmd.to_string()));
        }
    }

    /// The selected products this run found current.
    pub fn current(&mut self, names: &[String]) {
        for n in names {
            if !self.current.contains(n) {
                self.current.push(n.clone());
            }
        }
    }

    /// The `next:` command.
    fn next_line(&self, code: i32) -> String {
        let again = format!("./klug {}", self.verb());
        if let Some((_, n)) = &self.next {
            return n.clone();
        }
        let failed: Vec<&str> = self
            .rows
            .iter()
            .filter(|(_, o)| matches!(o, Outcome::Failed(_)))
            .map(|(n, _)| n.as_str())
            .collect();
        if !failed.is_empty() {
            return format!(
                "{again}   (once what stopped {} above is fixed)",
                failed.join(" ")
            );
        }
        if !self.stops.is_empty() || code != 0 {
            return format!("{again}   (once what stopped it is fixed)");
        }
        let waiting: Vec<&str> = self
            .rows
            .iter()
            .filter(|(_, o)| matches!(o, Outcome::Waiting(_)))
            .map(|(n, _)| n.as_str())
            .collect();
        if !waiting.is_empty() {
            return format!("{again}   (once {} is ready)", waiting.join(" "));
        }
        "nothing more to do".to_string()
    }

    /// The block, every line; the last one is `next: …`.
    pub fn lines(&self, versions: &dyn Fn(&str) -> Option<String>, code: i32) -> Vec<String> {
        let mut v = vec![format!("== klug {}: the end", self.verb())];
        for (n, o) in &self.rows {
            let what = match o {
                Outcome::Ok(ver) => format!("ok {ver}"),
                Outcome::Moved(ver) => format!("ok {ver}, moved into the new layout"),
                Outcome::Adopted(ver) => format!("ok {ver} (adopted)"),
                Outcome::Failed(why) => format!("FAILED: {why}"),
                Outcome::Waiting(why) => format!("waiting: {why}"),
                Outcome::NotRun(why) => format!("not run: {why}"),
            };
            v.push(format!("  {n:<8} {what}"));
        }
        let current: Vec<String> = self
            .current
            .iter()
            .filter(|n| !self.rows.iter().any(|(r, _)| r == *n))
            .map(|n| match versions(n) {
                Some(ver) => format!("{n} {ver}"),
                None => n.clone(),
            })
            .collect();
        if !current.is_empty() {
            v.push(format!("  current: {}", current.join(", ")));
        }
        if self.rows.is_empty()
            && current.is_empty()
            && self.stops.is_empty()
            && self.repaired.is_empty()
        {
            v.push("  no product changed".to_string());
        }
        for r in &self.repaired {
            v.push(format!("  repaired: {r}"));
        }
        for s in &self.stops {
            v.push(format!("  stopped: {s}"));
        }
        for n in &self.needs {
            v.push(format!("  needs you: {n}"));
        }
        v.push(format!("next: {}", self.next_line(code)));
        v
    }
}

/// Where the last ending is kept.
pub fn last_path(ctx: &Ctx) -> PathBuf {
    ctx.klug_home.join("logs").join("last-ending.txt")
}

/// Prints the ending of an outer `setup`, `update`, `install` or
/// `migrate` (after everything else it printed), keeps a copy for `klug
/// report`, and returns the exit code. An error is printed here too
/// (`klug: …`), so the block stays last. Nothing for a run that never
/// started (bad arguments, --dry-run) or that the new klug took over.
pub fn finish(ctx: &Ctx, out: &mut dyn Write, r: Result<i32>) -> Result<i32> {
    {
        let s = ctx.run.borrow();
        if !s.started || s.handed_off {
            return r;
        }
    }
    let code = match r {
        Ok(c) => c,
        Err(e) => {
            let _ = writeln!(out, "klug: {e}");
            let first = e.lines().next().unwrap_or("").to_string();
            ctx.run.borrow_mut().stop(&first);
            2
        }
    };
    let reg = Registry::open_read(&ctx.klug_home).ok();
    let versions = |n: &str| -> Option<String> {
        reg.as_ref()?
            .tenant(n)
            .ok()
            .flatten()
            .and_then(|r| r.installed_version)
    };
    let lines = ctx.run.borrow().lines(&versions, code);
    let _ = writeln!(out);
    for l in &lines {
        let _ = writeln!(out, "{l}");
    }
    let _ = out.flush();
    let path = last_path(ctx);
    if let Some(dir) = path.parent()
        && crate::util::private_dir(dir).is_ok()
    {
        let mut text = format!(
            "{} (exit {code})\n",
            crate::util::local_stamp(crate::util::now_secs())
        );
        for l in &lines {
            text.push_str(l);
            text.push('\n');
        }
        let _ = write_private(&path, text.as_bytes());
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn a_failure_names_its_reason_and_the_next_command() {
        let mut s = Summary::default();
        s.begin("update");
        s.begin("migrate");
        s.product("ply", Outcome::Ok("3.16.2".into()));
        s.product(
            "kludge",
            Outcome::Failed("its installer failed (log: ~/x/kludge.log)".into()),
        );
        s.not_run(
            &["issei".to_string(), "kludge".to_string()],
            "kludge failed first",
        );
        let l = s.lines(&none, 1);
        assert_eq!(l[0], "== klug update: the end");
        assert_eq!(l[1], "  ply      ok 3.16.2");
        assert_eq!(
            l[2],
            "  kludge   FAILED: its installer failed (log: ~/x/kludge.log)"
        );
        assert_eq!(l[3], "  issei    not run: kludge failed first");
        assert_eq!(
            l.last().unwrap(),
            "next: ./klug update   (once what stopped kludge above is fixed)"
        );
    }

    #[test]
    fn the_highest_next_wins_and_a_quiet_run_has_nothing_to_do() {
        let mut s = Summary::default();
        s.begin("setup");
        s.current(&["tatami".to_string()]);
        let l = s.lines(&|n| (n == "tatami").then(|| "1.7.1".to_string()), 0);
        assert_eq!(
            l,
            [
                "== klug setup: the end",
                "  current: tatami 1.7.1",
                "next: nothing more to do"
            ]
        );
        s.next(NEXT_PRIVACY, "./klug privacy fix tatami");
        s.next(NEXT_PLY, "./klug setup   (answer yes)");
        s.next(NEXT_PRIVACY, "./klug privacy fix pluck");
        s.need("tatami: Accessibility");
        s.need("tatami: Accessibility");
        let l = s.lines(&none, 0);
        assert_eq!(l.iter().filter(|x| x.contains("needs you")).count(), 1);
        assert_eq!(l.last().unwrap(), "next: ./klug setup   (answer yes)");
    }

    #[test]
    fn a_later_word_replaces_an_earlier_one() {
        let mut s = Summary::default();
        s.product("ply", Outcome::Waiting("x".into()));
        s.product("ply", Outcome::Moved("3.16.2".into()));
        let l = s.lines(&none, 0);
        assert_eq!(l[1], "  ply      ok 3.16.2, moved into the new layout");
        assert_eq!(l.last().unwrap(), "next: nothing more to do");
    }
}
