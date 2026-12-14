//! Length-prefixed framing over a byte stream.
//!
//! `u32` big-endian length, then a bincode body. Both sides are the
//! same binary talking over a Unix socket, so there is no need for a
//! self-describing format — but see `cell.rs` for the one place that
//! constrains what may be serialized.

use std::io::{self, Read, Write};

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Refuse to allocate for absurd frames. A full repaint of a very large
/// terminal is well under a megabyte; this is only here so a desynced
/// or hostile stream can't ask for a gigabyte buffer.
const MAX_FRAME: u32 = 64 * 1024 * 1024;

/// Encode and write one message. Does not flush.
pub fn write_msg<W: Write, T: Serialize>(w: &mut W, msg: &T) -> io::Result<()> {
    let body = bincode::serialize(msg)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("encode: {e}")))?;
    let len = u32::try_from(body.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "message too large"))?;
    if len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("message of {len} bytes exceeds the {MAX_FRAME} byte frame limit"),
        ));
    }
    w.write_all(&len.to_be_bytes())?;
    w.write_all(&body)?;
    Ok(())
}

/// Read exactly one message, blocking until it is complete.
///
/// Returns `UnexpectedEof` when the peer closed the connection cleanly
/// between frames — callers treat that as "disconnected", not an error.
pub fn read_msg<R: Read, T: DeserializeOwned>(r: &mut R) -> io::Result<T> {
    let mut len_buf = [0u8; 4];
    r.read_exact(&mut len_buf)?;
    let len = u32::from_be_bytes(len_buf);
    if len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame of {len} bytes exceeds the {MAX_FRAME} byte limit"),
        ));
    }
    let mut body = vec![0u8; len as usize];
    r.read_exact(&mut body)?;
    bincode::deserialize(&body)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("decode: {e}")))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::proto::{Attach, ClientMsg, ServerMsg, TermCaps};

    fn caps() -> TermCaps {
        TermCaps {
            cols: 120,
            rows: 40,
            image_protocol: "kitty".into(),
            font_size: (8, 16),
            bracketed_paste: true,
            glyph_widths: crate::glyphs::GlyphWidths {
                wide_ranges: vec![(0x2010, 0x2027), (0x2190, 0x21FF)],
                borders_wide: true,
            },
        }
    }

    /// `TermCaps` (with measured glyph widths) survives bincode intact.
    #[test]
    fn term_caps_with_glyph_widths_roundtrip() {
        for term in [
            caps(),
            TermCaps {
                glyph_widths: Default::default(),
                ..caps()
            },
        ] {
            let mut buf = Vec::new();
            bincode::serialize_into(&mut buf, &term).unwrap();
            let got: TermCaps = bincode::deserialize(&buf).unwrap();
            assert_eq!(got, term);
        }
    }

    #[test]
    fn framing_roundtrips_a_single_message() {
        let msg = ClientMsg::Resize {
            cols: 100,
            rows: 30,
        };
        let mut buf = Vec::new();
        write_msg(&mut buf, &msg).unwrap();
        let got: ClientMsg = read_msg(&mut Cursor::new(buf)).unwrap();
        assert_eq!(got, msg);
    }

    #[test]
    fn framing_preserves_message_boundaries() {
        let a = ClientMsg::Hello {
            protocol: crate::proto::PROTOCOL_VERSION,
            binary_version: "2.0.1".into(),
            cwd: "/tmp/project".into(),
            shell: "/bin/zsh".into(),
            attach: Attach::New,
        };
        let b = ClientMsg::Caps(caps());
        let c = ClientMsg::Detach;
        let mut buf = Vec::new();
        write_msg(&mut buf, &a).unwrap();
        write_msg(&mut buf, &b).unwrap();
        write_msg(&mut buf, &c).unwrap();

        let mut cur = Cursor::new(buf);
        assert_eq!(read_msg::<_, ClientMsg>(&mut cur).unwrap(), a);
        assert_eq!(read_msg::<_, ClientMsg>(&mut cur).unwrap(), b);
        assert_eq!(read_msg::<_, ClientMsg>(&mut cur).unwrap(), c);
    }

    /// Plan test 5 (wire half): `Welcome` carries the client settings -
    /// the image protocol the client probes with - and the handshake's
    /// other new messages round-trip.
    #[test]
    fn welcome_carries_client_settings() {
        use crate::proto::ClientSettings;
        for proto in ["auto", "halfblocks", "kitty"] {
            let msg = ServerMsg::Welcome {
                sessions: Vec::new(),
                client: ClientSettings {
                    image_protocol: proto.into(),
                },
            };
            let mut buf = Vec::new();
            write_msg(&mut buf, &msg).unwrap();
            let got = read_msg::<_, ServerMsg>(&mut Cursor::new(buf)).unwrap();
            assert_eq!(got, msg);
            let ServerMsg::Welcome { client, .. } = got else {
                unreachable!()
            };
            assert_eq!(client.image_protocol, proto);
        }
        for msg in [
            ServerMsg::Attached { session_id: 9 },
            ServerMsg::ConfigPutOk {
                warnings: vec!["keymaps: x".into()],
            },
            ServerMsg::EnvPutOk {
                added: 2,
                replaced: 1,
                unchanged: 0,
            },
            ServerMsg::HttpImportOk {
                summary: "imported api (Bruno): 3 request(s), 2 folder(s)".into(),
                lines: vec!["profile `dev` [http]: +2 new".into()],
            },
            ServerMsg::BundleImportOk {
                lines: vec!["config: replaced".into()],
            },
            ServerMsg::DbOpOk {
                lines: vec!["dropped `t` (3 rows)".into()],
            },
            ServerMsg::KgIndexed(vec![
                (
                    "/src/api".into(),
                    Ok(crate::proto::KgIndexStats {
                        files_walked: 12,
                        files_indexed: 10,
                        files_skipped: 2,
                        chunks_added: 40,
                        chunks_removed: 1,
                        symbols: 33,
                        edges: 17,
                        elapsed_ms: 250,
                        files_same_content: 3,
                        excluded_dirs: 4,
                        excluded_files: 5,
                        too_large: 1,
                        binary: 1,
                        secret: 0,
                        generated: 1,
                    }),
                ),
                ("/src/gone".into(), Err("walk: no such directory".into())),
            ]),
            ServerMsg::NoteAdded {
                id: "0123456789abcdef".into(),
            },
            ServerMsg::EnvEditOk(crate::proto::EnvEdited::Set {
                section: "http".into(),
                key: "API_KEY".into(),
                secret: true,
                created: false,
            }),
            ServerMsg::EnvEditOk(crate::proto::EnvEdited::Unset {
                removed: vec![("env".into(), "A".into()), ("http".into(), "B".into())],
            }),
            ServerMsg::HttpCurlImported(crate::proto::CurlImported {
                collection: "shop".into(),
                folder: Some("a/b".into()),
                name: "POST /v1/items".into(),
                path: "shop/a/b/POST /v1/items".into(),
                created_collection: true,
                replaced: false,
                kind: "request".into(),
                matched: None,
                entry: None,
                vars: Vec::new(),
                headers: Vec::new(),
                dropped: Vec::new(),
                body: false,
                updated: false,
            }),
            ServerMsg::HttpCurlImported(crate::proto::CurlImported {
                collection: "curl".into(),
                folder: None,
                name: "GET /".into(),
                path: "curl/GET /".into(),
                created_collection: false,
                replaced: true,
                kind: "request".into(),
                matched: None,
                entry: None,
                vars: Vec::new(),
                headers: Vec::new(),
                dropped: Vec::new(),
                body: false,
                updated: false,
            }),
            ServerMsg::HttpCurlImported(crate::proto::CurlImported {
                collection: "flows".into(),
                folder: None,
                name: "nightly".into(),
                path: "flows/executeFlow".into(),
                created_collection: false,
                replaced: false,
                kind: "entry".into(),
                matched: Some("flows/executeFlow".into()),
                entry: Some("nightly".into()),
                vars: vec![("FLOW_ID".into(), "1234".into())],
                headers: vec!["X-Tenant".into()],
                dropped: vec!["Authorization".into()],
                body: true,
                updated: true,
            }),
            ServerMsg::HttpEntryDeleted {
                collection: "flows".into(),
                entry: "nightly".into(),
            },
            ServerMsg::HttpProviderSaved {
                name: "getMarketMovers".into(),
                replaced: true,
                bytes: 42,
            },
            ServerMsg::HttpFlowsAdopted(crate::proto::FlowsAdopted {
                backup: Some("/tmp/x/kludge.db.pre-flows-1".into()),
                moved: vec![crate::proto::AdoptedFlow {
                    request: "cfaas/executeFlow abc".into(),
                    collection: "cfaas".into(),
                    flow: "abc".into(),
                    flowid: "abc".into(),
                    target: "cfaas/executeflow".into(),
                    why: None,
                }],
                skipped: Vec::new(),
            }),
            ServerMsg::HttpUrlImported(crate::proto::UrlImported {
                collection: "Shop API".into(),
                source: "http://127.0.0.1:8000/docs".into(),
                definition: "http://127.0.0.1:8000/openapi.json".into(),
                created: false,
                requests: 3,
                added: 1,
                updated: 1,
                removed: 1,
                kept: 1,
                paths: vec!["Shop API/items/List items".into()],
            }),
            ServerMsg::DebugSetEnded {
                sessions: vec![4, 7],
            },
            ServerMsg::DebugSetRelaunched { sessions: vec![4] },
            ServerMsg::DebugSetClosed {
                sessions: vec![4, 7],
            },
            ServerMsg::DebugSetHolders {
                detached: vec![4],
                attached: vec![7],
            },
            ServerMsg::DebugProjectStopped { launches: 2 },
        ] {
            let mut buf = Vec::new();
            write_msg(&mut buf, &msg).unwrap();
            assert_eq!(
                read_msg::<_, ServerMsg>(&mut Cursor::new(buf)).unwrap(),
                msg
            );
        }
    }

    /// The control requests and their replies survive the wire.
    #[test]
    fn control_messages_round_trip() {
        use crate::proto::{ModelStatus, ServerStatus, SessionInfo};
        for msg in [
            ClientMsg::EndSession { id: 7 },
            ClientMsg::EndDetached,
            ClientMsg::Status,
            ClientMsg::ConfigPut {
                doc: "keymaps".into(),
                text: "[global]\n\"F2\" = \"chat.focus\"\n".into(),
            },
            ClientMsg::EnvPut {
                profile: "dev".into(),
                section: "env".into(),
                text: "DB_URL=postgres://x\nexport API_TOKEN=\"t\"\n".into(),
            },
            ClientMsg::HttpImport {
                path: "/tmp/api".into(),
                link: true,
            },
            ClientMsg::BundleImport {
                text: "kludge_bundle = 1\n".into(),
                mode: "merge".into(),
                only: Some("profiles".into()),
            },
            ClientMsg::DbOp(crate::proto::DbOp::Delete {
                table: "config/history".into(),
                key: "config/".into(),
                prefix: true,
            }),
            ClientMsg::DbOp(crate::proto::DbOp::Drop {
                table: "t".into(),
                force: false,
            }),
            ClientMsg::DbOp(crate::proto::DbOp::Compact { table: None }),
            ClientMsg::DbOp(crate::proto::DbOp::ClearHistory {
                which: Some("http".into()),
                keep: 5,
            }),
            ClientMsg::DbOp(crate::proto::DbOp::ClearIndex),
            ClientMsg::DbOp(crate::proto::DbOp::Vacuum),
            ClientMsg::KgIndex {
                roots: vec!["/src/api".into(), "/src/web".into()],
                reset: true,
            },
            ClientMsg::KgIndex {
                roots: Vec::new(),
                reset: false,
            },
            ClientMsg::NotesAdd {
                note: crate::proto::NoteDraft {
                    title: "Decision: retry the adapter".into(),
                    template: Some("decision".into()),
                    links: vec!["kludge:crates/kludge-dap/src/manager.rs#run_actor".into()],
                    tags: vec!["dap".into()],
                    category: None,
                    body: Some("## Context\nflaky\n".into()),
                },
            },
            ClientMsg::NotesAdd {
                note: crate::proto::NoteDraft::default(),
            },
            ClientMsg::EnvEdit {
                profile: "dev".into(),
                edit: crate::proto::EnvEdit::Set {
                    section: Some("http".into()),
                    key: "API_KEY".into(),
                    value: "s3cret\nline two".into(),
                    secret: Some(true),
                },
            },
            ClientMsg::EnvEdit {
                profile: "dev".into(),
                edit: crate::proto::EnvEdit::Unset {
                    section: None,
                    keys: vec!["A".into(), "B".into()],
                },
            },
            ClientMsg::HttpCurlImport(crate::proto::CurlImport {
                text: "curl -H 'Authorization: Bearer t' https://h.test/v1/items".into(),
                collection: Some("shop".into()),
                folder: Some("a/b".into()),
                name: Some("POST /v1/items".into()),
                replace: true,
                entry: None,
                profile: Some("dev".into()),
            }),
            ClientMsg::HttpCurlImport(crate::proto::CurlImport {
                text: "curl https://h.test/".into(),
                collection: None,
                folder: None,
                name: None,
                replace: false,
                entry: Some("nightly".into()),
                profile: None,
            }),
            ClientMsg::HttpUrlImport(crate::proto::UrlImport {
                text: "{\"openapi\": \"3.0.0\"}".into(),
                definition: "http://127.0.0.1:8000/openapi.json".into(),
                source: "http://127.0.0.1:8000/docs".into(),
            }),
            ClientMsg::HttpEntryDelete {
                collection: "flows".into(),
                name: "nightly".into(),
            },
            ClientMsg::HttpProviderSave {
                name: "getMarketMovers".into(),
                body: "{\"input\":{}}".into(),
            },
            ClientMsg::HttpFlowsAdopt,
            ClientMsg::DebugSetEnded {
                set: "ap134618-adapt-tool".into(),
                app: "adaptcli".into(),
                reason: Some("adaptcli: exited 1: address already in use".into()),
            },
            ClientMsg::DebugSetEnded {
                set: "demo".into(),
                app: "api".into(),
                reason: None,
            },
            ClientMsg::DebugSetRelaunch {
                set: "demo".into(),
                open: "{\"name\":\"demo\",\"apps\":[]}".into(),
            },
            ClientMsg::DebugSetClose { set: "demo".into() },
            ClientMsg::DebugSetJoin { set: "demo".into() },
            ClientMsg::DebugProjectStop {
                profile: true,
                name: "web".into(),
                env: Some("dit".into()),
            },
        ] {
            let mut buf = Vec::new();
            write_msg(&mut buf, &msg).unwrap();
            assert_eq!(
                read_msg::<_, ClientMsg>(&mut Cursor::new(buf)).unwrap(),
                msg
            );
        }
        let status = ServerMsg::Status(ServerStatus {
            sessions: vec![SessionInfo {
                id: 3,
                cwd: "/tmp/p".into(),
                active_tab: "Editor".into(),
                attached: false,
                age_secs: 90,
                buffers: 2,
                built_tabs: vec!["editor".into(), "git".into()],
            }],
            model: ModelStatus {
                backend: "bundled".into(),
                state: "resident".into(),
                last_used_secs: Some(12),
            },
            threads: 14,
            store: "/tmp/k/kludge.db (4096 bytes)".into(),
            index: "index: upgrading to 5.1 - 2 of 5 repos (api)".into(),
            json: "{\"threads\":14}".into(),
        });
        for msg in [status, ServerMsg::Ended { ids: vec![1, 4] }] {
            let mut buf = Vec::new();
            write_msg(&mut buf, &msg).unwrap();
            assert_eq!(
                read_msg::<_, ServerMsg>(&mut Cursor::new(buf)).unwrap(),
                msg
            );
        }
    }

    /// `kludge <file>[:line[:col]]`: the targets an attached client sends
    /// after `Attached`, and the exit code `Quit` carries back.
    #[test]
    fn edit_session_messages_round_trip() {
        use crate::proto::OpenFileTarget;
        let open = ClientMsg::OpenFiles {
            targets: vec![
                OpenFileTarget {
                    path: "/repo/.git/COMMIT_EDITMSG".into(),
                    line: None,
                    col: None,
                },
                OpenFileTarget {
                    path: "/repo/src/main.rs".into(),
                    line: Some(12),
                    col: Some(3),
                },
            ],
        };
        let mut buf = Vec::new();
        write_msg(&mut buf, &open).unwrap();
        assert_eq!(
            read_msg::<_, ClientMsg>(&mut Cursor::new(buf)).unwrap(),
            open
        );
        for code in [0, 1, -1] {
            let quit = ServerMsg::Quit { code };
            let mut buf = Vec::new();
            write_msg(&mut buf, &quit).unwrap();
            assert_eq!(
                read_msg::<_, ServerMsg>(&mut Cursor::new(buf)).unwrap(),
                quit
            );
        }
    }

    /// Every `Event` variant the client can forward has to survive
    /// bincode. crossterm's derives don't use `untagged`, but its
    /// bitflags fields (`KeyModifiers`, `KeyEventState`) are the kind
    /// of thing that silently changes shape, so pin it with a test.
    #[test]
    fn crossterm_events_survive_the_wire() {
        use crossterm::event::{
            Event, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers, MouseButton,
            MouseEvent, MouseEventKind,
        };
        let events = [
            Event::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)),
            Event::Key(KeyEvent::new(
                KeyCode::F(5),
                KeyModifiers::ALT | KeyModifiers::SHIFT,
            )),
            Event::Key(KeyEvent {
                code: KeyCode::Esc,
                modifiers: KeyModifiers::NONE,
                kind: KeyEventKind::Release,
                state: KeyEventState::KEYPAD,
            }),
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Right),
                column: 4,
                row: 9,
                modifiers: KeyModifiers::NONE,
            }),
            Event::Paste("hello\nworld".into()),
            Event::Resize(80, 24),
            Event::FocusGained,
            Event::FocusLost,
        ];
        for ev in events {
            let msg = ClientMsg::Input(ev.clone());
            let mut buf = Vec::new();
            write_msg(&mut buf, &msg).unwrap();
            let got: ClientMsg = read_msg(&mut Cursor::new(buf)).unwrap();
            assert_eq!(got, msg, "event {ev:?} did not round-trip");
        }
    }

    #[test]
    fn server_frame_roundtrips() {
        use crate::cell::{WireCell, WireColor};
        let msg = ServerMsg::Frame {
            cells: vec![(
                3,
                7,
                WireCell {
                    symbol: "▲".into(),
                    fg: WireColor::Rgb(9, 9, 9),
                    bg: WireColor::Reset,
                    underline_color: WireColor::Reset,
                    modifier: 0b11,
                    skip: true,
                },
            )],
            cursor: Some((3, 7)),
            cursor_visible: true,
            skip: vec![(4, 7), (5, 7)],
        };
        let mut buf = Vec::new();
        write_msg(&mut buf, &msg).unwrap();
        let got: ServerMsg = read_msg(&mut Cursor::new(buf)).unwrap();
        assert_eq!(got, msg);
    }

    #[test]
    fn truncated_stream_reports_eof() {
        let mut buf = Vec::new();
        write_msg(&mut buf, &ClientMsg::Detach).unwrap();
        buf.truncate(buf.len() - 1);
        let err = read_msg::<_, ClientMsg>(&mut Cursor::new(buf)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    /// `kludge profile set`'s value never reaches a `{:?}` (a log line,
    /// an "unexpected" error).
    #[test]
    fn an_env_edit_debug_never_shows_the_value() {
        let msg = ClientMsg::EnvEdit {
            profile: "dev".into(),
            edit: crate::proto::EnvEdit::Set {
                section: None,
                key: "API_KEY".into(),
                value: "hunter2-very-secret".into(),
                secret: None,
            },
        };
        let shown = format!("{msg:?}");
        assert!(shown.contains("API_KEY"), "{shown}");
        assert!(!shown.contains("hunter2"), "{shown}");
    }

    /// No message's `Debug` (an "unexpected reply" error, a panic) shows a
    /// document's, a profile's or a bundle's text, a note body, a paste, a
    /// typed key, a child env value or the screen: names and lengths.
    #[test]
    fn no_message_debug_shows_a_secret() {
        use crate::proto::{ClientOp, NoteDraft};
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
        let env = vec![(
            "AWS_SECRET_ACCESS_KEY".to_string(),
            "aws-fake-1".to_string(),
        )];
        let shown = [
            format!(
                "{:?}",
                ClientMsg::ConfigPut {
                    doc: "config".into(),
                    text: "api_key = \"cfg-fake-2\"".into()
                }
            ),
            format!(
                "{:?}",
                ClientMsg::EnvPut {
                    profile: "dev".into(),
                    section: "env".into(),
                    text: "TOKEN=env-fake-3".into()
                }
            ),
            format!(
                "{:?}",
                ClientMsg::BundleImport {
                    text: "PASSWORD=bundle-fake-4".into(),
                    mode: "merge".into(),
                    only: None
                }
            ),
            format!(
                "{:?}",
                ClientMsg::Input(Event::Paste("paste-fake-5".into()))
            ),
            format!(
                "{:?}",
                ClientMsg::Input(Event::Key(KeyEvent::new(
                    KeyCode::Char('Q'),
                    KeyModifiers::NONE
                )))
            ),
            format!(
                "{:?}",
                ClientMsg::NotesAdd {
                    note: NoteDraft {
                        title: "t".into(),
                        body: Some("note-fake-6".into()),
                        ..Default::default()
                    }
                }
            ),
            format!(
                "{:?}",
                ServerMsg::RunOnClient {
                    id: 1,
                    op: ClientOp::ShellSuspend {
                        shell: "zsh".into(),
                        cwd: "/".into(),
                        env: env.clone()
                    }
                }
            ),
            format!(
                "{:?}",
                ServerMsg::RunOnClient {
                    id: 2,
                    op: ClientOp::SuspendAndRun {
                        program: "x".into(),
                        args: vec!["--pw=arg-fake-7".into()],
                        cwd: "/".into(),
                        env
                    }
                }
            ),
        ]
        .join("\n");
        for secret in [
            "aws-fake-1",
            "cfg-fake-2",
            "env-fake-3",
            "bundle-fake-4",
            "paste-fake-5",
            "'Q'",
            "note-fake-6",
            "arg-fake-7",
        ] {
            assert!(!shown.contains(secret), "{secret} leaked:\n{shown}");
        }
        for name in [
            "AWS_SECRET_ACCESS_KEY",
            "ConfigPut",
            "config",
            "Paste(<12 bytes",
            "Input(Key)",
        ] {
            assert!(shown.contains(name), "{name} missing:\n{shown}");
        }
    }

    /// The curl command often holds a credential: a `Debug` of the
    /// request (a log line, a panic) shows its length, never its text.
    #[test]
    fn a_curl_import_debug_never_shows_the_command() {
        let msg = ClientMsg::HttpCurlImport(crate::proto::CurlImport {
            text: "curl -H 'Authorization: Bearer hunter2-token' https://h.test/x".into(),
            collection: Some("shop".into()),
            folder: None,
            name: Some("list".into()),
            replace: false,
            entry: Some("nightly".into()),
            profile: Some("dev".into()),
        });
        let shown = format!("{msg:?}");
        assert!(shown.contains("shop") && shown.contains("list"), "{shown}");
        assert!(shown.contains("nightly") && shown.contains("dev"), "{shown}");
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(!shown.contains("h.test"), "{shown}");
    }

    /// An entry's captured vars can be credentials: the reply's `Debug`
    /// names them, never their values; the delete names only names.
    #[test]
    fn a_curl_import_debug_never_shows_a_value() {
        let reply = ServerMsg::HttpCurlImported(crate::proto::CurlImported {
            collection: "flows".into(),
            folder: None,
            name: "nightly".into(),
            path: "flows/executeFlow".into(),
            created_collection: false,
            replaced: false,
            kind: "entry".into(),
            matched: Some("flows/executeFlow".into()),
            entry: Some("nightly".into()),
            vars: vec![("API_TOKEN".into(), "hunter2-token".into())],
            headers: vec!["X-Tenant".into()],
            dropped: vec!["Authorization".into()],
            body: true,
            updated: false,
        });
        let shown = format!("{reply:?}");
        assert!(
            shown.contains("API_TOKEN") && shown.contains("X-Tenant") && shown.contains("nightly"),
            "{shown}"
        );
        assert!(!shown.contains("hunter2"), "{shown}");
        let del = format!(
            "{:?}",
            ClientMsg::HttpEntryDelete {
                collection: "flows".into(),
                name: "nightly".into(),
            }
        );
        assert!(del.contains("flows") && del.contains("nightly"), "{del}");
    }

    /// A fetched definition can hold examples with credentials: a `Debug`
    /// of the request shows its length and the URLs, never the text.
    #[test]
    fn a_url_import_debug_never_shows_the_definition() {
        let msg = ClientMsg::HttpUrlImport(crate::proto::UrlImport {
            text: "{\"openapi\": \"3.0.0\", \"x-example\": \"hunter2-token\"}".into(),
            definition: "http://127.0.0.1:8000/openapi.json".into(),
            source: "http://127.0.0.1:8000/docs".into(),
        });
        let shown = format!("{msg:?}");
        assert!(
            shown.contains("/openapi.json") && shown.contains("/docs"),
            "{shown}"
        );
        assert!(!shown.contains("hunter2"), "{shown}");
    }

    /// `ClientMsg::HttpUrlImport` / `ServerMsg::HttpUrlImported` (7.7,
    /// `kludge http import <url>`) made it 21; the editor's
    /// `debug-set:<json>` target (`kludge debug --set`, 8.0) is 22, so an
    /// older server does not drop the set silently; `CurlImport.entry` /
    /// `profile`, `CurlImported`'s entry result and `HttpEntryDelete` /
    /// `HttpEntryDeleted` (8.1, HTTP entries) are 23; `KgIndexStats`'s
    /// per-reason counts and `files_same_content` (8.3) are 24;
    /// `HttpProviderSave` / `HttpProviderSaved` (8.4, `kludge http
    /// providers save`) are 25; `HttpFlowsAdopt` / `HttpFlowsAdopted` (8.9,
    /// `kludge http flows adopt`) are 26; `DebugSetEnded` both ways (8.15,
    /// `kludge debug --set <s> --ended <app>`), and `DebugSetRelaunch` /
    /// `DebugSetClose` with their replies (8.15, still unreleased) are 27;
    /// `DebugProjectStop` / `DebugProjectStopped` (8.19.1, `kludge debug
    /// --project <slug> --stop`) are 28.
    #[test]
    fn the_protocol_is_28() {
        assert_eq!(crate::proto::PROTOCOL_VERSION, 28);
    }

    /// A `debug-project:` target carries the client's `PATH` and the
    /// like (8.19.1): `OpenTab`'s `Debug` shows its length, never the
    /// text; other targets as they are.
    #[test]
    fn an_open_tab_debug_hides_the_debug_project_target() {
        let shown = format!(
            "{:?}",
            ClientMsg::OpenTab {
                name: "editor".into(),
                targets: vec![
                    "pin:dev".into(),
                    "debug-project:{\"client_env\":[[\"PATH\",\"/secret/bin\"]]}".into(),
                ],
            }
        );
        assert!(shown.contains("pin:dev"), "{shown}");
        assert!(shown.contains("debug-project:<"), "{shown}");
        assert!(!shown.contains("/secret/bin"), "{shown}");
        assert!(!shown.contains("PATH"), "{shown}");
    }

    /// A launcher's reason may quote the app's output: the hand-off's
    /// `Debug` names the set and the app, and the reason's length only.
    #[test]
    fn a_debug_set_ended_debug_shows_the_reason_length_only() {
        let shown = format!(
            "{:?}",
            ClientMsg::DebugSetEnded {
                set: "demo".into(),
                app: "api".into(),
                reason: Some("api: DB_PASSWORD=hunter2 refused".into()),
            }
        );
        assert!(shown.contains("demo") && shown.contains("api"), "{shown}");
        assert!(!shown.contains("hunter2"), "{shown}");
    }

    /// A provider body can hold a credential: the save's `Debug` names
    /// the provider and the body's length, never the body.
    #[test]
    fn a_provider_save_debug_never_shows_the_body() {
        let shown = format!(
            "{:?}",
            ClientMsg::HttpProviderSave {
                name: "getMarketMovers".into(),
                body: "{\"token\": \"hunter2-token\"}".into(),
            }
        );
        assert!(shown.contains("getMarketMovers"), "{shown}");
        assert!(!shown.contains("hunter2"), "{shown}");
    }

    /// `kludge --tab http --request <path> --profile <p>`: the tab and its
    /// targets an attached client sends after `Attached`, in order; a
    /// plain `--tab` sends none.
    #[test]
    fn open_tab_with_targets_round_trips() {
        for msg in [
            ClientMsg::OpenTab {
                name: "http".into(),
                targets: vec!["pin:qa".into(), "request:api/users/POST /v1/items".into()],
            },
            ClientMsg::OpenTab {
                name: "Settings".into(),
                targets: Vec::new(),
            },
        ] {
            let mut buf = Vec::new();
            write_msg(&mut buf, &msg).unwrap();
            assert_eq!(read_msg::<_, ClientMsg>(&mut Cursor::new(buf)).unwrap(), msg);
        }
    }
}
