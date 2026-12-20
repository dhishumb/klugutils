//! A minimal blocking WebSocket client (RFC 6455), enough to talk to a
//! local Node inspector: text messages, fragmentation, ping/pong, close.
//! No TLS, no extensions, no async runtime.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// Largest message accepted (a CPU profile of a long window is a few MB).
const MAX_MESSAGE: usize = 256 << 20;

pub struct WsClient {
    stream: TcpStream,
    /// Bytes read past the HTTP handshake.
    pending: Vec<u8>,
    seed: u64,
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub(crate) fn base64(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn next_rand(seed: &mut u64) -> u64 {
    // xorshift64*: masking keys only need to be unpredictable-ish.
    *seed ^= *seed >> 12;
    *seed ^= *seed << 25;
    *seed ^= *seed >> 27;
    seed.wrapping_mul(0x2545_f491_4f6c_dd1d)
}

/// `ws://host:port/path` → (address, host header, path).
pub(crate) fn split_url(url: &str) -> Result<(SocketAddr, String, String), String> {
    let rest = url
        .strip_prefix("ws://")
        .ok_or_else(|| format!("not a ws:// URL: {url}"))?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let addr = host
        .to_socket_addrs()
        .map_err(|e| format!("{host}: {e}"))?
        .next()
        .ok_or_else(|| format!("{host}: no address"))?;
    Ok((addr, host.to_string(), path.to_string()))
}

impl WsClient {
    pub fn connect(url: &str, timeout: Duration) -> Result<WsClient, String> {
        let (addr, host, path) = split_url(url)?;
        let mut stream =
            TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("{addr}: {e}"))?;
        super::node::mark_own(&stream);
        let _ = stream.set_nodelay(true);
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|e| e.to_string())?;
        let mut seed = crate::model::now_ms()
            ^ (u64::from(std::process::id()) << 32)
            ^ (addr.port() as u64).rotate_left(17)
            | 1;
        let mut key = [0u8; 16];
        for k in key.chunks_mut(8) {
            k.copy_from_slice(&next_rand(&mut seed).to_le_bytes()[..k.len()]);
        }
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\n\r\n",
            base64(&key)
        );
        stream
            .write_all(req.as_bytes())
            .map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        let deadline = Instant::now() + timeout;
        let head_end = loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
            if Instant::now() > deadline || buf.len() > 64 * 1024 {
                return Err("no WebSocket handshake response".into());
            }
            let mut chunk = [0u8; 4096];
            match stream.read(&mut chunk) {
                Ok(0) => return Err("connection closed during handshake".into()),
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(e) => return Err(format!("handshake: {e}")),
            }
        };
        let head = String::from_utf8_lossy(&buf[..head_end]);
        let status = head.lines().next().unwrap_or("");
        if !status.contains(" 101") {
            return Err(format!("WebSocket upgrade refused: {status}"));
        }
        Ok(WsClient {
            stream,
            pending: buf[head_end..].to_vec(),
            seed,
        })
    }

    fn write_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let mut f = Vec::with_capacity(payload.len() + 14);
        f.push(0x80 | opcode);
        let len = payload.len();
        if len < 126 {
            f.push(0x80 | len as u8);
        } else if len <= 0xffff {
            f.push(0x80 | 126);
            f.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            f.push(0x80 | 127);
            f.extend_from_slice(&(len as u64).to_be_bytes());
        }
        let mask = (next_rand(&mut self.seed) as u32).to_be_bytes();
        f.extend_from_slice(&mask);
        f.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.stream.write_all(&f).map_err(|e| e.to_string())
    }

    pub fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.write_frame(0x1, text.as_bytes())
    }

    /// Read exactly `n` bytes before `deadline`; `cancel` aborts early.
    fn read_exact(
        &mut self,
        n: usize,
        deadline: Instant,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, String> {
        while self.pending.len() < n {
            if cancel() {
                return Err("cancelled".into());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("timed out waiting for the inspector".into());
            }
            let _ = self
                .stream
                .set_read_timeout(Some(left.min(Duration::from_millis(200))));
            let mut chunk = vec![0u8; (n - self.pending.len()).clamp(4096, 1 << 20)];
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err("inspector closed the connection".into()),
                Ok(k) => self.pending.extend_from_slice(&chunk[..k]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        let rest = self.pending.split_off(n);
        Ok(std::mem::replace(&mut self.pending, rest))
    }

    /// The next text message.
    pub fn recv_text(
        &mut self,
        deadline: Instant,
        cancel: &dyn Fn() -> bool,
    ) -> Result<String, String> {
        let mut message: Vec<u8> = Vec::new();
        loop {
            let h = self.read_exact(2, deadline, cancel)?;
            let fin = h[0] & 0x80 != 0;
            let opcode = h[0] & 0x0f;
            let masked = h[1] & 0x80 != 0;
            let mut len = u64::from(h[1] & 0x7f);
            if len == 126 {
                let b = self.read_exact(2, deadline, cancel)?;
                len = u64::from(u16::from_be_bytes([b[0], b[1]]));
            } else if len == 127 {
                let b = self.read_exact(8, deadline, cancel)?;
                let mut a = [0u8; 8];
                a.copy_from_slice(&b);
                len = u64::from_be_bytes(a);
            }
            if len as usize > MAX_MESSAGE || message.len() + len as usize > MAX_MESSAGE {
                return Err("inspector message too large".into());
            }
            let mask = if masked {
                Some(self.read_exact(4, deadline, cancel)?)
            } else {
                None
            };
            let mut payload = self.read_exact(len as usize, deadline, cancel)?;
            if let Some(m) = mask {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= m[i % 4];
                }
            }
            match opcode {
                0x0..=0x2 => {
                    message.extend_from_slice(&payload);
                    if fin {
                        return Ok(String::from_utf8_lossy(&message).into_owned());
                    }
                }
                0x8 => return Err("inspector closed the session".into()),
                0x9 => self.write_frame(0xA, &payload)?,
                _ => {}
            }
        }
    }

    pub fn close(mut self) {
        let _ = self.write_frame(0x8, &[]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn base64_encodes() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn talks_to_a_fake_server() {
        // A tiny server: handshake, one ping, a fragmented text message,
        // then echo the client's (unmasked) text back.
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = [0u8; 4096];
            let mut req = Vec::new();
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut buf).unwrap();
                req.extend_from_slice(&buf[..n]);
            }
            assert!(String::from_utf8_lossy(&req).contains("Upgrade: websocket"));
            s.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n")
                .unwrap();
            s.write_all(&[0x89, 0x01, b'p']).unwrap(); // ping
            s.write_all(&[0x01, 0x03, b'h', b'e', b'l']).unwrap(); // text, not fin
            s.write_all(&[0x80, 0x02, b'l', b'o']).unwrap(); // continuation, fin
            // Read the pong and the client's message.
            let mut got = Vec::new();
            let deadline = Instant::now() + Duration::from_secs(5);
            while got.len() < 2 + 4 + 1 + 2 + 4 + 5 && Instant::now() < deadline {
                let n = s.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
            }
            // pong: opcode A, masked, len 1
            assert_eq!(got[0], 0x8A);
            let mask = &got[2..6];
            assert_eq!(got[6] ^ mask[0], b'p');
            // text frame
            let t = &got[7..];
            assert_eq!(t[0], 0x81);
            let len = (t[1] & 0x7f) as usize;
            let m = &t[2..6];
            let text: Vec<u8> = t[6..6 + len]
                .iter()
                .enumerate()
                .map(|(i, b)| b ^ m[i % 4])
                .collect();
            assert_eq!(text, b"world");
            // Large frame with a 16-bit length.
            let big = vec![b'x'; 300];
            let mut f = vec![0x81, 126];
            f.extend_from_slice(&(300u16).to_be_bytes());
            f.extend_from_slice(&big);
            s.write_all(&f).unwrap();
        });
        let mut c = WsClient::connect(
            &format!("ws://127.0.0.1:{port}/abc"),
            Duration::from_secs(5),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        assert_eq!(c.recv_text(deadline, &|| false).unwrap(), "hello");
        c.send_text("world").unwrap();
        assert_eq!(c.recv_text(deadline, &|| false).unwrap().len(), 300);
        server.join().unwrap();
        assert!(
            c.recv_text(Instant::now() + Duration::from_millis(300), &|| false)
                .is_err()
        );
    }

    #[test]
    fn bad_urls() {
        assert!(split_url("http://x").is_err());
        assert!(WsClient::connect("ws://127.0.0.1:1/x", Duration::from_millis(200)).is_err());
    }
}
