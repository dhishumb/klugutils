//! Relaying bytes between two sockets, each plain or TLS, on one thread
//! with `poll(2)`: non-blocking sockets, at most one read's worth of
//! data in flight per direction (reading from a side pauses while the
//! other side has unsent data), half-closes passed on, and a stop flag
//! checked every [`TICK_MS`].

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::fd::AsRawFd;

/// How often the loop wakes to check the stop flag.
pub(crate) const TICK_MS: i32 = 200;
const READ_CHUNK: usize = 64 * 1024;

pub(crate) enum Endpoint {
    Plain {
        sock: TcpStream,
        out: Vec<u8>,
        read_eof: bool,
        write_closed: bool,
        close_pending: bool,
    },
    Tls {
        sock: TcpStream,
        conn: Box<rustls::Connection>,
        read_eof: bool,
        write_closed: bool,
        close_pending: bool,
    },
}

/// What one read produced.
pub(crate) struct Read_ {
    pub data: Vec<u8>,
    pub eof: bool,
}

/// The error for a peer that reset or vanished: an ordinary way for a
/// connection to end (a program exiting without closing), not a failure.
pub(crate) const PEER_GONE: &str = "connection closed by the peer";

fn io_err(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe
        | io::ErrorKind::NotConnected => PEER_GONE.into(),
        _ => e.to_string(),
    }
}

fn would_block(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

impl Endpoint {
    pub(crate) fn plain(sock: TcpStream) -> io::Result<Endpoint> {
        sock.set_nonblocking(true)?;
        Ok(Endpoint::Plain {
            sock,
            out: Vec::new(),
            read_eof: false,
            write_closed: false,
            close_pending: false,
        })
    }

    pub(crate) fn tls(sock: TcpStream, mut conn: rustls::Connection) -> io::Result<Endpoint> {
        sock.set_nonblocking(true)?;
        // The relay bounds what is in flight (a side is read only when the
        // other has nothing left to send), so rustls's own limit, which
        // would make a large `write_all` fail, is not needed.
        conn.set_buffer_limit(None);
        Ok(Endpoint::Tls {
            sock,
            conn: Box::new(conn),
            read_eof: false,
            write_closed: false,
            close_pending: false,
        })
    }

    fn sock(&self) -> &TcpStream {
        match self {
            Endpoint::Plain { sock, .. } | Endpoint::Tls { sock, .. } => sock,
        }
    }

    pub(crate) fn read_eof(&self) -> bool {
        match self {
            Endpoint::Plain { read_eof, .. } | Endpoint::Tls { read_eof, .. } => *read_eof,
        }
    }

    /// Unsent bytes are waiting.
    pub(crate) fn wants_write(&self) -> bool {
        match self {
            Endpoint::Plain { out, .. } => !out.is_empty(),
            Endpoint::Tls { conn, .. } => conn.wants_write(),
        }
    }

    /// Read what is available (the socket was readable).
    pub(crate) fn read(&mut self) -> Result<Read_, String> {
        let mut buf = vec![0u8; READ_CHUNK];
        match self {
            Endpoint::Plain { sock, read_eof, .. } => match sock.read(&mut buf) {
                Ok(0) => {
                    *read_eof = true;
                    Ok(Read_ {
                        data: Vec::new(),
                        eof: true,
                    })
                }
                Ok(n) => {
                    buf.truncate(n);
                    Ok(Read_ {
                        data: buf,
                        eof: false,
                    })
                }
                Err(e) if would_block(&e) => Ok(Read_ {
                    data: Vec::new(),
                    eof: false,
                }),
                Err(e) => Err(io_err(&e)),
            },
            Endpoint::Tls {
                sock,
                conn,
                read_eof,
                ..
            } => {
                let mut sock_eof = false;
                match conn.read_tls(sock) {
                    Ok(0) => sock_eof = true,
                    Ok(_) => {}
                    Err(e) if would_block(&e) => {}
                    Err(e) => return Err(io_err(&e)),
                }
                if let Err(e) = conn.process_new_packets() {
                    // Tell the peer why, best effort.
                    let _ = conn.write_tls(sock);
                    return Err(e.to_string());
                }
                let mut data = Vec::new();
                loop {
                    match conn.reader().read(&mut buf) {
                        Ok(0) => {
                            sock_eof = true;
                            break;
                        }
                        // Everything decrypted now: what stays in rustls would
                        // never be reported by poll. One read_tls bounds it.
                        Ok(n) => data.extend_from_slice(&buf[..n]),
                        Err(e) if would_block(&e) => break,
                        // Closed without close_notify: an ordinary EOF here.
                        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                            sock_eof = true;
                            break;
                        }
                        Err(e) => return Err(e.to_string()),
                    }
                }
                if sock_eof {
                    *read_eof = true;
                }
                Ok(Read_ {
                    data,
                    eof: sock_eof,
                })
            }
        }
    }

    /// Plaintext rustls already decrypted (e.g. a request that arrived
    /// with the client's last handshake message), without touching the
    /// socket: `poll` would never report it.
    pub(crate) fn buffered(&mut self) -> Result<Vec<u8>, String> {
        let Endpoint::Tls { conn, read_eof, .. } = self else {
            return Ok(Vec::new());
        };
        let mut data = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            match conn.reader().read(&mut buf) {
                Ok(0) => {
                    *read_eof = true;
                    break;
                }
                Ok(n) => data.extend_from_slice(&buf[..n]),
                Err(e) if would_block(&e) => break,
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    *read_eof = true;
                    break;
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(data)
    }

    /// Queue plaintext for this side.
    pub(crate) fn send(&mut self, data: &[u8]) -> Result<(), String> {
        match self {
            Endpoint::Plain { out, .. } => {
                out.extend_from_slice(data);
                Ok(())
            }
            Endpoint::Tls { conn, .. } => conn.writer().write_all(data).map_err(|e| e.to_string()),
        }
    }

    /// The other side finished: close this side's write half once what is
    /// queued has gone.
    pub(crate) fn close_write(&mut self) {
        match self {
            Endpoint::Plain { close_pending, .. } => *close_pending = true,
            Endpoint::Tls {
                conn,
                close_pending,
                write_closed,
                ..
            } => {
                if !*write_closed && !*close_pending {
                    conn.send_close_notify();
                }
                *close_pending = true;
            }
        }
    }

    /// Write as much as the socket takes now.
    pub(crate) fn flush(&mut self) -> Result<(), String> {
        match self {
            Endpoint::Plain {
                sock,
                out,
                write_closed,
                close_pending,
                ..
            } => {
                while !out.is_empty() {
                    match sock.write(out) {
                        Ok(0) => return Err("connection closed".into()),
                        Ok(n) => {
                            out.drain(..n);
                        }
                        Err(e) if would_block(&e) => break,
                        Err(e) => return Err(io_err(&e)),
                    }
                }
                if out.is_empty() && *close_pending && !*write_closed {
                    let _ = sock.shutdown(Shutdown::Write);
                    *write_closed = true;
                }
                Ok(())
            }
            Endpoint::Tls {
                sock,
                conn,
                write_closed,
                close_pending,
                ..
            } => {
                while conn.wants_write() {
                    match conn.write_tls(sock) {
                        Ok(0) => return Err("connection closed".into()),
                        Ok(_) => {}
                        Err(e) if would_block(&e) => break,
                        Err(e) => return Err(io_err(&e)),
                    }
                }
                if !conn.wants_write() && *close_pending && !*write_closed {
                    let _ = sock.shutdown(Shutdown::Write);
                    *write_closed = true;
                }
                Ok(())
            }
        }
    }
}

/// Relay until both sides have finished, one fails, or `stop` says so.
/// `tap(from_client, bytes)` sees every plaintext byte in order.
pub(crate) fn relay(
    client: &mut Endpoint,
    server: &mut Endpoint,
    stop: &dyn Fn() -> bool,
    tap: &mut dyn FnMut(bool, &[u8]),
) -> Result<(), String> {
    // Anything queued before the loop (e.g. bytes read with the request
    // head) goes out first.
    client.flush()?;
    server.flush()?;
    for from_client in [true, false] {
        let (me, other) = if from_client {
            (&mut *client, &mut *server)
        } else {
            (&mut *server, &mut *client)
        };
        let early = me.buffered()?;
        if !early.is_empty() {
            tap(from_client, &early);
            other.send(&early)?;
            other.flush()?;
        }
        if me.read_eof() {
            other.close_write();
            other.flush()?;
        }
    }
    loop {
        if stop() {
            return Ok(());
        }
        if client.read_eof() && server.read_eof() && !client.wants_write() && !server.wants_write()
        {
            return Ok(());
        }
        let ev = |me: &Endpoint, other: &Endpoint| {
            let mut e: libc::c_short = 0;
            if !me.read_eof() && !other.wants_write() {
                e |= libc::POLLIN;
            }
            if me.wants_write() {
                e |= libc::POLLOUT;
            }
            e
        };
        let mut fds = [
            libc::pollfd {
                fd: client.sock().as_raw_fd(),
                events: ev(client, server),
                revents: 0,
            },
            libc::pollfd {
                fd: server.sock().as_raw_fd(),
                events: ev(server, client),
                revents: 0,
            },
        ];
        // SAFETY: `fds` is a valid array of two pollfd for the call.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), 2, TICK_MS) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e.to_string());
        }
        if n == 0 {
            continue;
        }
        let bad = libc::POLLHUP | libc::POLLERR;
        for (i, from_client) in [(0usize, true), (1, false)] {
            let re = fds[i].revents;
            if re == 0 {
                continue;
            }
            let (me, other) = if from_client {
                (&mut *client, &mut *server)
            } else {
                (&mut *server, &mut *client)
            };
            if re & libc::POLLOUT != 0 {
                me.flush()?;
            }
            let wanted_read = fds[i].events & libc::POLLIN != 0;
            if (re & libc::POLLIN != 0 && wanted_read) || (re & bad != 0 && !me.read_eof()) {
                let r = me.read()?;
                if !r.data.is_empty() {
                    tap(from_client, &r.data);
                    other.send(&r.data)?;
                    other.flush()?;
                }
                if r.eof {
                    other.close_write();
                    other.flush()?;
                }
                // A TLS side may need to answer (session tickets, alerts).
                me.flush()?;
            }
            if re & libc::POLLNVAL != 0 {
                return Err("socket closed".into());
            }
        }
    }
}
