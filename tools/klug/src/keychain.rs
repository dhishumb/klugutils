//! The Keychain side of the one password per update
//! (docs/plans/klug-one-password.md): which items a product owns, their
//! access (the decrypt ACL's trusted requirements and the partition list),
//! a build's signature and cdhash, and the `security -i` lines that add a
//! build's `cdhash:` to an item's partition list.
//!
//! Nothing here reads an item's secret: items are found by their
//! attributes, and an item's access is read without a password. Every
//! Keychain call runs with user interaction turned off, so none can show a
//! dialog. The only write is `security -i` (Apple's tool) with the command
//! on its stdin, so the password never appears in an argument list.

use std::fmt;
use std::path::Path;

use zeroize::Zeroizing;

use crate::manifest::Tenant;
use crate::util::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A generic password (`genp`): service and account.
    Generic,
    /// An internet password (`inet`): server, account, protocol, port, path.
    Internet,
}

/// One Keychain item, by the attributes that name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    /// The service (generic) or the server (internet).
    pub service: String,
    pub account: String,
    /// Internet only: the protocol code (`htps`), port and path, so
    /// `security` matches this item and no other, and the creator.
    pub protocol: Option<String>,
    pub port: Option<i64>,
    pub path: Option<String>,
    pub creator: Option<String>,
}

impl Item {
    pub fn generic(service: &str, account: &str) -> Item {
        Item {
            kind: Kind::Generic,
            service: service.to_string(),
            account: account.to_string(),
            protocol: None,
            port: None,
            path: None,
            creator: None,
        }
    }

    /// How klug names it: `dev.dhishumb.ply db-key`, `Pluck 2`.
    pub fn name(&self) -> String {
        format!("{} {}", self.service, self.account)
    }
}

/// The items a product owns, from klug.toml: `keychain` (service, account),
/// `keychain_services` (every account of the service) and
/// `keychain_internet_creators` (every internet password with that creator).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    pub pairs: Vec<(String, String)>,
    pub services: Vec<String>,
    pub creators: Vec<String>,
}

impl Wanted {
    pub fn of(t: &Tenant) -> Wanted {
        Wanted {
            pairs: t.keychain.clone(),
            services: t.keychain_services.clone(),
            creators: t.keychain_internet_creators.clone(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty() && self.services.is_empty() && self.creators.is_empty()
    }

    /// Whether a found item is one of these and not a scratch store's.
    pub fn keeps(&self, item: &Item) -> bool {
        if is_scratch_account(&item.account) {
            return false;
        }
        match item.kind {
            Kind::Generic => {
                self.services.contains(&item.service)
                    || self
                        .pairs
                        .iter()
                        .any(|(s, a)| *s == item.service && *a == item.account)
            }
            Kind::Internet => item
                .creator
                .as_ref()
                .is_some_and(|c| self.creators.contains(c)),
        }
    }

    /// The services to look up for generic passwords, without repeats.
    pub fn generic_services(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for s in self
            .services
            .iter()
            .chain(self.pairs.iter().map(|(s, _)| s))
        {
            if !v.contains(s) {
                v.push(s.clone());
            }
        }
        v
    }
}

/// A scratch store's account: `<base>-<12 lowercase hex>` (klug-paths'
/// hashed account). Those are never granted.
pub fn is_scratch_account(account: &str) -> bool {
    match account.rsplit_once('-') {
        Some((base, tail)) => {
            !base.is_empty()
                && tail.len() == 12
                && tail
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }
        None => false,
    }
}

// ------------------------------------------------------- partition lists

/// A partition ACL's description: a hex-encoded XML plist
/// `{Partitions = (…)}`, to its list, in order.
pub fn decode_partitions(hex: &str) -> Result<Vec<String>> {
    let hex = hex.trim();
    if !hex.len().is_multiple_of(2) {
        return Err("partition list: odd hex length".to_string());
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for i in (0..hex.len()).step_by(2) {
        let b = u8::from_str_radix(&hex[i..i + 2], 16)
            .map_err(|_| "partition list: not hex".to_string())?;
        bytes.push(b);
    }
    let text = String::from_utf8(bytes).map_err(|_| "partition list: not UTF-8".to_string())?;
    parse_partitions_xml(&text)
}

fn parse_partitions_xml(text: &str) -> Result<Vec<String>> {
    let bad = |why: &str| format!("partition list: {why}");
    let key = "<key>Partitions</key>";
    let at = text.find(key).ok_or_else(|| bad("no Partitions key"))?;
    let mut rest = text[at + key.len()..].trim_start();
    if rest.starts_with("<array/>") {
        return Ok(Vec::new());
    }
    rest = rest
        .strip_prefix("<array>")
        .ok_or_else(|| bad("Partitions is not an array"))?;
    let mut list = Vec::new();
    loop {
        rest = rest.trim_start();
        if rest.starts_with("</array>") {
            return Ok(list);
        }
        if let Some(r) = rest.strip_prefix("<string/>") {
            list.push(String::new());
            rest = r;
            continue;
        }
        let r = rest
            .strip_prefix("<string>")
            .ok_or_else(|| bad("an entry is not a string"))?;
        let end = r.find("</string>").ok_or_else(|| bad("unclosed string"))?;
        list.push(xml_unescape(&r[..end]));
        rest = &r[end + "</string>".len()..];
    }
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A list to the hex-encoded XML plist macOS stores (CoreFoundation's
/// layout), the inverse of [`decode_partitions`].
pub fn encode_partitions(list: &[String]) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Partitions</key>\n",
    );
    if list.is_empty() {
        xml.push_str("\t<array/>\n");
    } else {
        xml.push_str("\t<array>\n");
        for p in list {
            xml.push_str(&format!("\t\t<string>{}</string>\n", xml_escape(p)));
        }
        xml.push_str("\t</array>\n");
    }
    xml.push_str("</dict>\n</plist>\n");
    xml.bytes().map(|b| format!("{b:02x}")).collect()
}

/// `list` with `add` appended where missing; the order and every existing
/// entry are kept.
pub fn with_partitions(list: &[String], add: &[&str]) -> Vec<String> {
    let mut v = list.to_vec();
    for a in add {
        if !v.iter().any(|p| p == a) {
            v.push(a.to_string());
        }
    }
    v
}

// ---------------------------------------------------- the security lines

/// One `security -i` command that sets a partition list. Shown (Display,
/// Debug) with the password as `<password>`; only [`SecurityLine::text`]
/// has it, for `security`'s stdin.
#[derive(Clone, PartialEq, Eq)]
pub struct SecurityLine {
    /// The command and its options, without `-k` and the keychain.
    args: Vec<String>,
    keychain: String,
}

/// `security -i`'s word syntax: double quotes, with `\` escaping `"` and `\`.
pub fn security_quote(s: &str) -> String {
    let mut q = String::with_capacity(s.len() + 2);
    q.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            q.push('\\');
        }
        q.push(c);
    }
    q.push('"');
    q
}

impl SecurityLine {
    /// `set-generic-password-partition-list` (or the internet one) for
    /// `item`, setting the whole `list`.
    pub fn partitions(item: &Item, list: &[String], keychain: &Path) -> Result<SecurityLine> {
        let mut args = vec![
            match item.kind {
                Kind::Generic => "set-generic-password-partition-list",
                Kind::Internet => "set-internet-password-partition-list",
            }
            .to_string(),
            "-s".to_string(),
            item.service.clone(),
            "-a".to_string(),
            item.account.clone(),
        ];
        if item.kind == Kind::Internet {
            if let Some(p) = &item.protocol {
                args.extend(["-r".to_string(), p.clone()]);
            }
            if let Some(p) = item.port.filter(|p| *p != 0) {
                args.extend(["-P".to_string(), p.to_string()]);
            }
            if let Some(p) = item.path.as_ref().filter(|p| !p.is_empty()) {
                args.extend(["-p".to_string(), p.clone()]);
            }
            // No `-c`: `security` fails on a creator match ("One or more
            // parameters … not valid", macOS 27), so the caller makes sure
            // these attributes name one item (Keychain::internet_alike).
        }
        Self::finish(args, list, keychain)
    }

    /// `set-key-partition-list` for the private key labelled `label`.
    pub fn key_partitions(label: &str, list: &[String], keychain: &Path) -> Result<SecurityLine> {
        let args = vec![
            "set-key-partition-list".to_string(),
            "-l".to_string(),
            label.to_string(),
            "-t".to_string(),
            "private".to_string(),
        ];
        Self::finish(args, list, keychain)
    }

    fn finish(mut args: Vec<String>, list: &[String], keychain: &Path) -> Result<SecurityLine> {
        if let Some(p) = list.iter().find(|p| p.contains(',') || p.is_empty()) {
            return Err(format!(
                "partition ID {p:?} can't be passed to security (empty or has a comma)"
            ));
        }
        args.extend(["-S".to_string(), list.join(",")]);
        let all = args
            .iter()
            .map(String::as_str)
            .chain([keychain.to_str().unwrap_or("")]);
        for a in all {
            if a.contains(['\n', '\r', '\0']) {
                return Err(format!("{a:?} has a line break; not passed to security"));
            }
        }
        let keychain = keychain
            .to_str()
            .ok_or_else(|| format!("{} is not UTF-8", keychain.display()))?
            .to_string();
        Ok(SecurityLine { args, keychain })
    }

    /// The line for `security -i`'s stdin, with the password. Never logged.
    pub fn text(&self, password: &str) -> Result<Zeroizing<String>> {
        if password.contains(['\n', '\r', '\0']) {
            return Err("the password has a line break".to_string());
        }
        let mut line = Zeroizing::new(String::new());
        for a in &self.args {
            line.push_str(&security_quote(a));
            line.push(' ');
        }
        line.push_str("-k ");
        line.push_str(&security_quote(password));
        line.push(' ');
        line.push_str(&security_quote(&self.keychain));
        line.push('\n');
        Ok(line)
    }
}

impl fmt::Display for SecurityLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for a in &self.args {
            write!(f, "{} ", security_quote(a))?;
        }
        write!(f, "-k <password> {}", security_quote(&self.keychain))
    }
}

impl fmt::Debug for SecurityLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecurityLine({self})")
    }
}

/// `text` with every occurrence of `password` replaced, for anything shown
/// from `security`'s output.
pub fn redact(text: &str, password: &str) -> String {
    if password.is_empty() {
        return text.to_string();
    }
    text.replace(password, "<password>")
}

/// What `security -i` answered, with the password taken out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ran {
    /// It exited 0.
    pub ok: bool,
    /// It said the Keychain refused the password. Read from the output
    /// before redacting: a short password can be part of any word, and
    /// redacting it first would hide the error.
    pub refused: bool,
    /// Its error lines, each redacted.
    pub errors: Vec<String>,
}

impl Ran {
    /// From `security`'s exit and raw output; nothing of `raw` is kept but
    /// its redacted error lines.
    pub fn of(ok: bool, raw: &str, password: &str) -> Ran {
        Ran {
            ok,
            refused: refused_password(raw),
            errors: security_errors(raw)
                .iter()
                .map(|l| redact(l, password))
                .collect(),
        }
    }
}

/// Runs `lines` through `security -i` (the password only on its stdin).
/// Whether each line took is for the caller to read back: `security -i`
/// keeps going after a failed command.
#[cfg(target_os = "macos")]
pub fn run_security(lines: &[SecurityLine], password: &str) -> Result<Ran> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut input = Zeroizing::new(String::new());
    for l in lines {
        input.push_str(&l.text(password)?);
    }
    let mut child = Command::new("/usr/bin/security")
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("security -i: {e}"))?;
    {
        let mut stdin = child.stdin.take().ok_or("security -i: no stdin")?;
        stdin
            .write_all(input.as_bytes())
            .map_err(|e| format!("security -i: {e}"))?;
    }
    drop(input);
    let out = child
        .wait_with_output()
        .map_err(|e| format!("security -i: {e}"))?;
    let raw = Zeroizing::new(format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    ));
    Ok(Ran::of(out.status.success(), &raw, password))
}

/// The lines of `security`'s output worth showing: its errors.
pub fn security_errors(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| l.starts_with("security:") || l.contains("returned"))
        .map(str::to_string)
        .collect()
}

/// Whether `security`'s output says the Keychain refused the password:
/// errSecAuthFailed, from `SecKeychainItemSetAccessWithPassword` (the
/// login keychain, which `security`'s own unlock lets through) or
/// `SecKeychainUnlock` (any other keychain).
pub fn refused_password(text: &str) -> bool {
    text.lines().any(|l| {
        let l = l.trim();
        l.starts_with("security:")
            && (l.contains("passphrase you entered is not correct") || l.contains("-25293"))
    })
}

/// What one password check came to: a single `security -i` write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checked {
    /// The write went through: the Keychain took the password.
    Accepted,
    /// The Keychain refused the password.
    Refused,
    /// Something else went wrong (from redacted output: no password).
    Failed(String),
}

/// Judges one check's write: `ran` is [`run_security`]'s answer for its one
/// line, `now` the list read back afterwards and `want` the list written.
/// Accepted only when `security` exited 0 with no error and the list reads
/// back as written: an unchanged rewrite has nothing else to show for it.
pub fn judge(ran: &Result<Ran>, now: Option<&[String]>, want: &[String]) -> Checked {
    let ran = match ran {
        Ok(r) => r,
        Err(e) => return Checked::Failed(e.clone()),
    };
    if ran.refused {
        return Checked::Refused;
    }
    if !ran.ok || !ran.errors.is_empty() {
        return Checked::Failed(if ran.errors.is_empty() {
            "security -i failed".to_string()
        } else {
            ran.errors.join("; ")
        });
    }
    let sorted = |l: &[String]| {
        let mut v = l.to_vec();
        v.sort();
        v
    };
    match now {
        Some(l) if sorted(l) == sorted(want) => Checked::Accepted,
        _ => Checked::Failed("the list read back is not the one written".to_string()),
    }
}

/// What klug says about a failed write: "the Keychain refused the
/// password" when it did, then `security`'s own error lines.
pub fn write_failure(ran: &Ran) -> String {
    let errors = ran.errors.join("; ");
    if ran.refused {
        format!("the Keychain refused the password: {errors}")
    } else {
        errors
    }
}

// --------------------------------------------------------------- deletes

/// What one delete came to (`klug cleanup`, `klug identity retire`).
/// Deletes run with Keychain dialogs off, so one macOS wants to ask about
/// is refused with a code instead of showing a dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Deleted {
    Done,
    /// macOS wanted to ask (a dialog, the keychain's password): nothing
    /// was shown and nothing changed.
    Refused(String),
    /// Anything else: not found, named twice, an error.
    Failed(String),
}

/// errSecInteractionNotAllowed, errSecAuthFailed, userCanceledErr: the
/// codes for "a dialog was needed".
pub const REFUSED_CODES: [i32; 3] = [-25308, -25293, -128];

/// The scratch accounts (`<base>-<12 hex>`) among `items`; nothing else is
/// ever offered for deleting.
pub fn scratch_only(items: Vec<(String, String)>) -> Vec<(String, String)> {
    items
        .into_iter()
        .filter(|(_, a)| is_scratch_account(a))
        .collect()
}

#[cfg(target_os = "macos")]
pub use sys::*;

#[cfg(not(target_os = "macos"))]
pub use stub::*;

/// Off macOS there is no Keychain: every call says so, and nothing is
/// granted (the Secret Service has no per-binary access list).
#[cfg(not(target_os = "macos"))]
mod stub {
    use std::path::{Path, PathBuf};

    use super::{Deleted, Item, Ran, SecurityLine, Wanted};
    use crate::util::Result;

    const NONE: &str = "no Keychain on this platform";

    pub fn no_dialogs() {}

    pub fn login_keychain() -> Result<PathBuf> {
        Err(NONE.to_string())
    }

    pub fn run_security(_lines: &[SecurityLine], _password: &str) -> Result<Ran> {
        Err(NONE.to_string())
    }

    pub struct Keychain(PathBuf);

    impl Keychain {
        pub fn open(_path: &Path) -> Result<Keychain> {
            Err(NONE.to_string())
        }
        pub fn path(&self) -> &Path {
            &self.0
        }
        pub fn locked(&self) -> Option<bool> {
            None
        }
        pub fn identities(&self) -> Result<Vec<(String, String)>> {
            Err(NONE.to_string())
        }
        pub fn delete_identity(&self, _sha1: &str) -> Deleted {
            Deleted::Failed(NONE.to_string())
        }
        pub fn generic_accounts(&self, _service: &str) -> Result<Vec<String>> {
            Err(NONE.to_string())
        }
        pub fn delete_scratch_item(&self, _service: &str, _account: &str) -> Deleted {
            Deleted::Failed(NONE.to_string())
        }
        pub fn find(&self, _w: &Wanted) -> Result<Vec<Found>> {
            Err(NONE.to_string())
        }
        pub fn identity_key(&self, _sha1: &str) -> Result<Option<Key>> {
            Err(NONE.to_string())
        }
        pub fn internet_alike(&self, _item: &Item) -> Result<usize> {
            Err(NONE.to_string())
        }
    }

    pub struct Found {
        pub item: Item,
    }

    impl Found {
        pub fn access(&self) -> Result<Access> {
            Err(NONE.to_string())
        }
    }

    pub struct Key {
        pub label: String,
        pub alike: usize,
        pub partitions: Option<Vec<String>>,
    }

    pub struct Access {
        pub partitions: Option<Vec<String>>,
    }

    impl Access {
        pub fn trusts(&self, _code: &Code) -> bool {
            false
        }
        pub fn requirements(&self) -> Vec<String> {
            Vec::new()
        }
    }

    pub struct Code;

    impl Code {
        pub fn open(_path: &Path) -> Result<Code> {
            Err(NONE.to_string())
        }
        pub fn check_leaf(&self, _sha1: &str) -> Result<()> {
            Err(NONE.to_string())
        }
        pub fn info(&self) -> Result<(String, String)> {
            Err(NONE.to_string())
        }
    }
}

/// The macOS calls: Security.framework and CoreFoundation, declared here
/// (no wrapper crate), as in the spike (`kc-spike/{kcacl,reader}.c`).
#[cfg(target_os = "macos")]
mod sys {
    #![allow(non_upper_case_globals)]

    use std::ffi::{CString, c_char, c_void};
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;

    use super::{
        Deleted, Item, Kind, REFUSED_CODES, Wanted, decode_partitions, is_scratch_account,
    };
    use crate::util::Result;

    type CFTypeRef = *const c_void;
    type CFIndex = isize;
    type OSStatus = i32;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CFRange {
        location: CFIndex,
        length: CFIndex,
    }

    const UTF8: u32 = 0x0800_0100;
    const NUMBER_SINT64: CFIndex = 4;
    const ERR_NOT_FOUND: OSStatus = -25300;
    // SecCSFlags (CSCommon.h).
    const CHECK_ALL_ARCHITECTURES: u32 = 1 << 0;
    const DO_NOT_VALIDATE_EXECUTABLE: u32 = 1 << 1;
    const DO_NOT_VALIDATE_RESOURCES: u32 = 1 << 2;
    const CHECK_NESTED_CODE: u32 = 1 << 3;
    const SIGNING_INFORMATION: u32 = 1 << 1;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFTypeDictionaryKeyCallBacks: u8;
        static kCFTypeDictionaryValueCallBacks: u8;
        static kCFTypeArrayCallBacks: u8;
        static kCFBooleanTrue: CFTypeRef;
        fn CFDictionaryCreateMutable(
            alloc: CFTypeRef,
            capacity: CFIndex,
            keys: *const u8,
            values: *const u8,
        ) -> CFTypeRef;
        fn CFDictionarySetValue(d: CFTypeRef, key: CFTypeRef, value: CFTypeRef);
        fn CFDictionaryGetValue(d: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
        fn CFStringCreateWithBytes(
            alloc: CFTypeRef,
            bytes: *const u8,
            len: CFIndex,
            encoding: u32,
            external: u8,
        ) -> CFTypeRef;
        fn CFStringGetLength(s: CFTypeRef) -> CFIndex;
        fn CFStringGetBytes(
            s: CFTypeRef,
            range: CFRange,
            encoding: u32,
            loss: u8,
            external: u8,
            buf: *mut u8,
            max: CFIndex,
            used: *mut CFIndex,
        ) -> CFIndex;
        fn CFDataGetBytePtr(d: CFTypeRef) -> *const u8;
        fn CFDataGetLength(d: CFTypeRef) -> CFIndex;
        fn CFNumberCreate(alloc: CFTypeRef, kind: CFIndex, value: *const c_void) -> CFTypeRef;
        fn CFNumberGetValue(n: CFTypeRef, kind: CFIndex, out: *mut c_void) -> u8;
        fn CFArrayCreate(
            alloc: CFTypeRef,
            values: *const CFTypeRef,
            n: CFIndex,
            callbacks: *const u8,
        ) -> CFTypeRef;
        fn CFArrayGetCount(a: CFTypeRef) -> CFIndex;
        fn CFArrayGetValueAtIndex(a: CFTypeRef, i: CFIndex) -> CFTypeRef;
        fn CFGetTypeID(t: CFTypeRef) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFDataGetTypeID() -> usize;
        fn CFArrayGetTypeID() -> usize;
        fn CFDictionaryGetTypeID() -> usize;
        fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
        fn CFRetain(t: CFTypeRef) -> CFTypeRef;
        fn CFRelease(t: CFTypeRef);
        fn CFURLCreateFromFileSystemRepresentation(
            alloc: CFTypeRef,
            buf: *const u8,
            len: CFIndex,
            is_dir: u8,
        ) -> CFTypeRef;
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecClass: CFTypeRef;
        static kSecClassGenericPassword: CFTypeRef;
        static kSecClassInternetPassword: CFTypeRef;
        static kSecClassIdentity: CFTypeRef;
        static kSecClassKey: CFTypeRef;
        static kSecAttrService: CFTypeRef;
        static kSecAttrServer: CFTypeRef;
        static kSecAttrProtocol: CFTypeRef;
        static kSecAttrPort: CFTypeRef;
        static kSecAttrPath: CFTypeRef;
        static kSecAttrAccount: CFTypeRef;
        static kSecAttrCreator: CFTypeRef;
        static kSecAttrLabel: CFTypeRef;
        static kSecAttrKeyClass: CFTypeRef;
        static kSecAttrKeyClassPrivate: CFTypeRef;
        static kSecValueRef: CFTypeRef;
        static kSecReturnAttributes: CFTypeRef;
        static kSecReturnRef: CFTypeRef;
        static kSecMatchLimit: CFTypeRef;
        static kSecMatchLimitAll: CFTypeRef;
        static kSecMatchItemList: CFTypeRef;
        static kSecMatchSearchList: CFTypeRef;
        static kSecACLAuthorizationAny: CFTypeRef;
        static kSecACLAuthorizationDecrypt: CFTypeRef;
        static kSecACLAuthorizationPartitionID: CFTypeRef;
        static kSecCodeInfoUnique: CFTypeRef;
        static kSecCodeInfoIdentifier: CFTypeRef;
        fn SecItemCopyMatching(query: CFTypeRef, result: *mut CFTypeRef) -> OSStatus;
        fn SecKeychainOpen(path: *const c_char, keychain: *mut CFTypeRef) -> OSStatus;
        fn SecKeychainSetUserInteractionAllowed(allowed: u8) -> OSStatus;
        fn SecKeychainGetStatus(keychain: CFTypeRef, status: *mut u32) -> OSStatus;
        fn SecKeychainItemCopyAccess(item: CFTypeRef, access: *mut CFTypeRef) -> OSStatus;
        fn SecAccessCopyACLList(access: CFTypeRef, list: *mut CFTypeRef) -> OSStatus;
        fn SecACLCopyAuthorizations(acl: CFTypeRef) -> CFTypeRef;
        fn SecACLCopyContents(
            acl: CFTypeRef,
            apps: *mut CFTypeRef,
            desc: *mut CFTypeRef,
            prompt: *mut u16,
        ) -> OSStatus;
        fn SecRequirementCreateWithString(
            text: CFTypeRef,
            flags: u32,
            req: *mut CFTypeRef,
        ) -> OSStatus;
        fn SecRequirementCopyString(req: CFTypeRef, flags: u32, text: *mut CFTypeRef) -> OSStatus;
        fn SecStaticCodeCreateWithPath(
            url: CFTypeRef,
            flags: u32,
            code: *mut CFTypeRef,
        ) -> OSStatus;
        fn SecStaticCodeCheckValidity(code: CFTypeRef, flags: u32, req: CFTypeRef) -> OSStatus;
        fn SecCodeCopySigningInformation(
            code: CFTypeRef,
            flags: u32,
            info: *mut CFTypeRef,
        ) -> OSStatus;
        fn SecIdentityCopyCertificate(id: CFTypeRef, cert: *mut CFTypeRef) -> OSStatus;
        fn SecIdentityCopyPrivateKey(id: CFTypeRef, key: *mut CFTypeRef) -> OSStatus;
        fn SecCertificateCopyData(cert: CFTypeRef) -> CFTypeRef;
        fn SecCertificateCopySubjectSummary(cert: CFTypeRef) -> CFTypeRef;
        fn SecKeychainItemDelete(item: CFTypeRef) -> OSStatus;
        fn SecCopyErrorMessageString(status: OSStatus, reserved: *mut c_void) -> CFTypeRef;
    }

    // libSystem's CommonCrypto: a certificate's SHA-1, as `security
    // find-identity` and `certificate leaf = H"…"` name it.
    unsafe extern "C" {
        fn CC_SHA1(data: *const c_void, len: u32, md: *mut u8) -> *mut u8;
    }

    /// An owned CF object, released on drop.
    pub struct Cf(CFTypeRef);

    impl Drop for Cf {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: we own one reference (a Create/Copy result or a retain).
                unsafe { CFRelease(self.0) };
            }
        }
    }

    impl Cf {
        /// A reference we don't own (from a container), retained.
        fn retain(t: CFTypeRef) -> Cf {
            if !t.is_null() {
                // SAFETY: a live CF object; the retain is released on drop.
                unsafe { CFRetain(t) };
            }
            Cf(t)
        }
    }

    fn string(s: &str) -> Cf {
        // SAFETY: valid UTF-8 bytes and their length.
        Cf(unsafe {
            CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as CFIndex, UTF8, 0)
        })
    }

    fn number(n: i64) -> Cf {
        // SAFETY: `n` is a live i64 for kCFNumberSInt64Type.
        Cf(unsafe { CFNumberCreate(std::ptr::null(), NUMBER_SINT64, (&n as *const i64).cast()) })
    }

    fn array(items: &[CFTypeRef]) -> Cf {
        // SAFETY: `items` are live CF objects; the array retains them.
        Cf(unsafe {
            CFArrayCreate(
                std::ptr::null(),
                items.as_ptr(),
                items.len() as CFIndex,
                &kCFTypeArrayCallBacks,
            )
        })
    }

    fn array_items(a: CFTypeRef) -> Vec<CFTypeRef> {
        // SAFETY: type-checked CFArray; the values live as long as it does.
        unsafe {
            if a.is_null() || CFGetTypeID(a) != CFArrayGetTypeID() {
                return Vec::new();
            }
            (0..CFArrayGetCount(a))
                .map(|i| CFArrayGetValueAtIndex(a, i))
                .collect()
        }
    }

    /// A mutable dictionary with CF retain/release callbacks.
    struct Dict(Cf, Vec<Cf>);

    impl Dict {
        fn new() -> Self {
            // SAFETY: the standard CFType callbacks.
            let d = unsafe {
                CFDictionaryCreateMutable(
                    std::ptr::null(),
                    0,
                    &kCFTypeDictionaryKeyCallBacks,
                    &kCFTypeDictionaryValueCallBacks,
                )
            };
            Dict(Cf(d), Vec::new())
        }

        fn set(&mut self, key: CFTypeRef, value: CFTypeRef) -> &mut Self {
            // SAFETY: both are live CF objects; the dictionary retains them.
            unsafe { CFDictionarySetValue(self.0.0, key, value) };
            self
        }

        fn own(&mut self, key: CFTypeRef, value: Cf) -> &mut Self {
            self.set(key, value.0);
            self.1.push(value);
            self
        }
    }

    fn get(d: CFTypeRef, key: CFTypeRef) -> CFTypeRef {
        // SAFETY: type-checked CFDictionary; the value is borrowed from it.
        unsafe {
            if d.is_null() || CFGetTypeID(d) != CFDictionaryGetTypeID() {
                return std::ptr::null();
            }
            CFDictionaryGetValue(d, key)
        }
    }

    fn to_string(s: CFTypeRef) -> Option<String> {
        // SAFETY: type-checked CFString; the buffer is sized by CFStringGetBytes' own count.
        unsafe {
            if s.is_null() || CFGetTypeID(s) != CFStringGetTypeID() {
                return None;
            }
            let range = CFRange {
                location: 0,
                length: CFStringGetLength(s),
            };
            let mut used: CFIndex = 0;
            CFStringGetBytes(s, range, UTF8, 0, 0, std::ptr::null_mut(), 0, &mut used);
            let mut buf = vec![0u8; used as usize];
            CFStringGetBytes(s, range, UTF8, 0, 0, buf.as_mut_ptr(), used, &mut used);
            String::from_utf8(buf).ok()
        }
    }

    fn to_i64(n: CFTypeRef) -> Option<i64> {
        // SAFETY: type-checked CFNumber, read into a live i64.
        unsafe {
            if n.is_null() || CFGetTypeID(n) != CFNumberGetTypeID() {
                return None;
            }
            let mut v: i64 = 0;
            (CFNumberGetValue(n, NUMBER_SINT64, (&mut v as *mut i64).cast()) != 0).then_some(v)
        }
    }

    fn to_bytes(d: CFTypeRef) -> Option<Vec<u8>> {
        // SAFETY: type-checked CFData; the bytes are copied out.
        unsafe {
            if d.is_null() || CFGetTypeID(d) != CFDataGetTypeID() {
                return None;
            }
            let p = CFDataGetBytePtr(d);
            let n = CFDataGetLength(d) as usize;
            Some(std::slice::from_raw_parts(p, n).to_vec())
        }
    }

    /// A four-character code (`ErMn`) as the CFNumber the Keychain keeps.
    fn fourcc(code: &str) -> i64 {
        code.bytes().fold(0i64, |acc, b| (acc << 8) | i64::from(b))
    }

    /// A CFNumber four-character code back to its text.
    fn fourcc_text(n: i64) -> Option<String> {
        let bytes = (n as u32).to_be_bytes();
        (n != 0 && bytes.iter().all(|b| b.is_ascii_graphic() || *b == b' '))
            .then(|| String::from_utf8_lossy(&bytes).into_owned())
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn status_text(status: OSStatus) -> String {
        // SAFETY: returns a CFString we own, or null.
        let s = Cf(unsafe { SecCopyErrorMessageString(status, std::ptr::null_mut()) });
        let text = to_string(s.0).unwrap_or_default();
        format!("{text} ({status})")
    }

    /// Turns Keychain dialogs off for this process: a call that would need
    /// one fails with errSecInteractionNotAllowed instead.
    pub fn no_dialogs() {
        // SAFETY: a plain call.
        unsafe { SecKeychainSetUserInteractionAllowed(0) };
    }

    /// The login keychain's file (`~/Library/Keychains/login.keychain-db`,
    /// from the password database's home).
    pub fn login_keychain() -> Result<PathBuf> {
        let home = klug_paths::passwd_home().ok_or("no home in the password database")?;
        Ok(home.join("Library/Keychains/login.keychain-db"))
    }

    /// A keychain file, opened by path (never the search list).
    pub struct Keychain(Cf, PathBuf);

    impl Keychain {
        pub fn open(path: &Path) -> Result<Keychain> {
            no_dialogs();
            if !path.is_file() {
                return Err(format!("no keychain at {}", path.display()));
            }
            let c = CString::new(path.as_os_str().as_encoded_bytes())
                .map_err(|_| "a NUL in the keychain path".to_string())?;
            let mut kc: CFTypeRef = std::ptr::null();
            // SAFETY: a C string; `kc` receives a reference we own.
            match unsafe { SecKeychainOpen(c.as_ptr(), &mut kc) } {
                0 => Ok(Keychain(Cf(kc), path.to_path_buf())),
                st => Err(format!("open {}: {}", path.display(), status_text(st))),
            }
        }

        pub fn path(&self) -> &Path {
            &self.1
        }

        /// Whether it is locked (SecKeychainGetStatus: no dialog, nothing
        /// read). None when macOS doesn't say. A locked keychain refuses
        /// even an item's access list.
        pub fn locked(&self) -> Option<bool> {
            const UNLOCKED: u32 = 1;
            let mut st: u32 = 0;
            // SAFETY: a SecKeychainRef and an out-parameter.
            (unsafe { SecKeychainGetStatus(self.0.0, &mut st) } == 0).then_some(st & UNLOCKED == 0)
        }

        /// Attributes and refs of every item matching `query` (no secret).
        fn query(&self, mut q: Dict) -> Result<Vec<(Cf, Cf)>> {
            no_dialogs();
            let search = array(&[self.0.0]);
            // SAFETY: the Security constants are valid CFStrings for the process.
            unsafe {
                q.own(kSecMatchSearchList, search);
                q.set(kSecReturnRef, kCFBooleanTrue);
                q.set(kSecReturnAttributes, kCFBooleanTrue);
                q.set(kSecMatchLimit, kSecMatchLimitAll);
            }
            let mut res: CFTypeRef = std::ptr::null();
            // SAFETY: a valid query; `res` receives an array we own.
            let st = unsafe { SecItemCopyMatching(q.0.0, &mut res) };
            let res = Cf(res);
            match st {
                0 => {}
                ERR_NOT_FOUND => return Ok(Vec::new()),
                st => return Err(format!("SecItemCopyMatching: {}", status_text(st))),
            }
            let mut v = Vec::new();
            for d in array_items(res.0) {
                // SAFETY: kSecValueRef is a valid key.
                let r = get(d, unsafe { kSecValueRef });
                if !r.is_null() {
                    v.push((Cf::retain(r), Cf::retain(d)));
                }
            }
            Ok(v)
        }

        /// The items `w` names, found by their attributes; scratch accounts
        /// are left out.
        pub fn find(&self, w: &Wanted) -> Result<Vec<Found>> {
            let mut found = Vec::new();
            for svc in w.generic_services() {
                let mut q = Dict::new();
                // SAFETY: the Security constants are valid CFStrings.
                unsafe {
                    q.set(kSecClass, kSecClassGenericPassword);
                    q.own(kSecAttrService, string(&svc));
                }
                for (r, attrs) in self.query(q)? {
                    // SAFETY: valid keys.
                    let (s, a) = unsafe {
                        (
                            to_string(get(attrs.0, kSecAttrService)),
                            to_string(get(attrs.0, kSecAttrAccount)),
                        )
                    };
                    let item = Item::generic(&s.unwrap_or_default(), &a.unwrap_or_default());
                    if w.keeps(&item) {
                        found.push(Found { item, r });
                    }
                }
            }
            for c in &w.creators {
                let mut q = Dict::new();
                // SAFETY: the Security constants are valid CFStrings.
                unsafe {
                    q.set(kSecClass, kSecClassInternetPassword);
                    q.own(kSecAttrCreator, number(fourcc(c)));
                }
                for (r, attrs) in self.query(q)? {
                    let a = attrs.0;
                    // SAFETY: valid keys.
                    let item = unsafe {
                        Item {
                            kind: Kind::Internet,
                            service: to_string(get(a, kSecAttrServer)).unwrap_or_default(),
                            account: to_string(get(a, kSecAttrAccount)).unwrap_or_default(),
                            protocol: to_string(get(a, kSecAttrProtocol))
                                .or_else(|| to_i64(get(a, kSecAttrProtocol)).and_then(fourcc_text)),
                            port: to_i64(get(a, kSecAttrPort)),
                            path: to_string(get(a, kSecAttrPath)),
                            creator: to_i64(get(a, kSecAttrCreator)).and_then(fourcc_text),
                        }
                    };
                    if w.keeps(&item) {
                        found.push(Found { item, r });
                    }
                }
            }
            Ok(found)
        }

        /// How many internet passwords share `item`'s server, account,
        /// protocol, port and path, whatever their creator: `security`
        /// would set every one of them, so klug writes only when it is 1.
        pub fn internet_alike(&self, item: &Item) -> Result<usize> {
            let mut q = Dict::new();
            // SAFETY: the Security constants are valid CFStrings.
            unsafe {
                q.set(kSecClass, kSecClassInternetPassword);
                q.own(kSecAttrServer, string(&item.service));
                q.own(kSecAttrAccount, string(&item.account));
            }
            let norm = |p: &Option<String>| p.clone().filter(|p| !p.is_empty());
            let mut n = 0;
            for (_, attrs) in self.query(q)? {
                let a = attrs.0;
                // SAFETY: valid keys.
                let (proto, port, path) = unsafe {
                    (
                        to_string(get(a, kSecAttrProtocol))
                            .or_else(|| to_i64(get(a, kSecAttrProtocol)).and_then(fourcc_text)),
                        to_i64(get(a, kSecAttrPort)),
                        to_string(get(a, kSecAttrPath)),
                    )
                };
                if proto == item.protocol
                    && port.unwrap_or(0) == item.port.unwrap_or(0)
                    && norm(&path) == norm(&item.path)
                {
                    n += 1;
                }
            }
            Ok(n)
        }

        /// The private key of the identity whose certificate's SHA-1 is
        /// `sha1`: its label, how many private keys share that label, and
        /// its access.
        pub fn identity_key(&self, sha1: &str) -> Result<Option<Key>> {
            let mut q = Dict::new();
            // SAFETY: the Security constants are valid CFStrings.
            unsafe { q.set(kSecClass, kSecClassIdentity) };
            for (id, _) in self.query(q)? {
                match certificate(&id) {
                    Some((_, h)) if h.eq_ignore_ascii_case(sha1) => {}
                    _ => continue,
                }
                let mut key: CFTypeRef = std::ptr::null();
                // SAFETY: a SecIdentityRef; `key` receives a reference we own.
                let st = unsafe { SecIdentityCopyPrivateKey(id.0, &mut key) };
                if st != 0 {
                    return Err(format!("SecIdentityCopyPrivateKey: {}", status_text(st)));
                }
                let key = Cf(key);
                let mut q = Dict::new();
                // SAFETY: the Security constants are valid CFStrings.
                unsafe {
                    q.set(kSecClass, kSecClassKey);
                    q.own(kSecMatchItemList, array(&[key.0]));
                }
                let label = self
                    .query(q)?
                    .first()
                    // SAFETY: a valid key.
                    .and_then(|(_, a)| to_string(get(a.0, unsafe { kSecAttrLabel })))
                    .ok_or("the identity's private key has no label")?;
                let mut q = Dict::new();
                // SAFETY: the Security constants are valid CFStrings.
                unsafe {
                    q.set(kSecClass, kSecClassKey);
                    q.set(kSecAttrKeyClass, kSecAttrKeyClassPrivate);
                    q.own(kSecAttrLabel, string(&label));
                }
                let alike = self.query(q)?.len();
                let access = access_of(key.0)?;
                return Ok(Some(Key {
                    label,
                    alike,
                    partitions: access.partitions,
                }));
            }
            Ok(None)
        }

        /// Every identity in this keychain: (its certificate's name, the
        /// certificate's SHA-1 in upper-case hex, as `security find-identity`
        /// shows it). Certificates and keys only; no password item is read.
        pub fn identities(&self) -> Result<Vec<(String, String)>> {
            let mut q = Dict::new();
            // SAFETY: the Security constants are valid CFStrings.
            unsafe { q.set(kSecClass, kSecClassIdentity) };
            let mut v = Vec::new();
            for (id, _) in self.query(q)? {
                let Some((cert, sha1)) = certificate(&id) else {
                    continue;
                };
                // SAFETY: a SecCertificateRef; the summary is ours.
                let name = to_string(Cf(unsafe { SecCertificateCopySubjectSummary(cert.0) }).0)
                    .unwrap_or_default();
                v.push((name, sha1));
            }
            Ok(v)
        }

        /// Deletes the identity whose certificate's SHA-1 is `sha1`: its
        /// private key, then its certificate. Dialogs are off: one macOS
        /// would ask about is refused instead. A user trust setting for the
        /// certificate is left (changing trust settings asks for a password
        /// in a dialog).
        pub fn delete_identity(&self, sha1: &str) -> Deleted {
            let mut q = Dict::new();
            // SAFETY: the Security constants are valid CFStrings.
            unsafe { q.set(kSecClass, kSecClassIdentity) };
            let found = match self.query(q) {
                Ok(f) => f,
                Err(e) => return Deleted::Failed(e),
            };
            let mut matching = found
                .iter()
                .filter_map(|(id, _)| certificate(id).map(|(c, h)| (id, c, h)))
                .filter(|(_, _, h)| h.eq_ignore_ascii_case(sha1));
            let (Some((id, cert, _)), None) = (matching.next(), matching.next()) else {
                return Deleted::Failed(format!(
                    "no single identity {sha1} in {}",
                    self.1.display()
                ));
            };
            let mut key: CFTypeRef = std::ptr::null();
            // SAFETY: a SecIdentityRef; `key` receives a reference we own.
            let st = unsafe { SecIdentityCopyPrivateKey(id.0, &mut key) };
            let key = Cf(key);
            if st != 0 {
                return deleted(st, "its private key");
            }
            match delete(key.0) {
                Deleted::Done => {}
                other => return other,
            }
            delete(cert.0)
        }

        /// The accounts of every generic password of `service` (attributes
        /// only).
        pub fn generic_accounts(&self, service: &str) -> Result<Vec<String>> {
            let mut q = Dict::new();
            // SAFETY: the Security constants are valid CFStrings.
            unsafe {
                q.set(kSecClass, kSecClassGenericPassword);
                q.own(kSecAttrService, string(service));
            }
            Ok(self
                .query(q)?
                .into_iter()
                // SAFETY: a valid key.
                .filter_map(|(_, a)| to_string(get(a.0, unsafe { kSecAttrAccount })))
                .collect())
        }

        /// Deletes the generic password `service`/`account`, only when the
        /// account is a scratch store's (`<base>-<12 hex>`) and names one
        /// item. Dialogs are off.
        pub fn delete_scratch_item(&self, service: &str, account: &str) -> Deleted {
            if !is_scratch_account(account) {
                return Deleted::Failed(format!(
                    "{account} is not a scratch account; never deleted"
                ));
            }
            let mut q = Dict::new();
            // SAFETY: the Security constants are valid CFStrings.
            unsafe {
                q.set(kSecClass, kSecClassGenericPassword);
                q.own(kSecAttrService, string(service));
                q.own(kSecAttrAccount, string(account));
            }
            let found = match self.query(q) {
                Ok(f) => f,
                Err(e) => return Deleted::Failed(e),
            };
            match found.as_slice() {
                [(r, _)] => delete(r.0),
                [] => Deleted::Failed("not found".to_string()),
                more => Deleted::Failed(format!("{} items match; none deleted", more.len())),
            }
        }
    }

    /// An identity's certificate and its SHA-1 (upper-case hex).
    fn certificate(id: &Cf) -> Option<(Cf, String)> {
        let mut cert: CFTypeRef = std::ptr::null();
        // SAFETY: a SecIdentityRef; `cert` receives a reference we own.
        if unsafe { SecIdentityCopyCertificate(id.0, &mut cert) } != 0 {
            return None;
        }
        let cert = Cf(cert);
        // SAFETY: a SecCertificateRef; the data is ours.
        let der = to_bytes(Cf(unsafe { SecCertificateCopyData(cert.0) }).0)?;
        let mut md = [0u8; 20];
        // SAFETY: the DER bytes and a 20-byte digest buffer.
        unsafe { CC_SHA1(der.as_ptr().cast(), der.len() as u32, md.as_mut_ptr()) };
        Some((cert, hex(&md).to_ascii_uppercase()))
    }

    /// Deletes one keychain item (dialogs off).
    fn delete(item: CFTypeRef) -> Deleted {
        no_dialogs();
        // SAFETY: a keychain item ref (password, key or certificate).
        let st = unsafe { SecKeychainItemDelete(item) };
        deleted(st, "it")
    }

    fn deleted(st: OSStatus, what: &str) -> Deleted {
        match st {
            0 => Deleted::Done,
            st if REFUSED_CODES.contains(&st) => Deleted::Refused(format!(
                "macOS wanted to ask before deleting {what}: {}",
                status_text(st)
            )),
            st => Deleted::Failed(status_text(st)),
        }
    }

    /// A product's item in a keychain.
    pub struct Found {
        pub item: Item,
        r: Cf,
    }

    impl Found {
        /// Its access: who may decrypt it, and its partition list.
        pub fn access(&self) -> Result<Access> {
            access_of(self.r.0)
        }
    }

    /// A signing identity's private key.
    pub struct Key {
        pub label: String,
        /// Private keys with this label (the write matches by label, so
        /// it is made only when this is 1).
        pub alike: usize,
        pub partitions: Option<Vec<String>>,
    }

    /// Who a decrypt ACL entry lets read the item.
    pub enum Trusted {
        /// The entry has no application list: any app.
        Any,
        /// A trusted application's designated requirement.
        Requirement(Cf, String),
        /// A trusted application whose requirement can't be read.
        Unreadable,
    }

    /// An item's access, read without a password.
    pub struct Access {
        /// The partition list; None when the item has none (no partition
        /// check, so nothing to grant).
        pub partitions: Option<Vec<String>>,
        pub decrypt: Vec<Trusted>,
    }

    impl Access {
        /// Whether `code` satisfies one of the decrypt ACL's requirements.
        pub fn trusts(&self, code: &Code) -> bool {
            self.decrypt.iter().any(|t| match t {
                Trusted::Any => true,
                Trusted::Requirement(req, _) => code.satisfies(req),
                Trusted::Unreadable => false,
            })
        }

        /// The requirements' text, for messages.
        pub fn requirements(&self) -> Vec<String> {
            self.decrypt
                .iter()
                .filter_map(|t| match t {
                    Trusted::Any => Some("any app".to_string()),
                    Trusted::Requirement(_, s) => Some(s.clone()),
                    Trusted::Unreadable => None,
                })
                .collect()
        }
    }

    type CopyRequirement = unsafe extern "C" fn(CFTypeRef, *mut CFTypeRef) -> OSStatus;

    /// `SecTrustedApplicationCopyRequirement`: exported by Security but
    /// declared only in a private header, so it is looked up at run time;
    /// a macOS without it means "can't tell", never a crash.
    fn copy_requirement() -> Option<CopyRequirement> {
        static F: OnceLock<usize> = OnceLock::new();
        let p = *F.get_or_init(|| {
            let name = c"SecTrustedApplicationCopyRequirement";
            // SAFETY: a symbol lookup in the loaded images.
            let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
            p as usize
        });
        // SAFETY: the symbol has this signature (SecTrustedApplicationPriv.h).
        (p != 0).then(|| unsafe { std::mem::transmute::<usize, CopyRequirement>(p) })
    }

    fn contains(list: CFTypeRef, value: CFTypeRef) -> bool {
        // SAFETY: CFEqual on live CF objects.
        array_items(list)
            .into_iter()
            .any(|v| unsafe { CFEqual(v, value) } != 0)
    }

    fn access_of(item: CFTypeRef) -> Result<Access> {
        no_dialogs();
        let mut access: CFTypeRef = std::ptr::null();
        // SAFETY: a keychain item ref; `access` receives a reference we own.
        let st = unsafe { SecKeychainItemCopyAccess(item, &mut access) };
        if st != 0 {
            return Err(format!("SecKeychainItemCopyAccess: {}", status_text(st)));
        }
        let access = Cf(access);
        let mut acls: CFTypeRef = std::ptr::null();
        // SAFETY: a SecAccessRef; `acls` receives an array we own.
        let st = unsafe { SecAccessCopyACLList(access.0, &mut acls) };
        if st != 0 {
            return Err(format!("SecAccessCopyACLList: {}", status_text(st)));
        }
        let acls = Cf(acls);
        let mut out = Access {
            partitions: None,
            decrypt: Vec::new(),
        };
        for acl in array_items(acls.0) {
            // SAFETY: a SecACLRef; the array is ours.
            let auths = Cf(unsafe { SecACLCopyAuthorizations(acl) });
            let (mut apps, mut desc, mut prompt): (CFTypeRef, CFTypeRef, u16) =
                (std::ptr::null(), std::ptr::null(), 0);
            // SAFETY: a SecACLRef; the outputs are ours.
            let st = unsafe { SecACLCopyContents(acl, &mut apps, &mut desc, &mut prompt) };
            let (apps, desc) = (Cf(apps), Cf(desc));
            if st != 0 {
                continue;
            }
            // SAFETY: the Security constants are valid CFStrings.
            let (partition, decrypt) = unsafe {
                (
                    contains(auths.0, kSecACLAuthorizationPartitionID),
                    contains(auths.0, kSecACLAuthorizationDecrypt)
                        || contains(auths.0, kSecACLAuthorizationAny),
                )
            };
            if partition {
                let hex = to_string(desc.0).unwrap_or_default();
                let mut list = out.partitions.take().unwrap_or_default();
                for p in decode_partitions(&hex)? {
                    if !list.contains(&p) {
                        list.push(p);
                    }
                }
                out.partitions = Some(list);
            } else if decrypt {
                if apps.0.is_null() {
                    out.decrypt.push(Trusted::Any);
                    continue;
                }
                for app in array_items(apps.0) {
                    let Some(f) = copy_requirement() else {
                        out.decrypt.push(Trusted::Unreadable);
                        continue;
                    };
                    let mut req: CFTypeRef = std::ptr::null();
                    // SAFETY: a SecTrustedApplicationRef; `req` is ours.
                    let st = unsafe { f(app, &mut req) };
                    let req = Cf(req);
                    if st != 0 || req.0.is_null() {
                        out.decrypt.push(Trusted::Unreadable);
                        continue;
                    }
                    let mut text: CFTypeRef = std::ptr::null();
                    // SAFETY: a SecRequirementRef; `text` is ours.
                    unsafe { SecRequirementCopyString(req.0, 0, &mut text) };
                    let text = to_string(Cf(text).0).unwrap_or_default();
                    out.decrypt.push(Trusted::Requirement(req, text));
                }
            }
        }
        Ok(out)
    }

    /// A signed binary or bundle on disk.
    pub struct Code(Cf);

    impl Code {
        pub fn open(path: &Path) -> Result<Code> {
            let bytes = path.as_os_str().as_encoded_bytes();
            // SAFETY: the path's bytes and length.
            let url = Cf(unsafe {
                CFURLCreateFromFileSystemRepresentation(
                    std::ptr::null(),
                    bytes.as_ptr(),
                    bytes.len() as CFIndex,
                    u8::from(path.is_dir()),
                )
            });
            let mut code: CFTypeRef = std::ptr::null();
            // SAFETY: a CFURL; `code` receives a reference we own.
            match unsafe { SecStaticCodeCreateWithPath(url.0, 0, &mut code) } {
                0 => Ok(Code(Cf(code))),
                st => Err(format!("{}: {}", path.display(), status_text(st))),
            }
        }

        /// Its signature is valid (every architecture, nested code) and its
        /// leaf certificate is the one with this SHA-1.
        pub fn check_leaf(&self, sha1: &str) -> Result<()> {
            if sha1.len() != 40 || !sha1.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(format!("{sha1:?} is not a certificate SHA-1"));
            }
            let req = requirement(&format!("certificate leaf = H\"{sha1}\""))?;
            // SAFETY: a SecStaticCodeRef and a SecRequirementRef.
            match unsafe {
                SecStaticCodeCheckValidity(
                    self.0.0,
                    CHECK_ALL_ARCHITECTURES | CHECK_NESTED_CODE,
                    req.0,
                )
            } {
                0 => Ok(()),
                st => Err(status_text(st)),
            }
        }

        /// Whether it satisfies `req` (its signature was checked already).
        pub fn satisfies(&self, req: &Cf) -> bool {
            // SAFETY: a SecStaticCodeRef and a SecRequirementRef.
            unsafe {
                SecStaticCodeCheckValidity(
                    self.0.0,
                    DO_NOT_VALIDATE_EXECUTABLE | DO_NOT_VALIDATE_RESOURCES,
                    req.0,
                ) == 0
            }
        }

        /// (identifier, cdhash in hex): the cdhash is the partition ID's
        /// (`kSecCodeInfoUnique`); for a bundle, its main executable's.
        pub fn info(&self) -> Result<(String, String)> {
            let mut info: CFTypeRef = std::ptr::null();
            // SAFETY: a SecStaticCodeRef; `info` is ours.
            let st =
                unsafe { SecCodeCopySigningInformation(self.0.0, SIGNING_INFORMATION, &mut info) };
            let info = Cf(info);
            if st != 0 {
                return Err(format!(
                    "SecCodeCopySigningInformation: {}",
                    status_text(st)
                ));
            }
            // SAFETY: valid keys.
            let (id, unique) = unsafe {
                (
                    to_string(get(info.0, kSecCodeInfoIdentifier)),
                    to_bytes(get(info.0, kSecCodeInfoUnique)),
                )
            };
            let unique = unique
                .filter(|u| !u.is_empty())
                .ok_or("no code directory hash (unsigned?)")?;
            Ok((id.unwrap_or_default(), hex(&unique)))
        }
    }

    fn requirement(text: &str) -> Result<Cf> {
        let s = string(text);
        let mut req: CFTypeRef = std::ptr::null();
        // SAFETY: a CFString; `req` is ours.
        match unsafe { SecRequirementCreateWithString(s.0, 0, &mut req) } {
            0 => Ok(Cf(req)),
            st => Err(format!("requirement {text:?}: {}", status_text(st))),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn four_character_codes() {
            assert_eq!(fourcc("ErMn"), 0x4572_4d6e);
            assert_eq!(fourcc_text(0x4572_4d6e).as_deref(), Some("ErMn"));
            assert_eq!(fourcc_text(0), None);
        }

        #[test]
        fn a_missing_keychain_is_an_error_not_a_dialog() {
            assert!(Keychain::open(Path::new("/nonexistent/x.keychain-db")).is_err());
        }

        #[test]
        fn this_binary_has_a_cdhash() {
            // The test binary is linker-signed ad hoc on Apple silicon; on
            // Intel it may be unsigned, which is an error, not a panic.
            let exe = std::env::current_exe().unwrap();
            if let Ok(code) = Code::open(&exe)
                && let Ok((_, cdhash)) = code.info()
            {
                assert_eq!(cdhash.len(), 40, "{cdhash}");
                // Not signed by any certificate.
                assert!(code.check_leaf(&"0".repeat(40)).is_err());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// The description of a real item's partition ACL, as
    /// SecACLCopyContents gave it (a scratch keychain, macOS 27, after
    /// `security set-generic-password-partition-list -S
    /// apple-tool:,cdhash:0011`).
    const REAL: &str = "3c3f786d6c2076657273696f6e3d22312e302220656e636f64696e673d225554462d38223f3e0a3c21444f435459504520706c697374205055424c494320222d2f2f4170706c652f2f44544420504c49535420312e302f2f454e222022687474703a2f2f7777772e6170706c652e636f6d2f445444732f50726f70657274794c6973742d312e302e647464223e0a3c706c6973742076657273696f6e3d22312e30223e0a3c646963743e0a093c6b65793e506172746974696f6e733c2f6b65793e0a093c61727261793e0a09093c737472696e673e6170706c652d746f6f6c3a3c2f737472696e673e0a09093c737472696e673e6364686173683a303031313c2f737472696e673e0a093c2f61727261793e0a3c2f646963743e0a3c2f706c6973743e0a";

    #[test]
    fn partition_lists_decode_encode_and_round_trip() {
        assert_eq!(
            decode_partitions(REAL).unwrap(),
            ["apple-tool:", "cdhash:0011"]
        );
        // The encoder writes what macOS writes.
        assert_eq!(encode_partitions(&s(&["apple-tool:", "cdhash:0011"])), REAL);
        for list in [
            s(&[]),
            s(&["apple-tool:", "apple:"]),
            s(&[
                "teamid:ABCDE12345",
                "cdhash:d6a0fe2c",
                "apple-tool:",
                "a&b<c>",
            ]),
        ] {
            assert_eq!(decode_partitions(&encode_partitions(&list)).unwrap(), list);
        }
        // Adding keeps the order and what is there, and adds once.
        let have = s(&["teamid:X", "apple-tool:", "cdhash:01"]);
        let more = with_partitions(&have, &["cdhash:02", "apple-tool:"]);
        assert_eq!(
            more,
            s(&["teamid:X", "apple-tool:", "cdhash:01", "cdhash:02"])
        );
        assert_eq!(with_partitions(&more, &["cdhash:02"]), more);
        assert!(decode_partitions("zz").is_err());
        assert!(decode_partitions("616").is_err());
        assert!(
            decode_partitions(
                &"<plist/>"
                    .bytes()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            )
            .is_err()
        );
    }

    #[test]
    fn scratch_accounts_are_recognised() {
        assert!(is_scratch_account("db-key-ca6e41c63238"));
        assert!(!is_scratch_account("db-key"));
        assert!(!is_scratch_account("db-key-CA6E41C63238"));
        assert!(!is_scratch_account("db-key-ca6e41c6323"));
        assert!(!is_scratch_account("-ca6e41c63238"));
        assert!(!is_scratch_account("2"));
        assert!(!is_scratch_account("995"));
        let w = Wanted {
            pairs: vec![("dev.dhishumb.ply".into(), "db-key".into())],
            services: vec!["Pluck".into()],
            creators: vec!["ErMn".into()],
        };
        assert!(w.keeps(&Item::generic("dev.dhishumb.ply", "db-key")));
        assert!(!w.keeps(&Item::generic("dev.dhishumb.ply", "db-key-ca6e41c63238")));
        assert!(!w.keeps(&Item::generic("dev.dhishumb.ply", "cookies")));
        assert!(w.keeps(&Item::generic("Pluck", "995")));
        assert!(!w.keeps(&Item::generic("Pluck", "db-key-0123456789ab")));
        let mut inet = Item::generic("example.com", "me");
        inet.kind = Kind::Internet;
        assert!(!w.keeps(&inet));
        inet.creator = Some("ErMn".into());
        assert!(w.keeps(&inet));
        assert_eq!(w.generic_services(), ["Pluck", "dev.dhishumb.ply"]);
    }

    #[test]
    fn the_password_is_only_in_the_line_for_security() {
        let pw = "pa ss\"w\\o'rd";
        let kc = Path::new("/Users/me/Library/Keychains/login.keychain-db");
        let l = SecurityLine::partitions(
            &Item::generic("dev.dhishumb.ply", "db-key"),
            &s(&["apple-tool:", "cdhash:0011"]),
            kc,
        )
        .unwrap();
        let shown = format!("{l} {l:?}");
        assert!(!shown.contains("pa ss"), "{shown}");
        assert!(shown.contains("-k <password>"), "{shown}");
        assert_eq!(
            l.to_string(),
            "\"set-generic-password-partition-list\" \"-s\" \"dev.dhishumb.ply\" \"-a\" \"db-key\" \"-S\" \"apple-tool:,cdhash:0011\" -k <password> \"/Users/me/Library/Keychains/login.keychain-db\""
        );
        let text = l.text(pw).unwrap();
        assert!(
            text.contains(r#"-k "pa ss\"w\\o'rd" "/Users/me"#),
            "{}",
            *text
        );
        assert!(text.ends_with('\n'));
        assert!(l.text("a\nb").is_err());
        assert_eq!(
            redact("security: bad pa ss\"w\\o'rd here", pw),
            "security: bad <password> here"
        );
        // Internet passwords are named exactly; key lines match by label.
        let mut inet = Item::generic("example.com", "me");
        inet.kind = Kind::Internet;
        inet.protocol = Some("htps".into());
        inet.port = Some(443);
        inet.path = Some(String::new());
        inet.creator = Some("ErMn".into());
        let l = SecurityLine::partitions(&inet, &s(&["apple-tool:"]), kc).unwrap();
        assert!(
            l.to_string().starts_with(
                "\"set-internet-password-partition-list\" \"-s\" \"example.com\" \"-a\" \"me\" \"-r\" \"htps\" \"-P\" \"443\" \"-S\""
            ),
            "{l}"
        );
        let k =
            SecurityLine::key_partitions("klugutils-codesign", &s(&["apple:", "codesign:"]), kc)
                .unwrap();
        assert!(!k.text(pw).unwrap().is_empty());
        assert!(
            k.to_string()
                .contains("\"-l\" \"klugutils-codesign\" \"-t\" \"private\"")
        );
        assert!(SecurityLine::key_partitions("x", &s(&["a,b"]), kc).is_err());
    }

    /// `security -i`'s output, macOS 27: the login keychain with a wrong
    /// password (the user's run, 2026-11-24), a scratch keychain with a
    /// wrong password, a missing item, and a success (attributes only).
    const LOGIN_REFUSED: &str = "keychain: \"/Users/me/Library/Keychains/login.keychain-db\"\nversion: 512\nclass: \"genp\"\nattributes:\n    \"acct\"<blob>=\"db-key\"\nsecurity: SecKeychainItemSetAccessWithPassword: The user name or passphrase you entered is not correct.\nset-generic-password-partition-list: returned 1\n";
    const SCRATCH_REFUSED: &str = "security: SecKeychainUnlock: The user name or passphrase you entered is not correct.\nset-key-partition-list: returned 1\n";
    const NOT_FOUND: &str = "security: SecItemCopyMatching: The specified item could not be found in the keychain.\nset-key-partition-list: returned 1\n";
    const TOOK: &str = "keychain: \"/x/Library/Keychains/t.keychain-db\"\nversion: 512\nclass: \"genp\"\nattributes:\n    \"acct\"<blob>=\"acct\"\n";

    #[test]
    fn security_errors_are_picked_out() {
        let out = "keychain: \"/x\"\nclass: \"genp\"\nsecurity: SecKeychainUnlock: The user name or passphrase you entered is not correct.\nset-generic-password-partition-list: returned 1\n";
        assert_eq!(security_errors(out).len(), 2);
        assert_eq!(security_errors(LOGIN_REFUSED).len(), 2);
        assert!(security_errors(TOOK).is_empty());
    }

    #[test]
    fn a_refused_password_is_told_from_other_failures() {
        assert!(refused_password(LOGIN_REFUSED));
        assert!(refused_password(SCRATCH_REFUSED));
        assert!(refused_password(
            "security: SecKeychainItemSetAccessWithPassword: failed (-25293)\n"
        ));
        assert!(!refused_password(NOT_FOUND));
        assert!(!refused_password(TOOK));
        // An attribute that happens to hold the words is not an error.
        assert!(!refused_password(
            "    \"desc\"<blob>=\"passphrase you entered is not correct\"\n"
        ));
        assert!(
            write_failure(&Ran::of(false, LOGIN_REFUSED, "pw")).starts_with(
                "the Keychain refused the password: security: SecKeychainItemSetAccessWithPassword"
            )
        );
        assert!(!write_failure(&Ran::of(false, NOT_FOUND, "pw")).contains("refused the password"));
        // A wrong password that is part of the error's own words (`y`,
        // `e`, `security`) is still a refusal, and still never shown.
        for pw in ["y", "e", "security", "passphrase you entered"] {
            let ran = Ran::of(false, SCRATCH_REFUSED, pw);
            assert!(ran.refused, "{pw}");
            assert!(ran.errors.iter().all(|l| !l.contains(pw)), "{pw}: {ran:?}");
            assert_eq!(judge(&Ok(ran), None, &[]), Checked::Refused, "{pw}");
        }
    }

    #[test]
    fn a_check_is_accepted_only_when_the_write_took() {
        let want = s(&["apple-tool:", "apple:", "codesign:"]);
        let ok = |t: &str| -> Result<Ran> { Ok(Ran::of(true, t, "pw")) };
        let bad = |t: &str| -> Result<Ran> { Ok(Ran::of(false, t, "pw")) };
        assert_eq!(judge(&ok(TOOK), Some(&want), &want), Checked::Accepted);
        // The order macOS reads back doesn't matter; the entries do.
        let shuffled = s(&["codesign:", "apple-tool:", "apple:"]);
        assert_eq!(judge(&ok(TOOK), Some(&shuffled), &want), Checked::Accepted);
        assert_eq!(
            judge(&bad(LOGIN_REFUSED), Some(&want), &want),
            Checked::Refused
        );
        assert_eq!(judge(&bad(SCRATCH_REFUSED), None, &want), Checked::Refused);
        assert!(matches!(
            judge(&bad(NOT_FOUND), Some(&want), &want),
            Checked::Failed(e) if e.contains("could not be found")
        ));
        // Exit 0 and no error, but the list didn't change: not a check.
        assert!(matches!(
            judge(&ok(TOOK), Some(&s(&["apple-tool:"])), &want),
            Checked::Failed(_)
        ));
        assert!(matches!(judge(&ok(TOOK), None, &want), Checked::Failed(_)));
        // A non-zero exit with nothing recognisable is a failure too.
        assert!(matches!(
            judge(&bad(""), Some(&want), &want),
            Checked::Failed(_)
        ));
        assert_eq!(
            judge(&Err("security -i: spawn".into()), None, &want),
            Checked::Failed("security -i: spawn".into())
        );
    }
}
