//! At-rest encryption for the persisted clipboard files (`history.json`,
//! `permanent.json`, `secrets.json`).
//!
//! - Key: 32 random bytes generated once and stored in `~/.hoarder/.key`
//!   with mode `0600` (owner-only). On Unix the file permissions are the
//!   primary access control. We avoid the OS keychain for the *encryption
//!   key itself* because `cargo run` rebuilds change the binary identity
//!   and macOS Keychain Services then refuses to hand the entry back —
//!   awful dev experience. Individual user-defined Secrets still live in
//!   the keychain (one entry per secret, accessed by the same binary in
//!   the same session).
//! - AEAD: XChaCha20-Poly1305 with a fresh random 24-byte nonce per write.
//! - File format: `b"HRDR1\0" | nonce(24) | ciphertext+tag`.
//!
//! `decrypt` returns `None` for any input that doesn't start with the magic
//! header — callers can use that to fall back to a legacy plaintext-JSON
//! parse for one-time migration.

use std::sync::OnceLock;

use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::{Aead, KeyInit, OsRng};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

const MAGIC: &[u8; 6] = b"HRDR1\0";
const NONCE_LEN: usize = 24;
const KEY_FILE: &str = ".key";

static KEY: OnceLock<Option<[u8; 32]>> = OnceLock::new();

fn load_or_create_key() -> Option<[u8; 32]> {
    let path = crate::paths::file(KEY_FILE)?;
    if let Ok(s) = std::fs::read_to_string(&path) {
        if let Some(bytes) = from_hex(s.trim()) {
            if bytes.len() == 32 {
                let mut k = [0u8; 32];
                k.copy_from_slice(&bytes);
                return Some(k);
            }
        }
        eprintln!("hoarder: encryption key file is malformed; regenerating");
    }
    let mut k = [0u8; 32];
    OsRng.fill_bytes(&mut k);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(e) = std::fs::write(&path, to_hex(&k)) {
        eprintln!("hoarder: failed to write key file: {e}");
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Some(k)
}

fn key() -> Option<[u8; 32]> {
    *KEY.get_or_init(load_or_create_key)
}

pub fn encrypt(plaintext: &[u8]) -> Option<Vec<u8>> {
    encrypt_with(&key()?, plaintext)
}

pub fn decrypt(blob: &[u8]) -> Option<Vec<u8>> {
    if !has_magic(blob) {
        return None;
    }
    decrypt_with(&key()?, blob)
}

/// True if `blob` carries the `HRDR1\0` header, i.e. was written by
/// `encrypt`. Callers use a `false` to fall back to legacy plaintext JSON.
pub fn has_magic(blob: &[u8]) -> bool {
    blob.len() >= MAGIC.len() + NONCE_LEN && &blob[..MAGIC.len()] == MAGIC
}

fn encrypt_with(key: &[u8; 32], plaintext: &[u8]) -> Option<Vec<u8>> {
    let cipher = XChaCha20Poly1305::new_from_slice(key).ok()?;
    let mut nonce_bytes = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = XNonce::from_slice(&nonce_bytes);
    let ciphertext = cipher.encrypt(nonce, plaintext).ok()?;
    let mut out = Vec::with_capacity(MAGIC.len() + NONCE_LEN + ciphertext.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Some(out)
}

fn decrypt_with(key: &[u8; 32], blob: &[u8]) -> Option<Vec<u8>> {
    if !has_magic(blob) {
        return None;
    }
    let cipher = XChaCha20Poly1305::new_from_slice(key).ok()?;
    let nonce = XNonce::from_slice(&blob[MAGIC.len()..MAGIC.len() + NONCE_LEN]);
    let ciphertext = &blob[MAGIC.len() + NONCE_LEN..];
    cipher.decrypt(nonce, ciphertext).ok()
}

fn to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(hex_nibble(b >> 4));
        s.push(hex_nibble(b & 0xf));
    }
    s
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(s.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let hi = nibble_val(chunk[0])?;
        let lo = nibble_val(chunk[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'a' + n - 10) as char,
        _ => '?',
    }
}

fn nibble_val(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: [u8; 32] = [7u8; 32];

    #[test]
    fn round_trip() {
        let blob = encrypt_with(&K, b"hello").unwrap();
        assert!(has_magic(&blob));
        assert_eq!(decrypt_with(&K, &blob).unwrap(), b"hello");
    }

    #[test]
    fn fresh_nonce_per_write() {
        let a = encrypt_with(&K, b"same").unwrap();
        let b = encrypt_with(&K, b"same").unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn wrong_key_and_tampering_fail_closed() {
        let mut blob = encrypt_with(&K, b"secret").unwrap();
        assert!(decrypt_with(&[8u8; 32], &blob).is_none());
        let last = blob.len() - 1;
        blob[last] ^= 1;
        assert!(decrypt_with(&K, &blob).is_none());
    }

    #[test]
    fn plaintext_json_is_not_mistaken_for_a_blob() {
        assert!(!has_magic(b"[]"));
        assert!(!has_magic(b"[{\"id\":1,\"text\":\"legacy plaintext history\"}]"));
        assert!(decrypt_with(&K, b"[]").is_none());
    }

    #[test]
    fn hex_round_trip() {
        let bytes: Vec<u8> = (0..=255).collect();
        assert_eq!(from_hex(&to_hex(&bytes)).unwrap(), bytes);
        assert!(from_hex("abc").is_none());
        assert!(from_hex("zz").is_none());
    }
}
