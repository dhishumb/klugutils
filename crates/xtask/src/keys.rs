//! `cargo xtask keys --pid N [--delay MS] [--front] KEYS...`: post real key events to one
//! process (macOS), for tests that drive Ermine's key path.
//!
//! Each argument is a key string in Ermine's own syntax (`<Meta-d>`, `x`, `<Return>`,
//! `<Shift-Meta-Left>`, `gg`), parsed by ermine-core, so a test names keys the way a
//! binding does. Keys go out as Quartz keyboard events through `CGEventPostToPid`: only
//! that process receives them, wherever the user is typing.
//!
//! `--front` is for keys a background app does not take: it brings the process to the front
//! first, refuses to start while it is not frontmost, and stops as soon as another app
//! becomes frontmost, so a key never lands in the user's window. Posting needs the
//! Accessibility permission for the terminal (or agent) that runs it.

use anyhow::{Context, Result, bail};
use ermine_core::keys::{Key, KeyInfo, KeySequence, Modifiers};

pub struct Options {
    pub pid: i32,
    pub delay_ms: u64,
    pub front: bool,
    pub keys: Vec<String>,
}

pub fn parse_args(args: impl Iterator<Item = String>) -> Result<Options> {
    let mut opts = Options {
        pid: 0,
        delay_ms: 150,
        front: false,
        keys: vec![],
    };
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--pid" => {
                opts.pid = args
                    .next()
                    .context("--pid needs a value")?
                    .parse()
                    .context("--pid")?
            }
            "--delay" => {
                opts.delay_ms = args
                    .next()
                    .context("--delay needs milliseconds")?
                    .parse()
                    .context("--delay")?
            }
            "--front" => opts.front = true,
            "--" => opts.keys.extend(args.by_ref()),
            _ => opts.keys.push(arg),
        }
    }
    if opts.pid <= 0 {
        bail!("usage: cargo xtask keys --pid N [--delay MS] [--front] KEYS...");
    }
    Ok(opts)
}

/// macOS virtual key code (`kVK_*`, ANSI layout) and whether Shift produces the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stroke {
    pub keycode: u16,
    pub shift: bool,
    pub cmd: bool,
    pub alt: bool,
    pub ctrl: bool,
    /// The character the key types, for the event's Unicode string.
    pub text: Option<char>,
}

/// Characters on the ANSI layout: (unshifted, shifted, kVK code).
const CHAR_KEYS: &[(char, char, u16)] = &[
    ('a', 'A', 0x00),
    ('s', 'S', 0x01),
    ('d', 'D', 0x02),
    ('f', 'F', 0x03),
    ('h', 'H', 0x04),
    ('g', 'G', 0x05),
    ('z', 'Z', 0x06),
    ('x', 'X', 0x07),
    ('c', 'C', 0x08),
    ('v', 'V', 0x09),
    ('b', 'B', 0x0B),
    ('q', 'Q', 0x0C),
    ('w', 'W', 0x0D),
    ('e', 'E', 0x0E),
    ('r', 'R', 0x0F),
    ('y', 'Y', 0x10),
    ('t', 'T', 0x11),
    ('1', '!', 0x12),
    ('2', '@', 0x13),
    ('3', '#', 0x14),
    ('4', '$', 0x15),
    ('6', '^', 0x16),
    ('5', '%', 0x17),
    ('=', '+', 0x18),
    ('9', '(', 0x19),
    ('7', '&', 0x1A),
    ('-', '_', 0x1B),
    ('8', '*', 0x1C),
    ('0', ')', 0x1D),
    (']', '}', 0x1E),
    ('o', 'O', 0x1F),
    ('u', 'U', 0x20),
    ('[', '{', 0x21),
    ('i', 'I', 0x22),
    ('p', 'P', 0x23),
    ('l', 'L', 0x25),
    ('j', 'J', 0x26),
    ('\'', '"', 0x27),
    ('k', 'K', 0x28),
    (';', ':', 0x29),
    ('\\', '|', 0x2A),
    (',', '<', 0x2B),
    ('/', '?', 0x2C),
    ('n', 'N', 0x2D),
    ('m', 'M', 0x2E),
    ('.', '>', 0x2F),
    ('`', '~', 0x32),
];

/// Named keys: (core key, kVK code, text).
const NAMED: &[(Key, u16, Option<char>)] = &[
    (Key::RETURN, 0x24, Some('\r')),
    (Key::ENTER, 0x4C, Some('\r')),
    (Key::TAB, 0x30, Some('\t')),
    (Key::SPACE, 0x31, Some(' ')),
    (Key::BACKSPACE, 0x33, Some('\u{8}')),
    (Key::ESCAPE, 0x35, Some('\u{1b}')),
    (Key::DELETE, 0x75, None),
    (Key::HOME, 0x73, None),
    (Key::END, 0x77, None),
    (Key::PAGE_UP, 0x74, None),
    (Key::PAGE_DOWN, 0x79, None),
    (Key::LEFT, 0x7B, None),
    (Key::RIGHT, 0x7C, None),
    (Key::DOWN, 0x7D, None),
    (Key::UP, 0x7E, None),
];

/// F1..F12.
const F_KEYS: [u16; 12] = [
    0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D, 0x67, 0x6F,
];

/// The keystroke for one parsed key. Meta is Cmd: Ermine's core runs with
/// `Platform::Other`, where CEF's Command flag becomes Meta.
pub fn stroke(info: &KeyInfo) -> Result<Stroke> {
    let m = info.modifiers;
    let mut s = Stroke {
        keycode: 0,
        shift: m.contains(Modifiers::SHIFT),
        cmd: m.contains(Modifiers::META),
        alt: m.contains(Modifiers::ALT),
        ctrl: m.contains(Modifiers::CTRL),
        text: None,
    };
    if let Some((_, code, text)) = NAMED.iter().find(|(k, _, _)| *k == info.key) {
        s.keycode = *code;
        s.text = *text;
        return Ok(s);
    }
    if (Key::F1.0..Key::F1.0 + 12).contains(&info.key.0) {
        s.keycode = F_KEYS[(info.key.0 - Key::F1.0) as usize];
        return Ok(s);
    }
    let Some(c) = char::from_u32(info.key.0) else {
        bail!("no key code for {info}");
    };
    // Letters are stored uppercase; Shift (an uppercase letter in the key string) says which.
    if c.is_ascii_alphabetic() {
        let lower = c.to_ascii_lowercase();
        let (_, _, code) = CHAR_KEYS.iter().find(|(u, _, _)| *u == lower).unwrap();
        s.keycode = *code;
        s.text = Some(if s.shift { c } else { lower });
        return Ok(s);
    }
    if let Some((_, _, code)) = CHAR_KEYS.iter().find(|(u, _, _)| *u == c) {
        s.keycode = *code;
        s.text = Some(c);
        return Ok(s);
    }
    if let Some((_, _, code)) = CHAR_KEYS.iter().find(|(_, sh, _)| *sh == c) {
        s.keycode = *code;
        s.shift = true;
        s.text = Some(c);
        return Ok(s);
    }
    bail!("no key code for {info} on the ANSI layout")
}

/// Every key of every argument, in order.
pub fn strokes(keys: &[String]) -> Result<Vec<(String, Stroke)>> {
    let mut out = vec![];
    for arg in keys {
        let seq = KeySequence::parse(arg).map_err(|e| anyhow::anyhow!("{arg}: {e}"))?;
        for info in seq.iter() {
            out.push((info.to_string(), stroke(info)?));
        }
    }
    Ok(out)
}

#[cfg(target_os = "macos")]
pub fn run(opts: Options) -> Result<()> {
    use objc2_core_graphics::{CGEvent, CGEventFlags};
    use std::time::Duration;

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }

    let strokes = strokes(&opts.keys)?;
    if unsafe { libc::kill(opts.pid, 0) } != 0 {
        bail!("no process {}", opts.pid);
    }
    if !unsafe { AXIsProcessTrusted() } {
        eprintln!(
            "keys: this process is not trusted for Accessibility; macOS may drop the events \
             (System Settings > Privacy & Security > Accessibility)"
        );
    }
    if opts.front {
        activate(opts.pid)?;
    }
    let delay = Duration::from_millis(opts.delay_ms);
    for (name, s) in strokes {
        if opts.front {
            let front = frontmost_pid()?;
            if front != opts.pid {
                bail!(
                    "stopped before {name}: process {front} is frontmost, not {}",
                    opts.pid
                );
            }
        }
        let mut flags = CGEventFlags::empty();
        if s.shift {
            flags |= CGEventFlags::MaskShift;
        }
        if s.cmd {
            flags |= CGEventFlags::MaskCommand;
        }
        if s.alt {
            flags |= CGEventFlags::MaskAlternate;
        }
        if s.ctrl {
            flags |= CGEventFlags::MaskControl;
        }
        for down in [true, false] {
            let event = CGEvent::new_keyboard_event(None, s.keycode, down)
                .context("CGEventCreateKeyboardEvent failed")?;
            CGEvent::set_flags(Some(&event), flags);
            if let Some(c) = s.text {
                let mut buf = [0u16; 2];
                let units = c.encode_utf16(&mut buf);
                // SAFETY: `units` is a live buffer of `units.len()` UTF-16 code units.
                unsafe {
                    CGEvent::keyboard_set_unicode_string(
                        Some(&event),
                        units.len() as _,
                        units.as_ptr(),
                    )
                };
            }
            CGEvent::post_to_pid(opts.pid, Some(&event));
            std::thread::sleep(Duration::from_millis(15));
        }
        println!("posted {name}");
        std::thread::sleep(delay);
    }
    Ok(())
}

/// Bring `pid` to the front and wait until macOS reports it frontmost.
#[cfg(target_os = "macos")]
fn activate(pid: i32) -> Result<()> {
    let script = format!(
        "tell application \"System Events\" to set frontmost of (first process whose unix id is {pid}) to true"
    );
    let status = std::process::Command::new("osascript")
        .args(["-e", &script])
        .status()
        .context("osascript")?;
    if !status.success() {
        bail!("could not bring process {pid} to the front");
    }
    for _ in 0..40 {
        if frontmost_pid()? == pid {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    bail!("process {pid} did not become frontmost")
}

/// The frontmost app's pid, from Launch Services (`lsappinfo`), which is current even in a
/// process without a run loop (NSWorkspace's answer only updates with one).
#[cfg(target_os = "macos")]
fn frontmost_pid() -> Result<i32> {
    let asn = std::process::Command::new("lsappinfo")
        .arg("front")
        .output()
        .context("lsappinfo front")?;
    let asn = String::from_utf8_lossy(&asn.stdout).trim().to_string();
    let info = std::process::Command::new("lsappinfo")
        .args(["info", &asn])
        .output()
        .context("lsappinfo info")?;
    parse_pid(&String::from_utf8_lossy(&info.stdout)).context("no frontmost pid")
}

/// The pid in `lsappinfo info` output (`    pid = 1234 token=...`).
fn parse_pid(info: &str) -> Option<i32> {
    let rest = info.split("pid = ").nth(1)?;
    rest.split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

#[cfg(not(target_os = "macos"))]
pub fn run(_opts: Options) -> Result<()> {
    bail!("keys is macOS only; on Linux use xdotool (see CLAUDE.md)")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(keys: &str) -> Stroke {
        let all = strokes(&[keys.to_string()]).unwrap();
        assert_eq!(all.len(), 1, "{keys}");
        all[0].1
    }

    #[test]
    fn letters_and_shift() {
        let x = one("x");
        assert_eq!((x.keycode, x.shift, x.text), (0x07, false, Some('x')));
        let big = one("X");
        assert_eq!((big.keycode, big.shift, big.text), (0x07, true, Some('X')));
    }

    #[test]
    fn chords() {
        let d = one("<Meta-d>");
        assert_eq!((d.keycode, d.cmd, d.shift), (0x02, true, false));
        let q = one("<Meta-?>");
        assert_eq!(
            (q.keycode, q.cmd, q.shift, q.text),
            (0x2C, true, true, Some('?'))
        );
        let comma = one("<Meta-,>");
        assert_eq!((comma.keycode, comma.cmd), (0x2B, true));
        let left = one("<Shift-Meta-Left>");
        assert_eq!((left.keycode, left.cmd, left.shift), (0x7B, true, true));
        let alt = one("<Alt-p>");
        assert_eq!((alt.keycode, alt.alt, alt.cmd), (0x23, true, false));
    }

    #[test]
    fn lsappinfo_pid() {
        let out = "\"Ermine\" ASN:0x0-0x197d97c: (in front) \n    bundleID=\"com.dhishumb.ermine\"\n    pid = 28207 token=[sess=100015 pid=28207 uid:501] type=\"Foreground\"\n";
        assert_eq!(parse_pid(out), Some(28207));
        assert_eq!(parse_pid("[ NULL ]"), None);
    }

    #[test]
    fn named_and_sequences() {
        assert_eq!(one("<Return>").keycode, 0x24);
        assert_eq!(one("<Escape>").keycode, 0x35);
        assert_eq!(one("<F1>").keycode, 0x7A);
        let seq = strokes(&["<Meta-p>x".into(), "gg".into()]).unwrap();
        let codes: Vec<u16> = seq.iter().map(|(_, s)| s.keycode).collect();
        assert_eq!(codes, [0x23, 0x07, 0x05, 0x05]);
    }
}
