//! Fake Microsoft sign-in pages (`content.safety.signin`). The page script reports which
//! signs of Microsoft's sign-in page a document with a sign-in field shows ([`Signals`]);
//! [`fake_signin`] decides, from those and the document's host.
//!
//! A false alarm on a real sign-in is the worst outcome (the user's work runs on Entra
//! ID), so the rule is strict: at least two signals, one of them Microsoft's own sign-in
//! markup or assets (which other sites have no reason to carry), on a host that is neither
//! Microsoft's, nor an identity provider's (Okta, ADFS), nor one the user lists in
//! `content.safety.signin_hosts`. A "Sign in with Microsoft" button on a real site shows
//! Microsoft's logo next to the site's own form: one signal, no warning.

use super::within;

/// What the page script found in a document that has a sign-in field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Signals {
    /// The title is one of Microsoft's sign-in titles ("Sign in to your account").
    pub title: bool,
    /// Microsoft's sign-in markup: its field and button ids (`i0116`, `i0118`,
    /// `idSIButton9`) or field name (`loginfmt`).
    pub markup: bool,
    /// Microsoft's logo as its sign-in page shows it (the banner logo image).
    pub logo: bool,
    /// Assets from Microsoft's sign-in CDNs (`aadcdn.msftauth.net` and the like).
    pub cdn: bool,
}

impl Signals {
    /// From the page script's comma-separated names; unknown names are ignored.
    pub fn parse(s: &str) -> Signals {
        let mut out = Signals::default();
        for name in s.split(',').map(str::trim) {
            match name {
                "title" => out.title = true,
                "markup" => out.markup = true,
                "logo" => out.logo = true,
                "cdn" => out.cdn = true,
                _ => {}
            }
        }
        out
    }

    pub fn count(&self) -> usize {
        [self.title, self.markup, self.logo, self.cdn]
            .iter()
            .filter(|b| **b)
            .count()
    }

    /// In words, for the warning page.
    pub fn describe(&self) -> String {
        let mut out = Vec::new();
        if self.markup {
            out.push("Microsoft's sign-in form");
        }
        if self.cdn {
            out.push("files from Microsoft's sign-in servers");
        }
        if self.logo {
            out.push("Microsoft's logo");
        }
        if self.title {
            out.push("Microsoft's sign-in title");
        }
        out.join(", ")
    }

    /// The names, as `parse` reads them.
    pub fn names(&self) -> String {
        let mut out = Vec::new();
        for (on, name) in [
            (self.title, "title"),
            (self.markup, "markup"),
            (self.logo, "logo"),
            (self.cdn, "cdn"),
        ] {
            if on {
                out.push(name);
            }
        }
        out.join(",")
    }
}

/// Hosts Microsoft signs in on (and their subdomains where marked with a leading dot).
pub const MICROSOFT_SIGNIN_HOSTS: &[&str] = &[
    "login.microsoftonline.com",
    "login.microsoft.com",
    "login.live.com",
    "login.windows.net",
    "account.microsoft.com",
    "account.live.com",
    "sts.windows.net",
    "login.partner.microsoftonline.cn",
    "login.chinacloudapi.cn",
    "autologon.microsoftazuread-sso.com",
    ".microsoftonline.com",
    ".microsoftonline.us",
    ".microsoftonline.de",
    ".microsoftonline.cn",
    ".b2clogin.com",
    ".ciamlogin.com",
];

/// Registrable domains Microsoft runs: its own pages may show sign-in markup anywhere
/// (office.com's start page, Outlook, SharePoint, the Azure portal).
const MICROSOFT_DOMAINS: &[&str] = &[
    "microsoft.com",
    "microsoftonline.com",
    "microsoftonline.us",
    "microsoftonline.de",
    "microsoftonline.cn",
    "microsoftazuread-sso.com",
    "windows.net",
    "live.com",
    "live.net",
    "office.com",
    "office.net",
    "office365.com",
    "microsoft365.com",
    "cloud.microsoft",
    "outlook.com",
    "sharepoint.com",
    "sharepointonline.com",
    "onedrive.com",
    "onenote.com",
    "msauth.net",
    "msftauth.net",
    "msftauthimages.net",
    "msauthimages.net",
    "msidentity.com",
    "azure.com",
    "azure.net",
    "windowsazure.com",
    "b2clogin.com",
    "ciamlogin.com",
    "skype.com",
    "xbox.com",
    "bing.com",
    "msn.com",
    "visualstudio.com",
    "dynamics.com",
    "powerbi.com",
    "chinacloudapi.cn",
];

/// Identity providers whose pages may imitate Microsoft's on a customer's request (Okta
/// themes; Auth0, Ping and OneLogin likewise).
const IDENTITY_PROVIDERS: &[&str] = &[
    "okta.com",
    "oktapreview.com",
    "okta-emea.com",
    "okta-gov.com",
    "auth0.com",
    "pingidentity.com",
    "pingone.com",
    "onelogin.com",
];

/// Whether `host` (lowercase) is one of Microsoft's sign-in hosts.
pub fn microsoft_signin_host(host: &str) -> bool {
    MICROSOFT_SIGNIN_HOSTS
        .iter()
        .any(|h| match h.strip_prefix('.') {
            Some(domain) => within(host, domain),
            None => host == *h,
        })
}

/// Whether `host` is under a domain Microsoft runs.
pub fn microsoft_host(host: &str) -> bool {
    MICROSOFT_DOMAINS.iter().any(|d| within(host, d))
}

/// Whether `host` is an identity provider's, or `path` is ADFS's (`/adfs/...`, which runs
/// on the company's own host).
pub fn identity_provider(host: &str, path: &str) -> bool {
    IDENTITY_PROVIDERS.iter().any(|d| within(host, d))
        || path.to_ascii_lowercase().starts_with("/adfs/")
}

/// Whether `host` is one of the user's sign-in hosts (`content.safety.signin_hosts`:
/// domains, each with its subdomains).
pub fn user_signin_host(host: &str, signin_hosts: &[String]) -> bool {
    signin_hosts.iter().any(|d| {
        let d = d.trim().trim_start_matches("*.").trim_start_matches('.');
        !d.is_empty() && within(host, &d.to_ascii_lowercase())
    })
}

/// Whether a document on `host` at `path` showing `signals` is a fake Microsoft sign-in.
pub fn fake_signin(host: &str, path: &str, signals: &Signals, signin_hosts: &[String]) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty()
        || microsoft_signin_host(&host)
        || microsoft_host(&host)
        || identity_provider(&host, path)
        || user_signin_host(&host, signin_hosts)
    {
        return false;
    }
    signals.count() >= 2 && (signals.markup || signals.cdn)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Signals {
        Signals::parse("title,markup,logo,cdn")
    }

    #[test]
    fn real_sign_ins_are_never_flagged() {
        let none: Vec<String> = Vec::new();
        for host in [
            "login.microsoftonline.com",
            "LOGIN.MICROSOFTONLINE.COM",
            "login.microsoft.com",
            "login.live.com",
            "login.windows.net",
            "account.microsoft.com",
            "contoso.b2clogin.com",
            "contoso.ciamlogin.com",
            "login.microsoftonline.us",
            "device.login.microsoftonline.com",
            "www.office.com",
            "outlook.office.com",
            "contoso.sharepoint.com",
            "teams.microsoft.com",
            "portal.azure.com",
            "contoso.okta.com",
            "contoso.oktapreview.com",
        ] {
            assert!(!fake_signin(host, "/", &all(), &none), "{host}");
        }
        assert!(!fake_signin("sts.contoso.com", "/adfs/ls/", &all(), &none));
        assert!(!fake_signin(
            "sts.contoso.com",
            "/ADFS/oauth2/authorize",
            &all(),
            &none
        ));
        let mine = vec!["contoso.com".to_string(), "*.fabrikam.example".to_string()];
        assert!(!fake_signin("login.contoso.com", "/", &all(), &mine));
        assert!(!fake_signin("sso.fabrikam.example", "/", &all(), &mine));
        assert!(fake_signin("contoso.com.evil.example", "/", &all(), &mine));
    }

    #[test]
    fn fakes_need_two_signals_one_of_them_microsofts_markup() {
        let none: Vec<String> = Vec::new();
        let host = "secure-login.evil.example";
        assert!(fake_signin(host, "/", &all(), &none));
        assert!(fake_signin(
            host,
            "/",
            &Signals::parse("markup,title"),
            &none
        ));
        assert!(fake_signin(host, "/", &Signals::parse("cdn,logo"), &none));
        assert!(fake_signin(host, "/", &Signals::parse("cdn,markup"), &none));
        // A real site with a "Sign in with Microsoft" button and a generic title.
        assert!(!fake_signin(
            host,
            "/",
            &Signals::parse("logo,title"),
            &none
        ));
        for one in ["title", "markup", "logo", "cdn", "", "bogus,other"] {
            assert!(
                !fake_signin(host, "/", &Signals::parse(one), &none),
                "{one}"
            );
        }
        assert!(!fake_signin("", "/", &all(), &none));
        assert!(!fake_signin(
            "evil-microsoft.com.",
            "/",
            &Signals::parse("x"),
            &none
        ));
        assert!(fake_signin(
            "microsoft.com.evil.example",
            "/",
            &all(),
            &none
        ));
        assert!(fake_signin("notmicrosoft.com", "/", &all(), &none));
    }

    #[test]
    fn signal_names() {
        let s = Signals::parse(" cdn , title ");
        assert_eq!(s.names(), "title,cdn");
        assert_eq!(s.count(), 2);
        assert_eq!(Signals::parse(&s.names()), s);
        assert_eq!(
            all().describe(),
            "Microsoft's sign-in form, files from Microsoft's sign-in servers, Microsoft's logo, Microsoft's sign-in title"
        );
    }
}
