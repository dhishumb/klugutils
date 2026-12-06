//! Manual probe for the X11 backend: plays the part of an application, so
//! the window manager's answers can be checked from a script.
//!
//!   cargo run -p tatami-x11 --example xprobe -- fullscreen <window-id> on|off|toggle
//!   cargo run -p tatami-x11 --example xprobe -- activate <window-id>
//!   cargo run -p tatami-x11 --example xprobe -- window <title> <min-width>
//!   cargo run -p tatami-x11 --example xprobe -- record <title> <file>
//!   cargo run -p tatami-x11 --example xprobe -- cursor
//!   cargo run -p tatami-x11 --example xprobe -- steal <title> <window-id>
//!
//! The first two send the EWMH client message a real app (or pager)
//! would; `window` opens a window with a minimum width in its size hints
//! (`WM_NORMAL_HINTS`) and keeps it until killed. `record` opens a window
//! that appends a line to `file` for every key and button press it gets,
//! `key|button <code> <unix ms>`, to time when input reaches an app.
//! `cursor` prints the pointer's shape as the server draws it now (XFixes)
//! and the top-level window under it (0: the bare root),
//! `cursor <w>x<h> hot <x>,<y> drawn <pixels not transparent> under <id>`.
//! `steal` opens a window, has the window manager activate `window-id`,
//! takes the keyboard back itself (`SetInputFocus`, RevertToParent, as
//! Pluck's panel does), hides, and prints where the focus is then.

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    use x11rb::connection::Connection;
    use x11rb::properties::WmSizeHints;
    use x11rb::protocol::xproto::{
        AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
        WindowClass,
    };
    use x11rb::wrapper::ConnectionExt as _;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let run = || -> Result<(), Box<dyn std::error::Error>> {
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let atom = |name: &str| -> Result<u32, Box<dyn std::error::Error>> {
            Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
        };
        if let ["record", title, file] = a.as_slice() {
            use std::io::Write;
            use x11rb::protocol::Event;
            let w = conn.generate_id()?;
            conn.create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                w,
                root,
                0,
                0,
                300,
                300,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new()
                    .background_pixel(conn.setup().roots[screen].white_pixel)
                    .event_mask(EventMask::KEY_PRESS | EventMask::BUTTON_PRESS),
            )?;
            conn.change_property8(
                PropMode::REPLACE,
                w,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                title.as_bytes(),
            )?;
            conn.change_property8(
                PropMode::REPLACE,
                w,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                b"xprobe\0XProbe\0",
            )?;
            conn.map_window(w)?;
            conn.flush()?;
            let mut out = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(file)?;
            loop {
                let (kind, code) = match conn.wait_for_event()? {
                    Event::KeyPress(e) => ("key", e.detail),
                    Event::ButtonPress(e) => ("button", e.detail),
                    _ => continue,
                };
                let ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_millis();
                writeln!(out, "{kind} {code} {ms}")?;
            }
        }
        if let ["cursor"] = a.as_slice() {
            use x11rb::protocol::xfixes::ConnectionExt as _;
            conn.xfixes_query_version(4, 0)?.reply()?;
            let c = conn.xfixes_get_cursor_image()?.reply()?;
            let under = conn.query_pointer(root)?.reply()?.child;
            let drawn = c.cursor_image.iter().filter(|p| *p >> 24 != 0).count();
            println!(
                "cursor {}x{} hot {},{} drawn {drawn} under {under}",
                c.width, c.height, c.xhot, c.yhot
            );
            return Ok(());
        }
        if let ["steal", title, other] = a.as_slice() {
            use x11rb::protocol::xproto::InputFocus;
            let pause = |ms| std::thread::sleep(std::time::Duration::from_millis(ms));
            let w = conn.generate_id()?;
            conn.create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                w,
                root,
                0,
                0,
                300,
                200,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new().background_pixel(conn.setup().roots[screen].black_pixel),
            )?;
            conn.change_property8(
                PropMode::REPLACE,
                w,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                title.as_bytes(),
            )?;
            conn.map_window(w)?;
            conn.get_input_focus()?.reply()?;
            pause(600);
            // The window manager is asked to focus another window...
            let ev = ClientMessageEvent::new(
                32,
                other.parse::<u32>()?,
                atom("_NET_ACTIVE_WINDOW")?,
                [2, 0, 0, 0, 0],
            );
            let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
            conn.send_event(false, root, mask, ev)?;
            conn.get_input_focus()?.reply()?;
            pause(400);
            // ...and this one takes the keyboard back itself, as Pluck's
            // panel does, then hides.
            conn.set_input_focus(InputFocus::PARENT, w, x11rb::CURRENT_TIME)?;
            conn.get_input_focus()?.reply()?;
            pause(200);
            conn.unmap_window(w)?;
            conn.get_input_focus()?.reply()?;
            pause(600);
            println!("focus {}", conn.get_input_focus()?.reply()?.focus);
            return Ok(());
        }
        if let ["window", title, min_w] = a.as_slice() {
            let w = conn.generate_id()?;
            let black = conn.setup().roots[screen].black_pixel;
            conn.create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                w,
                root,
                0,
                0,
                300,
                300,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new().background_pixel(black),
            )?;
            conn.change_property8(
                PropMode::REPLACE,
                w,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                title.as_bytes(),
            )?;
            conn.change_property8(
                PropMode::REPLACE,
                w,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                b"xprobe\0XProbe\0",
            )?;
            conn.change_property32(
                PropMode::REPLACE,
                w,
                atom("_NET_WM_PID")?,
                AtomEnum::CARDINAL,
                &[std::process::id()],
            )?;
            let mut hints = WmSizeHints::new();
            hints.min_size = Some((min_w.parse()?, 1));
            hints.set_normal_hints(&conn, w)?.check()?;
            conn.map_window(w)?;
            conn.flush()?;
            loop {
                conn.wait_for_event()?;
            }
        }
        let (window, kind, data) = match a.as_slice() {
            ["fullscreen", id, how] => {
                let action = match *how {
                    "off" => 0,
                    "on" => 1,
                    _ => 2,
                };
                let fs = atom("_NET_WM_STATE_FULLSCREEN")?;
                (
                    id.parse::<u32>()?,
                    atom("_NET_WM_STATE")?,
                    [action, fs, 0, 1, 0],
                )
            }
            ["activate", id] => (
                id.parse::<u32>()?,
                atom("_NET_ACTIVE_WINDOW")?,
                [1, 0, 0, 0, 0],
            ),
            _ => {
                return Err(
                    "usage: xprobe fullscreen <window-id> on|off|toggle | activate <window-id> \
                     | window <title> <min-width> | record <title> <file> | cursor \
                     | steal <title> <window-id>"
                        .into(),
                );
            }
        };
        let ev = ClientMessageEvent::new(32, window, kind, data);
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        conn.send_event(false, root, mask, ev)?;
        // A round trip, not just a flush: a server may drop what a client
        // wrote just before it hung up.
        conn.get_input_focus()?.reply()?;
        Ok(())
    };
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xprobe: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("xprobe: the tatami-x11 probe is Linux only");
}
