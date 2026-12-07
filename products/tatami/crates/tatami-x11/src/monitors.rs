//! Monitors, from RandR 1.5 `GetMonitors` (which also covers the
//! `xrandr --setmonitor` splits used to test two monitors in one nested
//! server). Without RandR the whole screen is one monitor.

use tatami_core::MonitorInfo;
use tatami_protocol::Rect;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, Window};
use x11rb::rust_connection::RustConnection;

use crate::wm::XResult;

fn edid(conn: &RustConnection, output: u32) -> Option<Vec<u8>> {
    let atom = conn.intern_atom(true, b"EDID").ok()?.reply().ok()?.atom;
    if atom == x11rb::NONE {
        return None;
    }
    let r = conn
        .randr_get_output_property(output, atom, AtomEnum::ANY, 0, 64, false, false)
        .ok()?
        .reply()
        .ok()?;
    Some(r.data)
}

/// Manufacturer, product code and serial number (EDID bytes 8 to 17) as
/// an id. `None` for a block too short to hold them or with all of them
/// zero. Two identical panels without serials share an id; the core's
/// `distinct_screens` tells those apart by position.
fn edid_id(edid: &[u8]) -> Option<String> {
    let id = edid.get(8..18)?;
    if id.iter().all(|&b| b == 0) {
        return None;
    }
    Some(id.iter().fold(String::from("edid-"), |mut s, b| {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
        s
    }))
}

/// A laptop's own panel, by the kernel's connector name: embedded
/// DisplayPort, LVDS, or MIPI DSI (`eDP-1`, `LVDS1`, `DSI-1`). RandR names
/// a monitor after its output.
fn is_builtin_name(name: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|p| name.starts_with(p))
}

pub(crate) fn query(conn: &RustConnection, root: Window) -> XResult<Vec<MonitorInfo>> {
    let mut out = Vec::new();
    if let Ok(reply) = conn.randr_get_monitors(root, true)?.reply() {
        for m in reply.monitors {
            if m.width == 0 || m.height == 0 {
                continue;
            }
            let name = conn
                .get_atom_name(m.name)?
                .reply()
                .map(|r| String::from_utf8_lossy(&r.name).into_owned())
                .unwrap_or_default();
            let frame = Rect::new(
                f64::from(m.x),
                f64::from(m.y),
                f64::from(m.width),
                f64::from(m.height),
            );
            // The identity that survives a reboot and a different port:
            // what the panel says about itself. A monitor without an
            // EDID (a nested server, `--setmonitor`) is known by name.
            let uuid = m
                .outputs
                .first()
                .and_then(|&o| edid(conn, o))
                .as_deref()
                .and_then(edid_id)
                .unwrap_or_else(|| name.clone());
            out.push(MonitorInfo {
                uuid,
                builtin: is_builtin_name(&name),
                name,
                frame,
                visible: frame,
                is_main: m.primary,
            });
        }
    }
    if out.is_empty() {
        let geo = conn.get_geometry(root)?.reply()?;
        let frame = Rect::new(0.0, 0.0, f64::from(geo.width), f64::from(geo.height));
        out.push(MonitorInfo {
            uuid: "screen".into(),
            name: "screen".into(),
            frame,
            visible: frame,
            is_main: true,
            builtin: false,
        });
    }
    if !out.iter().any(|m| m.is_main) {
        // No primary set: the left-most, then top-most, is the main one.
        let first = out
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (a.frame.x, a.frame.y)
                    .partial_cmp(&(b.frame.x, b.frame.y))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, _)| i);
        if let Some(i) = first {
            out[i].is_main = true;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edid_names_the_panel_not_the_port() {
        let mut block = vec![0u8; 128];
        block[8..18].copy_from_slice(&[0x10, 0xac, 0x7a, 0xa0, 0x4c, 0x33, 0x32, 0x30, 0x1e, 0x21]);
        assert_eq!(
            edid_id(&block).as_deref(),
            Some("edid-10ac7aa04c3332301e21")
        );
        assert_eq!(edid_id(&[0u8; 128]), None, "no identity in it");
        assert_eq!(edid_id(&[1, 2, 3]), None, "too short");
    }

    #[test]
    fn a_laptop_panel_is_known_by_its_connector() {
        for n in ["eDP-1", "eDP1", "LVDS-1", "LVDS1", "DSI-1"] {
            assert!(is_builtin_name(n), "{n}");
        }
        for n in ["HDMI-1", "DP-2", "DVI-D-0", "screen", "VIRTUAL1", ""] {
            assert!(!is_builtin_name(n), "{n}");
        }
    }
}
