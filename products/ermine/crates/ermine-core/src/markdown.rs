//! A small Markdown-to-HTML renderer, for the user docs at `ermine://help/<topic>` and any
//! other page that shows Markdown.
//!
//! It covers what `docs/*.md` use and nothing more: ATX headings (with GitHub's anchor
//! ids), paragraphs, `-`/`*`/`1.` lists with continuation lines and nesting, pipe tables,
//! fenced code blocks, blockquotes, and inline code, links, `**bold**`, `*emphasis*` and
//! backslash escapes. Raw HTML is escaped, never passed through. Pure: [`to_html_with`]
//! hands every link target to a callback, so a caller can rewrite `GUIDE.md#panes`.

/// Render `md` as an HTML fragment, link targets as written.
pub fn to_html(md: &str) -> String {
    to_html_with(md, &|target| target.to_string())
}

/// Render `md` as an HTML fragment; `link` maps each link target to the `href` to use.
pub fn to_html_with(md: &str, link: &dyn Fn(&str) -> String) -> String {
    let lines: Vec<&str> = md.lines().collect();
    blocks(&lines, link, 0)
}

/// HTML-escape text (also for attribute values, in either kind of quotes).
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// The scheme of `url` as a browser's URL parser reads it: leading and trailing spaces
/// and control characters dropped, tabs and newlines removed anywhere, lower case. None
/// for a relative URL or a fragment.
pub fn url_scheme(url: &str) -> Option<String> {
    let cleaned: String = url
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let (scheme, _) = cleaned.split_once(':')?;
    let mut chars = scheme.chars();
    let first = chars.next()?;
    let valid = first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    valid.then(|| scheme.to_ascii_lowercase())
}

/// A URL that runs code or carries a document when followed: `javascript:`, `vbscript:`,
/// `data:`. Pages that list stored URLs (bookmarks, history) show these as text only.
pub fn is_script_url(url: &str) -> bool {
    matches!(
        url_scheme(&decode_char_refs(url)).as_deref(),
        Some("javascript" | "vbscript" | "data")
    ) || matches!(
        url_scheme(url).as_deref(),
        Some("javascript" | "vbscript" | "data")
    )
}

/// Whether a Markdown link may point at `href`: http(s), `mailto:`, `ermine://` (and its
/// `qute://` alias), or a relative URL or fragment. Anything else (`javascript:`,
/// `data:`, `vbscript:`, `file:`, also spelled with odd case, spaces, tabs or character
/// references) renders as the link's text. Help pages are privileged `ermine://` origins.
pub fn safe_link(href: &str) -> bool {
    let ok = |u: &str| match url_scheme(u).as_deref() {
        None => true,
        Some(s) => matches!(s, "http" | "https" | "mailto" | "ermine" | "qute"),
    };
    ok(href) && ok(&decode_char_refs(href))
}

/// `&#NN;`, `&#xNN;` and the named references that can spell a scheme (`&colon;`,
/// `&Tab;`, `&NewLine;`) decoded; everything else is left as it is.
fn decode_char_refs(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let end = rest[1..].find(';').map(|i| i + 1);
        let decoded = end.and_then(|end| {
            let name = &rest[1..end];
            let c = if let Some(num) = name.strip_prefix('#') {
                match num.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => num.parse().ok(),
                }
                .and_then(char::from_u32)
            } else {
                match name.to_ascii_lowercase().as_str() {
                    "colon" => Some(':'),
                    "tab" => Some('\t'),
                    "newline" => Some('\n'),
                    _ => None,
                }
            }?;
            Some((c, end))
        });
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// GitHub's anchor for a heading's text: lower case, punctuation dropped except `-` and
/// `_`, spaces as `-`.
pub fn slug(heading: &str) -> String {
    heading
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

type Link<'a> = &'a dyn Fn(&str) -> String;

/// How deep blockquotes and inline markup (links, bold, emphasis) nest before the rest
/// renders as text: recursion is per level, so unbounded nesting overflows the stack.
const MAX_NESTING: usize = 16;

/// How far a link label, a link target or a code/bold/emphasis span may reach for its
/// closing mark. Unbounded, every unclosed opener rescans the rest of the paragraph, which
/// is quadratic; the longest span in the docs is a 1,079-character setting default.
const MAX_SPAN: usize = 4096;

/// `depth`: how many blockquotes these lines are in.
fn blocks(lines: &[&str], link: Link, depth: usize) -> String {
    if depth >= MAX_NESTING {
        return format!("<p>{}</p>\n", escape(lines.join(" ").trim()));
    }
    let mut out = String::new();
    let mut para: Vec<&str> = Vec::new();
    let flush = |para: &mut Vec<&str>, out: &mut String| {
        if !para.is_empty() {
            out.push_str("<p>");
            out.push_str(&inline(&para.join(" "), link));
            out.push_str("</p>\n");
            para.clear();
        }
    };
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim();
        if t.is_empty() {
            flush(&mut para, &mut out);
            i += 1;
            continue;
        }
        if t.starts_with("```") {
            flush(&mut para, &mut out);
            let mut code = String::new();
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with("```") {
                code.push_str(lines[i]);
                code.push('\n');
                i += 1;
            }
            i += 1;
            out.push_str("<pre><code>");
            out.push_str(&escape(&code));
            out.push_str("</code></pre>\n");
            continue;
        }
        if let Some((level, text)) = heading(t) {
            flush(&mut para, &mut out);
            let plain: String = text.chars().filter(|c| *c != '`').collect();
            out.push_str(&format!(
                "<h{level} id=\"{}\">{}</h{level}>\n",
                escape(&slug(&plain)),
                inline(text, link)
            ));
            i += 1;
            continue;
        }
        if t.starts_with('>') {
            flush(&mut para, &mut out);
            let mut quoted = Vec::new();
            while i < lines.len() && lines[i].trim().starts_with('>') {
                let q = lines[i].trim()[1..].strip_prefix(' ');
                quoted.push(q.unwrap_or(&lines[i].trim()[1..]));
                i += 1;
            }
            out.push_str("<blockquote>\n");
            out.push_str(&blocks(&quoted, link, depth + 1));
            out.push_str("</blockquote>\n");
            continue;
        }
        if t.starts_with('|') && i + 1 < lines.len() && is_separator(lines[i + 1]) {
            flush(&mut para, &mut out);
            out.push_str("<table>\n<thead><tr>");
            for cell in cells(t) {
                out.push_str(&format!("<th>{}</th>", inline(&cell, link)));
            }
            out.push_str("</tr></thead>\n<tbody>\n");
            i += 2;
            while i < lines.len() && lines[i].trim().starts_with('|') {
                out.push_str("<tr>");
                for cell in cells(lines[i]) {
                    out.push_str(&format!("<td>{}</td>", inline(&cell, link)));
                }
                out.push_str("</tr>\n");
                i += 1;
            }
            out.push_str("</tbody></table>\n");
            continue;
        }
        if list_item(line).is_some() && para.is_empty() {
            i = list(lines, i, &mut out, link);
            continue;
        }
        para.push(t);
        i += 1;
    }
    flush(&mut para, &mut out);
    out
}

fn heading(t: &str) -> Option<(usize, &str)> {
    let level = t.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&level) {
        t[level..]
            .strip_prefix(' ')
            .map(|rest| (level, rest.trim()))
    } else {
        None
    }
}

fn is_separator(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('|') && t.contains('-') && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

/// The cells of a table row; `\|` is a literal bar, also inside code.
fn cells(row: &str) -> Vec<String> {
    let row = row.trim();
    let row = row.strip_prefix('|').unwrap_or(row);
    let row = match row.strip_suffix('|') {
        Some(r) if !r.ends_with('\\') => r,
        _ => row,
    };
    let mut out = vec![String::new()];
    let mut chars = row.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                chars.next();
                out.last_mut().unwrap().push('|');
            }
            '|' => out.push(String::new()),
            _ => out.last_mut().unwrap().push(c),
        }
    }
    out.into_iter().map(|c| c.trim().to_string()).collect()
}

/// `(indent, ordered, text)` when `line` starts a list item.
fn list_item(line: &str) -> Option<(usize, bool, &str)> {
    let t = line.trim_start();
    let indent = line.len() - t.len();
    if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
        return Some((indent, false, rest));
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if digits > 0
        && let Some(rest) = t[digits..].strip_prefix(". ")
    {
        return Some((indent, true, rest));
    }
    None
}

/// The list starting at `lines[start]`; returns the index after it. Items indented deeper
/// than the first form a list nested in the item before them.
fn list(lines: &[&str], start: usize, out: &mut String, link: Link) -> usize {
    let (base, ordered, _) = list_item(lines[start]).expect("a list item");
    let tag = if ordered { "ol" } else { "ul" };
    out.push_str(&format!("<{tag}>\n"));
    let mut i = start;
    let mut open = false;
    let mut text: Vec<&str> = Vec::new();
    let flush = |text: &mut Vec<&str>, out: &mut String| {
        if !text.is_empty() {
            out.push_str(&inline(&text.join(" "), link));
            text.clear();
        }
    };
    while i < lines.len() {
        let line = lines[i];
        if line.trim().is_empty() {
            // A blank line ends the list unless the next line is one of its items.
            match lines.get(i + 1).and_then(|l| list_item(l)) {
                Some((ind, _, _)) if ind >= base => {
                    i += 1;
                    continue;
                }
                _ => break,
            }
        }
        match list_item(line) {
            Some((ind, _, rest)) if ind == base => {
                flush(&mut text, out);
                if open {
                    out.push_str("</li>\n");
                }
                out.push_str("<li>");
                open = true;
                text.push(rest.trim());
                i += 1;
            }
            Some((ind, _, _)) if ind > base => {
                flush(&mut text, out);
                out.push('\n');
                i = list(lines, i, out, link);
            }
            Some(_) => break,
            None => {
                let t = line.trim();
                if heading(t).is_some() || t.starts_with('|') || t.starts_with("```") {
                    break;
                }
                text.push(t);
                i += 1;
            }
        }
    }
    flush(&mut text, out);
    if open {
        out.push_str("</li>\n");
    }
    out.push_str(&format!("</{tag}>\n"));
    i
}

/// Inline markup: code spans, links, `**bold**`, `*emphasis*`, backslash escapes.
fn inline(s: &str, link: Link) -> String {
    inline_at(s, link, 0)
}

/// `inline` for text `depth` links/spans deep; past [`MAX_NESTING`] it is plain text.
fn inline_at(s: &str, link: Link, depth: usize) -> String {
    if depth >= MAX_NESTING {
        return escape(s);
    }
    let inline = |s: &str, link: Link| inline_at(s, link, depth + 1);
    let c: Vec<char> = s.chars().collect();
    let text = |a: usize, b: usize| -> String { c[a..b].iter().collect() };
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '\\' if i + 1 < c.len() && c[i + 1].is_ascii_punctuation() => {
                out.push_str(&escape(&c[i + 1].to_string()));
                i += 2;
            }
            '`' => {
                let n = c[i..].iter().take_while(|x| **x == '`').count();
                match find(&c, i + n, &vec!['`'; n]) {
                    Some(end) => {
                        let inner = text(i + n, end);
                        let inner = if n > 1 { inner.trim() } else { &inner };
                        out.push_str("<code>");
                        out.push_str(&escape(inner));
                        out.push_str("</code>");
                        i = end + n;
                    }
                    None => {
                        out.push_str(&"`".repeat(n));
                        i += n;
                    }
                }
            }
            '[' => match link_at(&c, i) {
                Some((label, target, next)) => {
                    let href = link(&target);
                    if safe_link(&href) {
                        out.push_str(&format!(
                            "<a href=\"{}\">{}</a>",
                            escape(&href),
                            inline(&label, link)
                        ));
                    } else {
                        out.push_str(&inline(&label, link));
                    }
                    i = next;
                }
                None => {
                    out.push('[');
                    i += 1;
                }
            },
            '*' if c.get(i + 1) == Some(&'*') => match find(&c, i + 2, &['*', '*']) {
                Some(end) if end > i + 2 => {
                    out.push_str("<strong>");
                    out.push_str(&inline(&text(i + 2, end), link));
                    out.push_str("</strong>");
                    i = end + 2;
                }
                _ => {
                    out.push_str("**");
                    i += 2;
                }
            },
            '*' if c.get(i + 1).is_some_and(|n| !n.is_whitespace()) => {
                let end = (i + 2..c.len().min(i + 2 + MAX_SPAN))
                    .find(|&j| c[j] == '*' && !c[j - 1].is_whitespace());
                match end {
                    Some(end) if c.get(end + 1) != Some(&'*') => {
                        out.push_str("<em>");
                        out.push_str(&inline(&text(i + 1, end), link));
                        out.push_str("</em>");
                        i = end + 1;
                    }
                    _ => {
                        out.push('*');
                        i += 1;
                    }
                }
            }
            ch => {
                out.push_str(&escape(&ch.to_string()));
                i += 1;
            }
        }
    }
    out
}

/// The first index at or after `from`, and at most [`MAX_SPAN`] past it, where `pat`
/// occurs in `c`.
fn find(c: &[char], from: usize, pat: &[char]) -> Option<usize> {
    let last = c.len().checked_sub(pat.len())?.min(from + MAX_SPAN);
    (from..=last).find(|&j| c[j..j + pat.len()] == *pat)
}

/// `[label](target)` with `c[i] == '['`: (label, target, the index after it).
fn link_at(c: &[char], i: usize) -> Option<(String, String, usize)> {
    let mut depth = 0;
    let mut code = false;
    let mut j = i;
    while j < c.len().min(i + MAX_SPAN) {
        match c[j] {
            '`' => code = !code,
            '[' if !code => depth += 1,
            ']' if !code => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        j += 1;
    }
    if depth != 0 || c.get(j + 1) != Some(&'(') {
        return None;
    }
    let close = (j + 2..c.len().min(j + 2 + MAX_SPAN)).find(|&k| c[k] == ')')?;
    let label = c[i + 1..j].iter().collect();
    let target: String = c[j + 2..close].iter().collect();
    Some((label, target.trim().to_string(), close + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(md: &str) -> String {
        to_html_with(md, &|t| t.replace(".md", ""))
    }

    #[test]
    fn blocks() {
        assert_eq!(
            html("# Tabs and `panes`\n\nOne\nline.\n"),
            "<h1 id=\"tabs-and-panes\">Tabs and <code>panes</code></h1>\n<p>One line.</p>\n"
        );
        assert_eq!(
            html("```toml\na = \"<b>\"\n```\n"),
            "<pre><code>a = &quot;&lt;b&gt;&quot;\n</code></pre>\n"
        );
        assert_eq!(
            html("| Key | Command |\n|---|---|\n| `a\\|b` | x |\n"),
            "<table>\n<thead><tr><th>Key</th><th>Command</th></tr></thead>\n<tbody>\n\
             <tr><td><code>a|b</code></td><td>x</td></tr>\n</tbody></table>\n"
        );
        assert_eq!(
            html("> quote\n> more"),
            "<blockquote>\n<p>quote more</p>\n</blockquote>\n"
        );
        assert_eq!(to_html("<script>"), "<p>&lt;script&gt;</p>\n");
    }

    #[test]
    fn lists() {
        assert_eq!(
            html("- one\n  more\n- two\n  - inner\n- three\n\nafter"),
            "<ul>\n<li>one more</li>\n<li>two\n<ul>\n<li>inner</li>\n</ul>\n</li>\n\
             <li>three</li>\n</ul>\n<p>after</p>\n"
        );
        assert_eq!(html("1. a\n2. b"), "<ol>\n<li>a</li>\n<li>b</li>\n</ol>\n");
        assert_eq!(
            html("- a\n\n- b\n# H"),
            "<ul>\n<li>a</li>\n<li>b</li>\n</ul>\n<h1 id=\"h\">H</h1>\n"
        );
    }

    #[test]
    fn inlines() {
        assert_eq!(
            html("[the guide](GUIDE.md#panes), **bold**, *em*, `<x>` and a < b"),
            "<p><a href=\"GUIDE#panes\">the guide</a>, <strong>bold</strong>, <em>em</em>, \
             <code>&lt;x&gt;</code> and a &lt; b</p>\n"
        );
        assert_eq!(html("`` ` ``"), "<p><code>`</code></p>\n");
        assert_eq!(html("a * b and 2*3"), "<p>a * b and 2*3</p>\n");
        assert_eq!(
            html("[`:open`](x) \\*not\\*"),
            "<p><a href=\"x\"><code>:open</code></a> *not*</p>\n"
        );
        assert_eq!(html("[no link] `open"), "<p>[no link] `open</p>\n");
    }

    #[test]
    fn link_targets_are_restricted() {
        for ok in [
            "https://example.org/",
            "http://example.org/a?b=1&c=2",
            "mailto:a@example.org",
            "ermine://help/guide#panes",
            "qute://settings",
            "GUIDE.md#panes",
            "../README.md",
            "#modes",
            "/abs/path",
            "//example.org/x",
        ] {
            assert_eq!(
                to_html(&format!("[x]({ok})")),
                format!("<p><a href=\"{}\">x</a></p>\n", escape(ok)),
                "{ok}"
            );
        }
        for bad in [
            "javascript:alert%281%29",
            "JavaScript:alert%281%29",
            " javascript:alert%281%29",
            "java\tscript:alert%281%29",
            "\u{1}javascript:alert%281%29",
            "javascript&#58;alert%281%29",
            "javascript&colon;alert%281%29",
            "&#106;avascript:alert%281%29",
            "&#x6A;avascript:alert%281%29",
            "java&Tab;script:alert%281%29",
            "data:text/html,<b>hi</b>",
            "DATA:text/html;base64,PHNjcmlwdD4=",
            "vbscript:msgbox",
            "file:///etc/passwd",
        ] {
            let html = to_html(&format!("[click **me**]({bad})"));
            assert!(!html.contains("<a"), "{bad:?}: {html}");
            assert!(!html.contains("href"), "{bad:?}: {html}");
            assert_eq!(html, "<p>click <strong>me</strong></p>\n", "{bad:?}");
        }
        // The plan's example: the target ends at the first `)`, the rest is text.
        assert_eq!(to_html("[x](javascript:alert(1))"), "<p>x)</p>\n");
        // An image is not Markdown here: `!` stays, the link is judged as any other.
        assert_eq!(to_html("![i](javascript:x)"), "<p>!i</p>\n");
        // The caller's mapping is what is checked, so a rewrite cannot smuggle one in.
        assert_eq!(
            to_html_with("[x](y)", &|_| "javascript:alert(1)".into()),
            "<p>x</p>\n"
        );
    }

    #[test]
    fn schemes() {
        assert_eq!(url_scheme("HTTPS://x").as_deref(), Some("https"));
        assert_eq!(
            url_scheme(" \tja\nva\rscript:x").as_deref(),
            Some("javascript")
        );
        assert_eq!(url_scheme("a/b:c"), None);
        assert_eq!(url_scheme("#x:y"), None);
        assert_eq!(url_scheme("1http:x"), None);
        assert!(is_script_url("javascript:alert(1)"));
        assert!(is_script_url("  Data:text/html,x"));
        assert!(is_script_url("javascript&#x3a;x"));
        assert!(!is_script_url("https://example.org/javascript:x"));
        assert!(!is_script_url("file:///tmp/a.html"));
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Tabs, panes & windows"), "tabs-panes--windows");
        assert_eq!(slug("jump_mark"), "jump_mark");
        assert_eq!(slug(":tab-select"), "tab-select");
    }

    /// Found by a size sweep after the `markdown` fuzz target: deep blockquotes overflowed
    /// the stack, and unclosed brackets, spans and link targets each rescanned the rest of
    /// the paragraph (seconds for 50 KB of `[`). Each must render in well under a second.
    #[test]
    fn hostile_nesting_and_unclosed_markup() {
        let cases = [
            "> ".repeat(100_000) + "x",
            "[".repeat(20_000) + "x",
            "[a](".repeat(10_000),
            "*a ".repeat(20_000),
            "``a`".repeat(10_000),
            "[**[*".repeat(5_000),
            "[".repeat(5_000) + &"]".repeat(5_000) + "(x)",
        ];
        for md in &cases {
            let start = std::time::Instant::now();
            let html = to_html(md);
            let took = start.elapsed();
            assert!(
                took < std::time::Duration::from_millis(500),
                "{:?}...: {took:?}",
                &md[..20]
            );
            assert!(!html.contains("<script"));
        }
        // Nesting up to the limit still renders as markup, deeper levels as text.
        let deep = to_html(&("> ".repeat(3) + "q"));
        assert_eq!(deep.matches("<blockquote>").count(), 3);
        let html = to_html(&("> ".repeat(MAX_NESTING + 5) + "q"));
        assert_eq!(html.matches("<blockquote>").count(), MAX_NESTING);
        assert!(html.contains("&gt; &gt; q"), "{html}");
    }

    /// Every doc the browser bundles renders without leaving Markdown markers behind in
    /// headings or tables (a sign the subset above misses something they use).
    #[test]
    fn bundled_docs_render() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
        for name in [
            "GUIDE.md",
            "CHEATSHEET.md",
            "CONFIG.md",
            "QUTEBROWSER.md",
            "TROUBLESHOOTING.md",
            "SSO.md",
        ] {
            let Ok(src) = std::fs::read_to_string(root.join(name)) else {
                panic!("docs/{name} missing");
            };
            let html = to_html(&src);
            for bad in ["<p>|", "<p>#", "<p>```", "<p>- "] {
                assert!(!html.contains(bad), "{name}: {bad:?} left in the output");
            }
        }
    }
}
