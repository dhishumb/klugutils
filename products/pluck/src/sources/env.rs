//! A tool's keys and their values (3.12.0, taken out of Kludge's profile
//! env, 3.9.0, for Issei's env): listed masked, revealed with `Ctrl+e`,
//! copied for real, edited with the value on stdin.
//!
//! A *scope* is what one listing call shows and one `Ctrl+e` reveals: a
//! Kludge profile, an Issei project. Within it a key sits in a *part*:
//! Kludge's `http` or `env`, Issei's `<env>/<app>`. The values live here,
//! by scope, never in a tree's nodes (which outlive a level); a scope is
//! revealed only while its level shows, and masked again on leaving it,
//! on hide and on any view change.
//!
//! `KeyEdit` is a key being named or edited, and `KeyEditor` what the
//! panel asks of the source whose keys it edits in its search field
//! (`Mode::KeyName`, `Mode::KeyValue`).

use std::collections::HashMap;

use serde::Deserialize;

use super::Waker;
use super::cli::one_line;

/// One key: `part` is where it sits in its scope; `secret` is the stored
/// flag; `masked` says that `value` is the tool's mask (`********`), not
/// the value — a secret, or a key that only looks secret — unless it was
/// listed revealed.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct EnvEntry {
    pub part: String,
    pub key: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub masked: bool,
    /// A key Kludge 8.2.0 added empty to this profile because another
    /// profile made it (`profile show --json`'s `placeholder`): not set
    /// here, and read as absent until it is.
    #[serde(default)]
    pub placeholder: bool,
    /// Drawn hidden until revealed: masked, or a stored secret (set when
    /// listed, and kept across a revealed answer, where nothing is
    /// masked).
    #[serde(skip)]
    pub hide: bool,
}

/// A placeholder key's hint (3.27.1).
pub const PLACEHOLDER: &str = "not set (placeholder)";

/// A scope's values, as its listing gave them.
pub struct EnvValues {
    pub revealed: bool,
    pub entries: Vec<EnvEntry>,
}

/// The values of each scope listed, masked unless `reveal` names it.
#[derive(Default)]
pub struct Envs {
    values: HashMap<String, EnvValues>,
    reveal: Option<String>,
}

impl Envs {
    #[cfg(test)]
    pub fn get(&self, scope: &str) -> Option<&EnvValues> {
        self.values.get(scope)
    }

    pub fn has(&self, scope: &str) -> bool {
        self.values.contains_key(scope)
    }

    pub fn entry(&self, scope: &str, part: &str, key: &str) -> Option<&EnvEntry> {
        self.values
            .get(scope)?
            .entries
            .iter()
            .find(|e| e.part == part && e.key == key)
    }

    /// The scope shown revealed (or on its way).
    pub fn revealing(&self) -> Option<&str> {
        self.reveal.as_deref()
    }

    /// Whether `scope`'s values are here revealed.
    pub fn shows_secrets(&self, scope: &str) -> bool {
        self.reveal.as_deref() == Some(scope) && self.values.get(scope).is_some_and(|v| v.revealed)
    }

    /// A key row's hint: its value, a hidden one masked unless revealed.
    pub fn hint(&self, scope: &str, part: &str, key: &str) -> String {
        let Some(e) = self.entry(scope, part, key) else {
            return String::new();
        };
        if e.placeholder {
            return PLACEHOLDER.into();
        }
        if e.hide && !self.shows_secrets(scope) {
            super::mask(&e.value)
        } else {
            one_line(&e.value)
        }
    }

    /// The real value when it is here (not masked by the tool).
    pub fn real_value(&self, scope: &str, part: &str, key: &str) -> Option<String> {
        let e = self.entry(scope, part, key)?;
        // `masked`: what is here is the tool's mask, never copied.
        (!e.masked).then(|| e.value.clone())
    }

    /// A listing of `scope` arrived: kept, a key hidden before staying
    /// hidden (a revealed answer masks nothing).
    pub fn put(&mut self, scope: String, revealed: bool, mut list: Vec<EnvEntry>) {
        if let Some(old) = self.values.get(&scope) {
            for e in list.iter_mut() {
                e.hide |= old
                    .entries
                    .iter()
                    .any(|o| o.hide && o.part == e.part && o.key == e.key);
            }
        }
        self.values.insert(
            scope,
            EnvValues {
                revealed,
                entries: list,
            },
        );
    }

    /// `scope` is to be shown revealed (its revealed listing is asked
    /// for); any other scope is masked again first (its scope returned).
    pub fn start_reveal(&mut self, scope: &str, mask: &str) -> Option<String> {
        let other = self.unreveal(mask);
        self.reveal = Some(scope.to_string());
        other
    }

    /// The revealed listing of the scope `start_reveal` named arrived:
    /// kept, unless the reveal was undone meanwhile. False: dropped.
    pub fn put_revealed(&mut self, scope: String, list: Vec<EnvEntry>) -> bool {
        if self.reveal.as_deref() != Some(scope.as_str()) {
            return false;
        }
        self.put(scope, true, list);
        true
    }

    /// The revealed listing failed: nothing is revealed.
    pub fn reveal_failed(&mut self) {
        self.reveal = None;
    }

    /// Mask the revealed scope again: every value of the revealed answer
    /// goes (one only the tool's name rule masks included), the hidden
    /// ones as `mask` at once. The scope, whose level should list again.
    pub fn unreveal(&mut self, mask: &str) -> Option<String> {
        let scope = self.reveal.take()?;
        if let Some(v) = self.values.get_mut(&scope) {
            for e in v.entries.iter_mut() {
                if e.hide {
                    e.value = mask.to_string();
                    e.masked = true;
                }
            }
            v.revealed = false;
        }
        Some(scope)
    }

    /// Everything goes (a profile change).
    pub fn clear(&mut self) {
        self.values.clear();
        self.reveal = None;
    }

    /// The footer's `Ctrl+e` word for a level of `scope`.
    pub fn reveal_key(&self, scope: &str) -> String {
        let m = crate::platform::MOD_LABEL;
        if self.reveal.as_deref() == Some(scope) {
            format!("{m}e hide")
        } else {
            format!("{m}e reveal")
        }
    }
}

/// The value of `part`/`key` in a revealed listing; never the tool's
/// mask (`masked`), which must not be copied or edited. `tool` and
/// `scope` (`the profile`) name them in the message.
pub fn find_value(
    list: Vec<EnvEntry>,
    part: &str,
    key: &str,
    tool: &str,
    scope: &str,
) -> Result<String, String> {
    let e = list
        .into_iter()
        .find(|e| e.part == part && e.key == key)
        .ok_or_else(|| format!("{key} is no longer in {scope}"))?;
    if e.masked {
        return Err(format!("{key}: {tool} gave its mask, not its value"));
    }
    Ok(e.value)
}

/// A key name both tools take: `[A-Za-z_][A-Za-z0-9_]*`.
pub fn valid_key(k: &str) -> bool {
    let mut c = k.chars();
    c.next()
        .is_some_and(|f| f.is_ascii_alphabetic() || f == '_')
        && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// A key being added or edited (the panel's field holds the name, then
/// the value); `at` is where it goes, in the source's own terms.
pub struct KeyEdit<T> {
    pub at: T,
    /// Empty while a new key is being named.
    pub key: String,
    pub secret: bool,
    /// The flag it started with (`Ctrl+s` changed it when they differ).
    pub was_secret: bool,
    pub new: bool,
    /// Names the fetch of the value it starts from.
    pub seq: u64,
    /// The real value fetched for an edit, until the panel takes it.
    pub value: Option<Result<String, String>>,
}

impl<T> KeyEdit<T> {
    /// An edit of `key`, its value on its way (fetch `seq`).
    pub fn existing(at: T, key: String, secret: bool, seq: u64) -> KeyEdit<T> {
        KeyEdit {
            at,
            key,
            secret,
            was_secret: secret,
            new: false,
            seq,
            value: None,
        }
    }

    /// A new key, not named yet.
    pub fn fresh(at: T, seq: u64) -> KeyEdit<T> {
        KeyEdit {
            at,
            key: String::new(),
            secret: false,
            was_secret: false,
            new: true,
            seq,
            value: None,
        }
    }

    /// The new key's name, typed: checked, kept. Err: why not.
    pub fn name(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if !valid_key(name) {
            return Err("a key is letters, digits and _, not starting with a digit".into());
        }
        self.key = name.to_string();
        Ok(())
    }
}

/// The fetched value an edit starts from, once (the panel puts it in its
/// field); an error ends the edit.
pub fn take_value<T>(edit: &mut Option<KeyEdit<T>>) -> Option<Result<String, String>> {
    let r = edit.as_mut()?.value.take()?;
    if r.is_err() {
        *edit = None;
    }
    Some(r)
}

/// What the panel asks of a source whose keys it edits (Kludge's
/// profiles, Issei's projects).
pub trait KeyEditor {
    /// The search field's hint while the new key is named (`naming`) or
    /// its value typed; None: nothing is being edited.
    fn edit_hint(&self, naming: bool) -> Option<String>;
    /// Whether the value being typed is a secret (a password field until
    /// `Ctrl+e`); None: nothing is being edited.
    fn edit_secret(&self) -> Option<bool>;
    /// Whether that is fixed (Artifactory's login: the password is always
    /// secret, the user ID never), so `Ctrl+s` is neither offered nor
    /// acted on.
    fn secret_fixed(&self) -> bool {
        false
    }
    /// What Enter in the value field does, for the footer.
    fn save_words(&self) -> &'static str {
        "Enter save"
    }
    /// The search field's text before the value took it: kept by an edit
    /// that wants it back after (HTTP's link, 3.24.0); dropped by others.
    fn keep_query(&mut self, _typed: String) {}
    /// That text, once, when the edit ends (saved or cancelled).
    fn take_query_back(&mut self) -> Option<String> {
        None
    }
    /// The fetched value an edit starts from, once; an error ends it.
    fn take_edit_value(&mut self) -> Option<Result<String, String>>;
    /// The new key's name, typed. Err: why it is refused.
    fn name_edit(&mut self, name: &str) -> Result<(), String>;
    fn toggle_edit_secret(&mut self);
    fn cancel_edit(&mut self);
    /// Enter in the value field: save it (on stdin). The footer line.
    fn save_edit(&mut self, value: &str, wake: &Waker) -> Option<String>;
    /// `Ctrl+n` at `path` with `row` highlighted: a new key where the
    /// level (or the row) is. False when it is not a level of keys.
    fn begin_new(&mut self, path: &[usize], row: Option<u64>) -> bool;
    /// `Ctrl+e` in a level of keys: reveal its scope, or mask it again.
    /// The footer line; None outside a level of keys.
    fn toggle_env_reveal(&mut self, path: &[usize], wake: &Waker) -> Option<String>;
    /// `Ctrl+Backspace` on a key: a second press deletes it. The footer
    /// line; None when the row is not a key.
    fn delete_key(&mut self, id: u64, wake: &Waker) -> Option<String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(part: &str, key: &str, value: &str, secret: bool, masked: bool) -> EnvEntry {
        EnvEntry {
            part: part.into(),
            key: key.into(),
            value: value.into(),
            secret,
            masked,
            placeholder: false,
            hide: secret || masked,
        }
    }

    #[test]
    fn a_scope_is_masked_until_revealed_and_masked_again_after() {
        let mut e = Envs::default();
        e.put(
            "shop".into(),
            false,
            vec![
                entry("local/api", "PORT", "4517", false, false),
                entry("local/api", "TOKEN", "********", true, true),
            ],
        );
        assert_eq!(e.hint("shop", "local/api", "PORT"), "4517");
        assert_eq!(e.hint("shop", "local/api", "TOKEN"), "••••••••");
        assert_eq!(
            e.real_value("shop", "local/api", "TOKEN"),
            None,
            "never the mask"
        );
        assert_eq!(e.start_reveal("shop", "********"), None);
        assert!(e.put_revealed(
            "shop".into(),
            vec![
                entry("local/api", "PORT", "4517", false, false),
                // A revealed answer masks nothing: still hidden-marked.
                EnvEntry {
                    hide: false,
                    ..entry("local/api", "TOKEN", "fake-token-0000", true, false)
                },
            ]
        ));
        assert!(e.shows_secrets("shop"));
        assert_eq!(e.hint("shop", "local/api", "TOKEN"), "fake-token-0000");
        assert_eq!(
            e.real_value("shop", "local/api", "TOKEN").as_deref(),
            Some("fake-token-0000")
        );
        assert_eq!(e.unreveal("********").as_deref(), Some("shop"));
        assert!(!e.shows_secrets("shop"));
        assert_eq!(e.real_value("shop", "local/api", "TOKEN"), None);
        assert!(
            e.get("shop")
                .unwrap()
                .entries
                .iter()
                .all(|x| !x.value.contains("fake-"))
        );
        // A revealed answer after the reveal was undone is dropped.
        assert!(!e.put_revealed("shop".into(), Vec::new()));
    }

    #[test]
    fn a_new_key_is_named_by_the_rule_and_a_failed_fetch_ends_the_edit() {
        let mut k: KeyEdit<()> = KeyEdit::fresh((), 1);
        assert!(k.name("2BAD").is_err());
        assert!(k.name("A-B").is_err());
        k.name(" NEW_KEY ").unwrap();
        assert_eq!(k.key, "NEW_KEY");
        let mut edit = Some(KeyEdit::existing((), "K".into(), true, 2));
        assert_eq!(take_value(&mut edit), None, "nothing fetched yet");
        edit.as_mut().unwrap().value = Some(Err("gone".into()));
        assert_eq!(take_value(&mut edit), Some(Err("gone".into())));
        assert!(edit.is_none());
        let list = vec![entry("p", "K", "********", true, true)];
        assert!(
            find_value(list, "p", "K", "Issei", "the project").is_err(),
            "never the mask"
        );
    }
    /// 3.27.1: a key Kludge 8.2.0 added empty to this profile because
    /// another made it (`"placeholder": true`) reads as not set, not as an
    /// empty value; a 8.1 row without the field is a key as before.
    #[test]
    fn a_placeholder_key_says_not_set() {
        let rows = crate::sources::kludge::parse::env_entries(
            r#"[{"part":"env","key":"API_URL","value":"","secret":false,"masked":false,"placeholder":true},
                {"part":"env","key":"PORT","value":"8000","secret":false,"masked":false}]"#,
        )
        .unwrap();
        assert!(rows[0].placeholder && !rows[1].placeholder);
        let mut e = Envs::default();
        e.put("dev".into(), false, rows);
        assert_eq!(e.hint("dev", "env", "API_URL"), PLACEHOLDER);
        assert_eq!(e.hint("dev", "env", "PORT"), "8000");
    }
}
