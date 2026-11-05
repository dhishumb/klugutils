//! Search text on stdin (7.1, beside `cli_out`): `kludge notes search -`,
//! `kludge kg search | symbol | show -` and `kl http history -` read the
//! query from stdin, since argv is visible to any process through `ps` and
//! a query can be the very secret being looked for. `kludge ask -` has the
//! same form (its own reader, worded for a question).
//!
//! - **The words**: `-` alone is stdin ([`STDIN`]); `-` among other words
//!   is a usage error ([`DASH_NOT_ALONE`], exit 2) - [`query_words`],
//!   called by each verb's pure parser, so the parsed query is `-` only
//!   for stdin.
//! - **Reading** ([`read_query`], before the store opens): a terminal
//!   stdin is refused, never waited on ([`STDIN_IS_TERMINAL`], exit 2);
//!   otherwise all of it, one trailing newline dropped, trimmed; empty is
//!   [`QUERY_EMPTY`] (exit 2). Output, `--json` and exit codes are
//!   otherwise the verb's own.

use std::io;

use crate::cli_out::{Out, Usage};

/// The query word that means stdin.
pub(crate) const STDIN: &str = "-";

/// Stdin is a terminal: exit 2.
pub(crate) const STDIN_IS_TERMINAL: &str =
    "kludge: - reads the query from stdin, which is a terminal";

/// Stdin held nothing but whitespace: exit 2.
pub(crate) const QUERY_EMPTY: &str = "kludge: the query is empty";

/// `-` with other words: a usage error (exit 2).
pub(crate) const DASH_NOT_ALONE: &str = "`-` (the query on stdin) stands alone";

/// The query of `words`: `-` for stdin, else the words joined by a space.
pub(crate) fn query_words(words: &[String]) -> Result<String, Usage> {
    if words.len() == 1 && words[0] == STDIN {
        return Ok(STDIN.into());
    }
    if words.iter().any(|w| w == STDIN) {
        return Err(Usage(DASH_NOT_ALONE.into()));
    }
    Ok(words.join(" "))
}

/// Where the query is read from (tests script it).
pub(crate) trait QueryInput {
    /// Whether stdin is a terminal.
    fn is_tty(&self) -> bool;
    /// All of stdin.
    fn read_all(&mut self) -> io::Result<String>;
}

/// The process's stdin.
pub(crate) struct RealStdin;

impl QueryInput for RealStdin {
    fn is_tty(&self) -> bool {
        use std::io::IsTerminal;
        io::stdin().is_terminal()
    }
    fn read_all(&mut self) -> io::Result<String> {
        let mut s = String::new();
        io::Read::read_to_string(&mut io::stdin(), &mut s)?;
        Ok(s)
    }
}

/// A usage error (exit 2) of one line.
fn usage_line(line: &str) -> Out {
    Out {
        notes: vec![line.to_string()],
        usage: true,
        ..Out::default()
    }
}

/// The query on stdin (module docs); the error is the verb's whole answer.
pub(crate) fn read_query(input: &mut dyn QueryInput) -> Result<String, Out> {
    if input.is_tty() {
        return Err(usage_line(STDIN_IS_TERMINAL));
    }
    let mut text = input
        .read_all()
        .map_err(|e| usage_line(&format!("kludge: read the query from stdin: {e}")))?;
    if text.ends_with('\n') {
        text.pop();
        if text.ends_with('\r') {
            text.pop();
        }
    }
    let q = text.trim();
    if q.is_empty() {
        return Err(usage_line(QUERY_EMPTY));
    }
    Ok(q.to_string())
}

/// Replace a `-` query with stdin's (else leave it).
pub(crate) fn resolve(query: &mut String, input: &mut dyn QueryInput) -> Result<(), Out> {
    if query == STDIN {
        *query = read_query(input)?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Scripted stdin.
    pub(crate) struct Piped {
        pub tty: bool,
        pub text: Option<String>,
        pub reads: usize,
    }

    impl Piped {
        pub(crate) fn new(text: &str) -> Self {
            Self {
                tty: false,
                text: Some(text.into()),
                reads: 0,
            }
        }
    }

    impl QueryInput for Piped {
        fn is_tty(&self) -> bool {
            self.tty
        }
        fn read_all(&mut self) -> io::Result<String> {
            self.reads += 1;
            Ok(self.text.take().unwrap_or_default())
        }
    }

    fn w(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_words_and_a_lone_dash() {
        assert_eq!(query_words(&w(&["-"])).unwrap(), "-");
        assert_eq!(query_words(&w(&["load", "user"])).unwrap(), "load user");
        assert_eq!(
            query_words(&w(&["-", "user"])).unwrap_err(),
            Usage(DASH_NOT_ALONE.into())
        );
        assert_eq!(
            query_words(&w(&["user", "-"])).unwrap_err().0,
            "`-` (the query on stdin) stands alone"
        );
        // A word that only starts with a dash is a word.
        assert_eq!(query_words(&w(&["-x-"])).unwrap(), "-x-");
    }

    #[test]
    fn stdin_is_read_whole_with_one_newline_dropped_and_trimmed() {
        assert_eq!(
            read_query(&mut Piped::new("api key rotation\n")).unwrap(),
            "api key rotation"
        );
        assert_eq!(
            read_query(&mut Piped::new("  two\nlines \r\n")).unwrap(),
            "two\nlines"
        );
        let mut q = "-".to_string();
        resolve(&mut q, &mut Piped::new("sk-live-secret\n")).unwrap();
        assert_eq!(q, "sk-live-secret");
        let mut q = "plain".to_string();
        let mut input = Piped::new("unread");
        resolve(&mut q, &mut input).unwrap();
        assert_eq!((q.as_str(), input.reads), ("plain", 0));
    }

    #[test]
    fn a_terminal_or_an_empty_stdin_is_exit_2() {
        let mut tty = Piped::new("never read");
        tty.tty = true;
        let out = read_query(&mut tty).unwrap_err();
        assert_eq!(out.code(), 2);
        assert_eq!(
            out.notes,
            vec!["kludge: - reads the query from stdin, which is a terminal".to_string()]
        );
        assert_eq!(tty.reads, 0, "a terminal is never waited on");
        for empty in ["", "\n", "   \n\t\n"] {
            let out = read_query(&mut Piped::new(empty)).unwrap_err();
            assert_eq!(out.code(), 2);
            assert_eq!(out.notes, vec!["kludge: the query is empty".to_string()]);
        }
    }
}
