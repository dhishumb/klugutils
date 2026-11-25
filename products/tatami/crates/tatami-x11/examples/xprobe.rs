//! Manual probe for the X11 backend: plays the part of an application, so
//! the window manager's answers can be checked from a script.
//!
//!   cargo run -p tatami-x11 --example xprobe -- fullscreen <window-id> on|off|toggle
//!   cargo run -p tatami-x11 --example xprobe -- activate <window-id>
//!
//! Both send the EWMH client message a real app (or pager) would.

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt as _, EventMask};

    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let run = || -> Result<(), Box<dyn std::error::Error>> {
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let atom = |name: &str| -> Result<u32, Box<dyn std::error::Error>> {
            Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
        };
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
                    "usage: xprobe fullscreen <window-id> on|off|toggle | activate <window-id>"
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
