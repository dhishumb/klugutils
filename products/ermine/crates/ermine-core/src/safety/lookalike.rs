//! Look-alike domains (`content.safety.lookalike`): a registrable domain that imitates
//! one of the targets, the commonly impersonated domains ([`COMMON`]) plus the ones the
//! shell adds (sites visited often, `content.retention.keep`).
//!
//! A domain is compared by its first label (`paypal` of `paypal.co.uk`), so a target is
//! imitated on any suffix, and its own label on another suffix (`google.de`,
//! `github.io`) is no look-alike. It is one when:
//!
//! - its *skeleton* equals a target's: confusable characters mapped to the letter they
//!   pass for (Cyrillic `а`, Greek `ο`, `0` for `o`, `rn` for `m`, `vv` for `w`, accents
//!   dropped; UTS #39's idea with a small table of the common cases), so `rnicrosoft`,
//!   `g00gle` and `pаypal` are `microsoft`, `google` and `paypal`;
//! - it is one edit from a target's label (a character inserted, deleted, replaced, or
//!   two neighbours swapped; `rn` for `m` and the other skeleton pairs are covered above),
//!   when both labels have six characters or more and the target is not an everyday word
//!   (`office`, `target`), which would catch too many real sites. Two changes are not one:
//!   `micros0ft-online` is neither `microsoft` nor `microsoftonline`;
//! - it mixes scripts (Latin with Cyrillic or Greek, say) in a way no real name does, with
//!   or without a target.
//!
//! The shell decides the rest: a domain visited before, or allowed, is never checked.
//! Skeletons are computed when the targets are built, not per navigation.

/// Commonly impersonated registrable domains, and whether one-edit typos of each count
/// (false for labels that are everyday words or that real sites sit one letter from).
pub const COMMON: &[(&str, bool)] = &[
    // Microsoft
    ("microsoft.com", true),
    ("microsoftonline.com", true),
    ("live.com", false),
    ("outlook.com", false),
    ("hotmail.com", true),
    ("office.com", false),
    ("office365.com", true),
    ("microsoft365.com", true),
    ("sharepoint.com", true),
    ("onedrive.com", true),
    ("onenote.com", true),
    ("windows.com", false),
    ("azure.com", false),
    ("bing.com", false),
    ("skype.com", false),
    ("xbox.com", false),
    ("msn.com", false),
    // Google
    ("google.com", true),
    ("gmail.com", false),
    ("youtube.com", true),
    ("android.com", false),
    ("blogger.com", false),
    // Apple
    ("apple.com", false),
    ("icloud.com", true),
    ("itunes.com", true),
    // Amazon
    ("amazon.com", true),
    ("amazon.co.uk", true),
    ("amazon.de", true),
    ("amazonaws.com", true),
    // Payments and banks
    ("paypal.com", true),
    ("stripe.com", false),
    ("visa.com", false),
    ("mastercard.com", true),
    ("americanexpress.com", true),
    ("chase.com", false),
    ("bankofamerica.com", true),
    ("wellsfargo.com", true),
    ("citi.com", false),
    ("citibank.com", true),
    ("capitalone.com", true),
    ("usbank.com", true),
    ("pnc.com", false),
    ("tdbank.com", true),
    ("hsbc.com", false),
    ("barclays.com", true),
    ("barclays.co.uk", true),
    ("lloydsbank.com", true),
    ("natwest.com", true),
    ("santander.com", true),
    ("scotiabank.com", true),
    ("schwab.com", false),
    ("fidelity.com", false),
    ("vanguard.com", false),
    ("discover.com", false),
    ("navyfederal.org", true),
    ("usaa.com", false),
    ("revolut.com", true),
    ("venmo.com", false),
    ("coinbase.com", true),
    ("binance.com", true),
    ("kraken.com", false),
    ("robinhood.com", false),
    ("metamask.io", true),
    ("ledger.com", false),
    ("blockchain.com", false),
    // Code and cloud
    ("github.com", true),
    ("gitlab.com", true),
    ("bitbucket.org", true),
    ("atlassian.com", true),
    ("atlassian.net", true),
    ("cloudflare.com", true),
    ("digitalocean.com", true),
    ("heroku.com", true),
    ("npmjs.com", false),
    ("docker.com", false),
    ("openai.com", true),
    ("chatgpt.com", true),
    // Identity, documents, work
    ("okta.com", false),
    ("auth0.com", false),
    ("onelogin.com", true),
    ("duosecurity.com", true),
    ("pingidentity.com", true),
    ("docusign.com", true),
    ("docusign.net", true),
    ("adobe.com", false),
    ("dropbox.com", true),
    ("box.com", false),
    ("wetransfer.com", true),
    ("zoom.us", false),
    ("slack.com", false),
    ("salesforce.com", true),
    ("servicenow.com", true),
    ("workday.com", false),
    ("myworkday.com", true),
    ("intuit.com", true),
    ("zoho.com", false),
    ("godaddy.com", true),
    // Social, mail, shopping, travel
    ("facebook.com", true),
    ("instagram.com", true),
    ("whatsapp.com", true),
    ("messenger.com", false),
    ("meta.com", false),
    ("linkedin.com", true),
    ("twitter.com", true),
    ("x.com", false),
    ("tiktok.com", true),
    ("snapchat.com", true),
    ("telegram.org", false),
    ("discord.com", false),
    ("reddit.com", true),
    ("pinterest.com", false),
    ("netflix.com", true),
    ("spotify.com", true),
    ("steampowered.com", true),
    ("steamcommunity.com", true),
    ("epicgames.com", true),
    ("roblox.com", true),
    ("yahoo.com", false),
    ("aol.com", false),
    ("protonmail.com", true),
    ("proton.me", false),
    ("ebay.com", false),
    ("walmart.com", true),
    ("target.com", false),
    ("bestbuy.com", true),
    ("aliexpress.com", true),
    ("alibaba.com", true),
    ("etsy.com", false),
    ("shopify.com", true),
    ("booking.com", false),
    ("airbnb.com", true),
    ("expedia.com", true),
    ("uber.com", false),
    ("fedex.com", false),
    ("ups.com", false),
    ("usps.com", false),
    ("dhl.com", false),
    ("irs.gov", false),
];

/// The letters a confusable character passes for (lowercase input), or None for a
/// character that stands for itself.
fn confusable(c: char) -> Option<&'static str> {
    Some(match c {
        // Digits and ASCII look-alikes.
        '0' => "o",
        '1' | '|' => "l",
        // Latin with accents, and Latin letters that pass for others.
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'ǎ' | 'ȁ' | 'ȧ' | 'ạ' | 'ả' | 'ɑ' => {
            "a"
        }
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' | 'ƈ' => "c",
        'ď' | 'đ' | 'ɗ' | 'ḍ' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' | 'ȅ' | 'ẹ' | 'ẻ' | 'ẽ' => {
            "e"
        }
        'ĝ' | 'ğ' | 'ġ' | 'ģ' | 'ɡ' | 'ǧ' => "g",
        'ĥ' | 'ħ' | 'ḥ' => "h",
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' | 'ǐ' | 'ɩ' | 'ị' | 'ỉ' => {
            "i"
        }
        'ĵ' | 'ǰ' => "j",
        'ķ' | 'ƙ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' | 'ʟ' | 'ḷ' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' | 'ŉ' | 'ɴ' | 'ṇ' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' | 'ǒ' | 'ȯ' | 'ọ' | 'ỏ' | 'ᴏ' => {
            "o"
        }
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' | 'ṣ' => "s",
        'ţ' | 'ť' | 'ŧ' | 'ț' | 'ṭ' => "t",
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' | 'ǔ' | 'ụ' | 'ủ' => {
            "u"
        }
        'ŵ' | 'ẁ' | 'ẃ' | 'ẅ' => "w",
        'ý' | 'ÿ' | 'ŷ' | 'ỳ' | 'ỵ' => "y",
        'ź' | 'ż' | 'ž' | 'ẓ' => "z",
        'æ' => "ae",
        'œ' => "oe",
        'ß' => "ss",
        // Cyrillic.
        'а' | 'ӑ' | 'ӓ' => "a",
        'в' | 'ь' => "b",
        'с' | 'ҫ' => "c",
        'ԁ' => "d",
        'е' | 'ё' | 'ҽ' | 'ӗ' => "e",
        'һ' | 'н' => "h",
        'і' | 'ї' => "i",
        'ӏ' => "l",
        'ј' => "j",
        'к' | 'ҝ' => "k",
        'м' => "m",
        'п' => "n",
        'о' | 'ӧ' | 'ө' => "o",
        'р' => "p",
        'ԛ' => "q",
        'г' => "r",
        'ѕ' => "s",
        'т' => "t",
        'ц' | 'џ' => "u",
        'ѵ' => "v",
        'ԝ' | 'ш' => "w",
        'х' | 'ҳ' => "x",
        'у' | 'ү' | 'ӯ' => "y",
        // Greek.
        'α' | 'ά' => "a",
        'β' => "b",
        'ε' | 'έ' => "e",
        'η' | 'ή' => "n",
        'ι' | 'ί' | 'ϊ' => "i",
        'κ' => "k",
        'ν' => "v",
        'ο' | 'ό' | 'σ' => "o",
        'ρ' => "p",
        'τ' => "t",
        'υ' | 'ύ' | 'μ' => "u",
        'χ' => "x",
        'γ' => "y",
        'ω' | 'ώ' => "w",
        'ς' => "c",
        // Armenian.
        'օ' => "o",
        'ս' => "u",
        'ց' => "g",
        'հ' => "h",
        'ո' => "n",
        'զ' => "q",
        // Fullwidth Latin letters and digits.
        'ａ'..='ｚ' => {
            const ABC: &str = "abcdefghijklmnopqrstuvwxyz";
            let i = c as usize - 'ａ' as usize;
            &ABC[i..=i]
        }
        '０' => "o",
        '１' => "l",
        _ => return None,
    })
}

/// The skeleton of a label: lowercase, confusables mapped, then `rn` → `m`, `vv` → `w`,
/// `cl` → `d`. Two labels with the same skeleton look the same.
pub fn skeleton(label: &str) -> String {
    let mut s = String::with_capacity(label.len());
    for c in label.chars().flat_map(char::to_lowercase) {
        match confusable(c) {
            Some(r) => s.push_str(r),
            // Zero-width characters and soft hyphens show as nothing.
            None if matches!(
                c,
                '\u{200b}'..='\u{200d}' | '\u{2060}' | '\u{feff}' | '\u{ad}'
            ) => {}
            None => s.push(c),
        }
    }
    if s.contains("rn") || s.contains("vv") || s.contains("cl") {
        s = s.replace("rn", "m").replace("vv", "w").replace("cl", "d");
    }
    s
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Script {
    Latin,
    Greek,
    Cyrillic,
    Armenian,
    Hebrew,
    Arabic,
    Han,
    Hiragana,
    Katakana,
    Hangul,
    Bopomofo,
    Thai,
    Other,
}

/// The script of a letter; None for digits, `-` and the characters every script uses.
fn script(c: char) -> Option<Script> {
    use Script::*;
    let u = c as u32;
    Some(match u {
        // Digits, `-_.`, combining marks, joiners and the Japanese length mark: no script
        // of their own.
        0x30..=0x39 | 0x2d | 0x5f | 0x2e => return None,
        0x300..=0x36f | 0x200b..=0x200d | 0x2060 | 0xfeff | 0xad | 0x30fc => return None,
        0x41..=0x5a | 0x61..=0x7a | 0xc0..=0x24f | 0x250..=0x2af | 0x1e00..=0x1eff => Latin,
        0xff21..=0xff3a | 0xff41..=0xff5a => Latin,
        0x370..=0x3ff | 0x1f00..=0x1fff => Greek,
        0x400..=0x52f | 0x1c80..=0x1c8f | 0x2de0..=0x2dff | 0xa640..=0xa69f => Cyrillic,
        0x530..=0x58f => Armenian,
        0x590..=0x5ff => Hebrew,
        0x600..=0x6ff | 0x750..=0x77f | 0x8a0..=0x8ff => Arabic,
        0x3040..=0x309f => Hiragana,
        0x30a0..=0x30ff | 0x31f0..=0x31ff | 0xff66..=0xff9f => Katakana,
        0x3100..=0x312f => Bopomofo,
        0x1100..=0x11ff | 0x3130..=0x318f | 0xac00..=0xd7af => Hangul,
        0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x2fa1f => Han,
        0xe00..=0xe7f => Thai,
        _ => Other,
    })
}

/// Whether `label` mixes scripts the way no real name does (UTS #39's "highly
/// restrictive" level): more than one script, unless it is Latin with Japanese, Chinese
/// or Korean writing.
pub fn mixed_script(label: &str) -> bool {
    use Script::*;
    let mut seen: Vec<Script> = Vec::new();
    for c in label.chars() {
        if let Some(s) = script(c)
            && !seen.contains(&s)
        {
            seen.push(s);
        }
    }
    if seen.len() < 2 {
        return false;
    }
    let allowed: [&[Script]; 3] = [
        &[Latin, Han, Hiragana, Katakana],
        &[Latin, Han, Bopomofo],
        &[Latin, Han, Hangul],
    ];
    !allowed
        .iter()
        .any(|set| seen.iter().all(|s| set.contains(s)))
}

/// `a` and `b` (different) are one edit apart: an insertion, a deletion, a substitution
/// or a swap of neighbours.
fn one_edit(a: &[char], b: &[char]) -> bool {
    let (long, short) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    match long.len() - short.len() {
        0 => {
            let Some(i) = (0..long.len()).find(|&i| long[i] != short[i]) else {
                return false;
            };
            long[i + 1..] == short[i + 1..]
                || (i + 1 < long.len()
                    && long[i] == short[i + 1]
                    && long[i + 1] == short[i]
                    && long[i + 2..] == short[i + 2..])
        }
        1 => {
            let i = (0..short.len())
                .find(|&i| long[i] != short[i])
                .unwrap_or(short.len());
            long[i + 1..] == short[i..]
        }
        _ => false,
    }
}

/// Why a domain looks like another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// Its characters pass for the target's.
    Confusable,
    /// One letter from the target.
    Typo,
    /// Its name mixes scripts.
    MixedScript,
}

impl Why {
    pub fn describe(self) -> &'static str {
        match self {
            Why::Confusable => "its letters are look-alike characters of another name",
            Why::Typo => "it is one letter away from another name",
            Why::MixedScript => "its name mixes alphabets, as no real name does",
        }
    }
}

/// A look-alike verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    /// The domain imitated, when there is one.
    pub target: Option<String>,
    pub why: Why,
}

#[derive(Clone, Debug)]
struct Target {
    domain: String,
    label: String,
    chars: Vec<char>,
    skeleton: Vec<char>,
    typos: bool,
}

/// The first label of a registrable domain and the rest.
fn split(domain: &str) -> (&str, &str) {
    domain.split_once('.').unwrap_or((domain, ""))
}

/// `domain` lowercase and in Unicode (`xn--` labels decoded).
pub fn unicode(domain: &str) -> String {
    let lower = domain.trim_end_matches('.').to_lowercase();
    if lower.split('.').any(|l| l.starts_with("xn--")) {
        url::quirks::domain_to_unicode(&lower)
    } else {
        lower
    }
}

/// The targets, skeletons computed.
#[derive(Clone, Debug, Default)]
pub struct Targets {
    targets: Vec<Target>,
}

/// Labels this short are compared by skeleton only when the skeleton has this many
/// characters, so `ibm` and `bbc` do not catch every three-letter name.
const MIN_SKELETON: usize = 3;
/// Labels this long or longer are compared for one-letter typos.
const MIN_TYPO: usize = 6;

impl Targets {
    /// The common targets ([`COMMON`]).
    pub fn common() -> Targets {
        let mut t = Targets::default();
        for (domain, typos) in COMMON {
            t.add(domain, *typos);
        }
        t
    }

    pub fn len(&self) -> usize {
        self.targets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    /// Whether `domain` is one of the targets.
    pub fn contains(&self, domain: &str) -> bool {
        let d = unicode(domain);
        self.targets.iter().any(|t| t.domain == d)
    }

    /// Add a registrable domain (ASCII or Unicode); `typos` when one-edit typos of it
    /// count. Adding one twice keeps the first.
    pub fn add(&mut self, domain: &str, typos: bool) {
        let domain = unicode(domain);
        if domain.is_empty() || self.targets.iter().any(|t| t.domain == domain) {
            return;
        }
        let (label, _) = split(&domain);
        if label.is_empty() {
            return;
        }
        let label = label.to_string();
        let skeleton = skeleton(&label).chars().collect();
        self.targets.push(Target {
            domain,
            chars: label.chars().collect(),
            label,
            skeleton,
            typos,
        });
    }

    /// Whether registrable domain `domain` looks like a target. A target itself, or a
    /// target's label on another suffix, is not a look-alike.
    pub fn check(&self, domain: &str) -> Option<Match> {
        let domain = unicode(domain);
        let (label, _) = split(&domain);
        if label.is_empty() || self.targets.iter().any(|t| t.domain == domain) {
            return None;
        }
        let skel: Vec<char> = skeleton(label).chars().collect();
        let chars: Vec<char> = label.chars().collect();
        let mut typo = None;
        for t in &self.targets {
            if t.label == label {
                return None;
            }
            if skel == t.skeleton && skel.len() >= MIN_SKELETON {
                return Some(Match {
                    target: Some(t.domain.clone()),
                    why: Why::Confusable,
                });
            }
            if typo.is_none()
                && t.typos
                && chars.len() >= MIN_TYPO
                && t.chars.len() >= MIN_TYPO
                && one_edit(&chars, &t.chars)
            {
                typo = Some(t.domain.clone());
            }
        }
        if let Some(target) = typo {
            return Some(Match {
                target: Some(target),
                why: Why::Typo,
            });
        }
        mixed_script(label).then_some(Match {
            target: None,
            why: Why::MixedScript,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(d: &str) -> Option<(Option<String>, Why)> {
        Targets::common().check(d).map(|m| (m.target, m.why))
    }

    fn target(d: &str, t: &str, why: Why) {
        assert_eq!(check(d), Some((Some(t.to_string()), why)), "{d}");
    }

    #[test]
    fn skeletons() {
        assert_eq!(skeleton("rnicrosoft"), "microsoft");
        assert_eq!(skeleton("g00gle"), "google");
        assert_eq!(skeleton("pаypal"), "paypal"); // Cyrillic а
        assert_eq!(skeleton("РАУРАL"), "paypal"); // all Cyrillic, upper case
        assert_eq!(skeleton("vvhatsapp"), "whatsapp");
        assert_eq!(skeleton("app1e"), "apple");
        assert_eq!(skeleton("dropbοx"), "dropbox"); // Greek ο
        assert_eq!(skeleton("pаypаl\u{200b}"), "paypal");
        assert_eq!(skeleton("ｇｏｏｇｌｅ"), "google");
        assert_eq!(skeleton("micrósoft"), "microsoft");
        assert_eq!(skeleton("icloud"), skeleton("icl0ud"));
        assert_eq!(skeleton("example-1"), "example-l");
    }

    #[test]
    fn confusables_are_caught() {
        target("rnicrosoft.com", "microsoft.com", Why::Confusable);
        target("g00gle.com", "google.com", Why::Confusable);
        target("pаypal.com", "paypal.com", Why::Confusable);
        target("xn--pypal-4ve.com", "paypal.com", Why::Confusable); // the same, punycode
        target("paypa1.net", "paypal.com", Why::Confusable);
        target(
            "rnicrosoftonline.com",
            "microsoftonline.com",
            Why::Confusable,
        );
        target("app1e.com", "apple.com", Why::Confusable);
    }

    #[test]
    fn typos_are_caught() {
        target("micosoft.com", "microsoft.com", Why::Typo);
        target("microsfot.com", "microsoft.com", Why::Typo);
        target("microsofft.com", "microsoft.com", Why::Typo);
        target("paypai.com", "paypal.com", Why::Typo);
        target("githuh.com", "github.com", Why::Typo);
        target("linkedln.com", "linkedin.com", Why::Typo);
        target("pay-pal.com", "paypal.com", Why::Typo);
        target("microsoft-online.com", "microsoftonline.com", Why::Typo);
        // A confusable and a typo together are two edits.
        assert_eq!(check("rnicrosofft.com"), None);
    }

    #[test]
    fn not_lookalikes() {
        // The targets themselves, and their labels on other suffixes.
        for d in [
            "microsoft.com",
            "microsoftonline.com",
            "google.de",
            "google.cm",
            "github.io",
            "amazon.co.jp",
            "paypal.me",
        ] {
            assert_eq!(check(d), None, "{d}");
        }
        // Not one edit, and no skeleton match: `micros0ft-online` is `microsoft-online`.
        assert_eq!(check("micros0ft-online.com"), None);
        // Short labels are compared by skeleton only; everyday words not for typos.
        for d in [
            "cloud.com",
            "offices.com",
            "targets.com",
            "lives.com",
            "example.com",
            "rust-lang.github.io",
            "githubusercontent.com",
            "githubstatus.com",
            "gitlab.com",
            "mozilla.org",
            "wikipedia.org",
            "news.ycombinator.com",
            "ycombinator.com",
            "bbc.co.uk",
            "duckduckgo.com",
            "rust-lang.org",
            "doc.rust-lang.org",
        ] {
            assert_eq!(check(d), None, "{d}");
        }
        // Japanese, Chinese and Korean with Latin are real names.
        assert_eq!(check("ソニー.jp"), None);
        assert_eq!(check("abc中文.com"), None);
    }

    #[test]
    fn mixed_scripts() {
        assert!(mixed_script("pаypal")); // Latin + Cyrillic
        assert!(mixed_script("gοogle")); // Latin + Greek
        assert!(!mixed_script("paypal"));
        assert!(mixed_script("раураl")); // Cyrillic but the Latin l
        assert!(!mixed_script("раураӏ")); // all Cyrillic
        assert!(!mixed_script("пример"));
        assert!(!mixed_script("ドメイン名例"));
        assert!(!mixed_script("abc日本語"));
        assert!(!mixed_script("example-123"));
        assert_eq!(
            check("exаmple.com"),
            Some((None, Why::MixedScript)),
            "Latin with a Cyrillic а, no target"
        );
        // All-Cyrillic names are fine unless they pass for a target.
        assert_eq!(check("пример.рф"), None);
        target("раураӏ.com", "paypal.com", Why::Confusable);
    }

    #[test]
    fn added_targets() {
        let mut t = Targets::default();
        t.add("ermine-test.com", true);
        t.add("Ermine-Test.com", true);
        assert_eq!(t.len(), 1);
        assert!(t.contains("ERMINE-TEST.COM"));
        assert_eq!(t.check("ermlne-test.com").map(|m| m.why), Some(Why::Typo));
        assert_eq!(t.check("ermine-test.com"), None);
        assert_eq!(t.check("ermine-test.net"), None);
        t.add("", true);
        t.add(".", true);
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn edits() {
        let c = |s: &str| s.chars().collect::<Vec<_>>();
        assert!(one_edit(&c("abcd"), &c("abed")));
        assert!(one_edit(&c("abcd"), &c("bacd")));
        assert!(one_edit(&c("abcd"), &c("abdc")));
        assert!(one_edit(&c("abcd"), &c("abc")));
        assert!(one_edit(&c("abcd"), &c("xabcd")));
        assert!(!one_edit(&c("abcd"), &c("abcd")));
        assert!(!one_edit(&c("abcd"), &c("badc")));
        assert!(!one_edit(&c("abc"), &c("bca")));
        assert!(!one_edit(&c("abcd"), &c("ab")));
    }
}
