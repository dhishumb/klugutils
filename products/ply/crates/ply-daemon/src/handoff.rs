//! The handoff manifest: what one plyd image tells the next across
//! `execv` (`Mux::hot_swap` writes it, `Mux::adopt_from_manifest` reads
//! it). The fds and pids themselves cross the exec on their own; this
//! names them and carries each pane's screen, which lives only in the old
//! image's memory, and each session's layout: the state on disk holds it
//! too, but a new image that can't open the state (a locked keychain)
//! must still rebuild every tab and split as it was.
//!
//! On disk: `HANDOFF_MAGIC`, then one length-prefixed postcard blob,
//! with nothing after it. Every struct inside is framed the same way
//! (`Framed`), so a field appended at the end of one is skipped by an
//! older reader instead of shifting every byte after it: a swap *to* an
//! older plyd still finds its panes. A newer reader that wants a field an
//! older writer didn't send has to decode the older shape as a fallback,
//! as `storage::decode_layout` does for layouts.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The trailing byte is the format; `--version` prints it as `handoff 1`
/// so a swap can refuse a binary that would not understand the manifest.
pub const HANDOFF_MAGIC: &[u8] = b"PLYHOF\x01";
pub const HANDOFF_FORMAT: u8 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// The writer's release, for the log. Any writer is accepted.
    pub version: String,
    pub listen_fd: i32,
    /// So pane ids keep increasing across the swap.
    pub next_pane_id: u64,
    pub sessions: Vec<Framed<HandoffSession>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffSession {
    pub name: String,
    pub panes: Vec<Framed<HandoffPane>>,
    /// The session's `LayoutSnapshot` (postcard) as it was at the swap;
    /// empty when there is none worth sending. Appended in 3.0.3.
    pub layout: Vec<u8>,
}

/// `HandoffSession` before `layout`, as 3.0.2 and earlier write it. A
/// newer reader has to decode this shape itself; `Framed` only lets an
/// older reader skip what it doesn't know.
#[derive(Deserialize)]
struct HandoffSessionV1 {
    name: String,
    panes: Vec<Framed<HandoffPane>>,
}

#[derive(Deserialize)]
struct ManifestV1 {
    version: String,
    listen_fd: i32,
    next_pane_id: u64,
    sessions: Vec<Framed<HandoffSessionV1>>,
}

impl From<ManifestV1> for Manifest {
    fn from(m: ManifestV1) -> Manifest {
        Manifest {
            version: m.version,
            listen_fd: m.listen_fd,
            next_pane_id: m.next_pane_id,
            sessions: m
                .sessions
                .into_iter()
                .map(|Framed(s)| {
                    Framed(HandoffSession {
                        name: s.name,
                        panes: s.panes,
                        layout: Vec::new(),
                    })
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffPane {
    pub id: u64,
    pub master_fd: i32,
    /// The pane's process. Zero when the old image had already reaped it:
    /// the pane is dead and only waits for its `PaneExit`.
    pub child_pid: i32,
    pub rows: u16,
    pub cols: u16,
    /// `Term::dump_state`: the live-terminal reproduction, scrollback
    /// included (it carries up to 2000 rows), because the program on the
    /// other end is still running. Not `dump_scrollback`.
    pub screen: Vec<u8>,
    pub seq: u64,
}

/// A value serialized as its own length-prefixed postcard blob. Reading
/// takes the fields this build knows from the front of the blob and
/// ignores the rest — that is what makes appending a field safe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Framed<T>(pub T);

impl<T: Serialize> Serialize for Framed<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let bytes = postcard::to_allocvec(&self.0).map_err(serde::ser::Error::custom)?;
        bytes.serialize(s)
    }
}

impl<'de, T: serde::de::DeserializeOwned> Deserialize<'de> for Framed<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let bytes = Vec::<u8>::deserialize(d)?;
        let (v, _newer_fields) =
            postcard::take_from_bytes::<T>(&bytes).map_err(serde::de::Error::custom)?;
        Ok(Framed(v))
    }
}

pub fn encode(m: &Manifest) -> Result<Vec<u8>> {
    // `Framed(m)` without the clone: a frame is the inner blob as bytes.
    let inner = postcard::to_allocvec(m)?;
    let mut out = HANDOFF_MAGIC.to_vec();
    out.extend_from_slice(&postcard::to_allocvec(&inner)?);
    Ok(out)
}

/// Refuses anything without the magic, and anything with bytes after the
/// manifest: a truncated or foreign file must not adopt fds by accident.
pub fn decode(bytes: &[u8]) -> Result<Manifest> {
    let body = bytes
        .strip_prefix(HANDOFF_MAGIC)
        .context("not a plyd handoff manifest (bad magic)")?;
    match postcard::take_from_bytes::<Framed<Manifest>>(body) {
        Ok((Framed(m), [])) => Ok(m),
        Ok((_, rest)) => anyhow::bail!("handoff manifest has {} trailing bytes", rest.len()),
        // Written by an image from before `HandoffSession::layout`.
        Err(e) => match postcard::take_from_bytes::<Framed<ManifestV1>>(body) {
            Ok((Framed(m), [])) => Ok(m.into()),
            _ => Err(e).context("decode handoff manifest"),
        },
    }
}

/// Next to the socket, in the owner-only runtime dir.
pub fn path() -> Result<PathBuf> {
    Ok(crate::sock::socket_path()?.with_file_name("handoff"))
}

/// Mode 0600, written whole and renamed into place so a reader never
/// sees half a manifest.
pub fn write(path: &Path, m: &Manifest) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let bytes = encode(m)?;
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .with_context(|| format!("create {tmp:?}"))?;
    f.write_all(&bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path).with_context(|| format!("rename to {path:?}"))?;
    Ok(())
}

/// Read and delete in one step: the manifest names fds that are only
/// meaningful to the one image that inherited them, and its absence is
/// how the installer knows the swap is over.
pub fn read_and_remove(path: &Path) -> Result<Manifest> {
    let bytes = std::fs::read(path).with_context(|| format!("read {path:?}"))?;
    let _ = std::fs::remove_file(path);
    decode(&bytes)
}

/// How the last swap went, for whoever asked for it without a socket
/// (the installer sends SIGUSR1 and has no other way to hear back). The
/// new image writes `ok <version>` once every pane is adopted; the old
/// one writes `failed <reason>` when it gives up and keeps serving.
pub fn status_path() -> Result<PathBuf> {
    Ok(crate::sock::socket_path()?.with_file_name("swap-status"))
}

pub fn write_status(line: &str) {
    let Ok(p) = status_path() else { return };
    let tmp = p.with_extension("tmp");
    if ply_config::private::write(&tmp, format!("{line}\n")).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Manifest {
        Manifest {
            version: "1.5.1".into(),
            listen_fd: 7,
            next_pane_id: 42,
            sessions: vec![Framed(HandoffSession {
                name: "main".into(),
                panes: vec![
                    Framed(HandoffPane {
                        id: 3,
                        master_fd: 11,
                        child_pid: 4242,
                        rows: 24,
                        cols: 80,
                        screen: b"\x1bc hello".to_vec(),
                        seq: 9,
                    }),
                    Framed(HandoffPane {
                        id: 5,
                        master_fd: 12,
                        child_pid: 0,
                        rows: 10,
                        cols: 40,
                        screen: Vec::new(),
                        seq: 0,
                    }),
                ],
                layout: b"layout bytes".to_vec(),
            })],
        }
    }

    #[test]
    fn roundtrips() {
        let m = sample();
        assert_eq!(decode(&encode(&m).unwrap()).unwrap(), m);
    }

    #[test]
    fn rejects_missing_magic() {
        let bytes = encode(&sample()).unwrap();
        assert!(decode(&bytes[HANDOFF_MAGIC.len()..]).is_err());
        assert!(decode(b"PLYRPL\x01junk").is_err());
    }

    #[test]
    fn rejects_trailing_bytes() {
        let mut bytes = encode(&sample()).unwrap();
        bytes.push(0);
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn rejects_truncation() {
        let bytes = encode(&sample()).unwrap();
        assert!(decode(&bytes[..bytes.len() - 3]).is_err());
    }

    /// A newer plyd appends a field to a pane and to the manifest; this
    /// build, on the receiving end of a swap to an older binary, must
    /// still read the fields it knows.
    #[test]
    fn a_newer_writer_s_appended_fields_are_skipped() {
        #[derive(Serialize)]
        struct PaneV2 {
            id: u64,
            master_fd: i32,
            child_pid: i32,
            rows: u16,
            cols: u16,
            screen: Vec<u8>,
            seq: u64,
            cwd: String,
        }
        #[derive(Serialize)]
        struct SessionV2 {
            name: String,
            panes: Vec<Framed<PaneV2>>,
            active: u32,
        }
        #[derive(Serialize)]
        struct ManifestV2 {
            version: String,
            listen_fd: i32,
            next_pane_id: u64,
            sessions: Vec<Framed<SessionV2>>,
            started_at: u64,
        }
        let v2 = ManifestV2 {
            version: "9.9.9".into(),
            listen_fd: 7,
            next_pane_id: 42,
            sessions: vec![Framed(SessionV2 {
                name: "main".into(),
                panes: vec![Framed(PaneV2 {
                    id: 3,
                    master_fd: 11,
                    child_pid: 4242,
                    rows: 24,
                    cols: 80,
                    screen: b"hi".to_vec(),
                    seq: 9,
                    cwd: "/tmp".into(),
                })],
                active: 1,
            })],
            started_at: 123,
        };
        let mut bytes = HANDOFF_MAGIC.to_vec();
        bytes.extend_from_slice(&postcard::to_allocvec(&Framed(v2)).unwrap());
        let m = decode(&bytes).expect("appended fields are skipped");
        assert_eq!(m.version, "9.9.9");
        assert_eq!(m.next_pane_id, 42);
        let pane = &m.sessions[0].0.panes[0].0;
        assert_eq!((pane.id, pane.master_fd, pane.child_pid), (3, 11, 4242));
        assert_eq!(pane.screen, b"hi");
    }

    /// What 3.0.2 and earlier write: sessions without `layout`. This build
    /// is the new image of a swap from one of them, so it must adopt.
    #[test]
    fn reads_a_manifest_from_before_session_layouts() {
        #[derive(Serialize)]
        struct SessionV1 {
            name: String,
            panes: Vec<Framed<HandoffPane>>,
        }
        #[derive(Serialize)]
        struct V1 {
            version: String,
            listen_fd: i32,
            next_pane_id: u64,
            sessions: Vec<Framed<SessionV1>>,
        }
        let new = sample();
        let old = V1 {
            version: "3.0.2".into(),
            listen_fd: new.listen_fd,
            next_pane_id: new.next_pane_id,
            sessions: vec![Framed(SessionV1 {
                name: "main".into(),
                panes: new.sessions[0].0.panes.clone(),
            })],
        };
        let mut bytes = HANDOFF_MAGIC.to_vec();
        bytes.extend_from_slice(&postcard::to_allocvec(&Framed(old)).unwrap());
        let m = decode(&bytes).expect("an older writer's manifest");
        assert_eq!(m.version, "3.0.2");
        assert_eq!(m.sessions[0].0.panes, new.sessions[0].0.panes);
        assert!(m.sessions[0].0.layout.is_empty());
        // And an older reader still gets what it knows out of ours.
        let ours = encode(&new).unwrap();
        let body = ours.strip_prefix(HANDOFF_MAGIC).unwrap();
        let (Framed(theirs), rest) = postcard::take_from_bytes::<Framed<ManifestV1>>(body).unwrap();
        assert!(rest.is_empty());
        assert_eq!(theirs.sessions[0].0.name, "main");
    }

    #[test]
    fn write_is_owner_only_and_read_removes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("handoff");
        write(&p, &sample()).unwrap();
        let mode = std::fs::metadata(&p).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(read_and_remove(&p).unwrap(), sample());
        assert!(!p.exists());
    }
}
