use crate::{Error, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use rand::RngCore;
use secrecy::{ExposeSecret, SecretBox};
use zeroize::Zeroize;

pub const MAGIC: &[u8; 8] = b"YOINKv01";
pub const VERSION: u16 = 1;
pub const SALT_LEN: usize = 32;
pub const NONCE_LEN: usize = 24;
pub const KEY_LEN: usize = 32;

/// Argon2id parameters. Tuned for ~250ms on modern laptop hardware.
/// Stored in the header so future tuning doesn't break old vaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfParams {
    pub m_cost: u32, // KiB
    pub t_cost: u32,
    pub p_cost: u32,
}

impl KdfParams {
    pub const DEFAULT: Self = Self {
        m_cost: 64 * 1024,
        t_cost: 3,
        p_cost: 1,
    };

    /// Each cost at least `self`'s and `other`'s: what a re-wrap uses, so
    /// a key is never wrapped weaker than the vault it came from.
    pub fn max(self, other: Self) -> Self {
        Self {
            m_cost: self.m_cost.max(other.m_cost),
            t_cost: self.t_cost.max(other.t_cost),
            p_cost: self.p_cost.max(other.p_cost),
        }
    }

    fn to_argon(self) -> Result<Params> {
        Params::new(self.m_cost, self.t_cost, self.p_cost, Some(KEY_LEN))
            .map_err(|e| Error::Kdf(e.to_string()))
    }
}

pub struct Header {
    pub magic: [u8; 8],
    pub version: u16,
    pub kdf: KdfParams,
    pub salt: [u8; SALT_LEN],
    pub nonce: [u8; NONCE_LEN],
}

impl Header {
    pub const SIZE: usize = 8 + 2 + 4 + 4 + 4 + SALT_LEN + NONCE_LEN;

    pub fn new_random(kdf: KdfParams) -> Self {
        Self::new_random_with(*MAGIC, kdf)
    }

    /// A fresh salt and nonce under `magic` (the 1.x vault's, or
    /// `vault.key`'s).
    pub fn new_random_with(magic: [u8; 8], kdf: KdfParams) -> Self {
        let mut salt = [0u8; SALT_LEN];
        let mut nonce = [0u8; NONCE_LEN];
        rand::thread_rng().fill_bytes(&mut salt);
        rand::thread_rng().fill_bytes(&mut nonce);
        Self {
            magic,
            version: VERSION,
            kdf,
            salt,
            nonce,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::SIZE);
        out.extend_from_slice(&self.magic);
        out.extend_from_slice(&self.version.to_le_bytes());
        out.extend_from_slice(&self.kdf.m_cost.to_le_bytes());
        out.extend_from_slice(&self.kdf.t_cost.to_le_bytes());
        out.extend_from_slice(&self.kdf.p_cost.to_le_bytes());
        out.extend_from_slice(&self.salt);
        out.extend_from_slice(&self.nonce);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<(Self, &[u8])> {
        Self::decode_with(MAGIC, bytes)
    }

    /// [`Header::decode`] for a blob that starts with `magic`.
    pub fn decode_with<'a>(magic: &[u8; 8], bytes: &'a [u8]) -> Result<(Self, &'a [u8])> {
        if bytes.len() < Self::SIZE {
            return Err(Error::BadFormat);
        }
        if &bytes[..8] != magic {
            return Err(Error::BadFormat);
        }
        let version = u16::from_le_bytes(bytes[8..10].try_into().unwrap());
        if version != VERSION {
            return Err(Error::UnsupportedVersion(version));
        }
        let m_cost = u32::from_le_bytes(bytes[10..14].try_into().unwrap());
        let t_cost = u32::from_le_bytes(bytes[14..18].try_into().unwrap());
        let p_cost = u32::from_le_bytes(bytes[18..22].try_into().unwrap());
        let mut salt = [0u8; SALT_LEN];
        salt.copy_from_slice(&bytes[22..22 + SALT_LEN]);
        let mut nonce = [0u8; NONCE_LEN];
        nonce.copy_from_slice(&bytes[22 + SALT_LEN..22 + SALT_LEN + NONCE_LEN]);
        Ok((
            Self {
                magic: *magic,
                version,
                kdf: KdfParams {
                    m_cost,
                    t_cost,
                    p_cost,
                },
                salt,
                nonce,
            },
            &bytes[Self::SIZE..],
        ))
    }
}

/// Derive an encryption key from a password + salt. Returns key material
/// wrapped in `SecretBox` so it zeroes on drop.
pub fn derive_key(
    password: &[u8],
    salt: &[u8],
    params: KdfParams,
) -> Result<SecretBox<[u8; KEY_LEN]>> {
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params.to_argon()?);
    let mut key = [0u8; KEY_LEN];
    argon
        .hash_password_into(password, salt, &mut key)
        .map_err(|e| Error::Kdf(e.to_string()))?;
    Ok(SecretBox::new(Box::new(key)))
}

/// Encrypt `plaintext` and return header || ciphertext bytes ready to write.
pub fn encrypt(password: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
    seal(*MAGIC, KdfParams::DEFAULT, password, plaintext)
}

/// Argon2id(`password`) under `params`, then XChaCha20-Poly1305 over
/// `plaintext` with the header (`magic`, version, costs, salt, nonce) as
/// associated data: header || ciphertext.
pub fn seal(
    magic: [u8; 8],
    params: KdfParams,
    password: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    let header = Header::new_random_with(magic, params);
    let header_bytes = header.encode();
    let key = derive_key(password, &header.salt, header.kdf)?;
    let cipher = XChaCha20Poly1305::new(key.expose_secret().as_slice().into());
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&header.nonce),
            Payload {
                msg: plaintext,
                aad: &header_bytes,
            },
        )
        .map_err(|_| Error::Kdf("encryption failed".into()))?;
    let mut out = header_bytes;
    out.extend(ciphertext);
    Ok(out)
}

/// Decrypt a vault blob. Returns the plaintext; caller is responsible for
/// zeroing it after use.
pub fn decrypt(password: &[u8], blob: &[u8]) -> Result<Vec<u8>> {
    open(MAGIC, password, blob)
}

/// The costs a sealed blob was made with (its header), without the
/// password.
pub fn params_of(magic: &[u8; 8], blob: &[u8]) -> Result<KdfParams> {
    Ok(Header::decode_with(magic, blob)?.0.kdf)
}

/// [`seal`]'s inverse; [`Error::BadPassword`] for a wrong password or a
/// changed byte anywhere.
pub fn open(magic: &[u8; 8], password: &[u8], blob: &[u8]) -> Result<Vec<u8>> {
    let (header, ciphertext) = Header::decode_with(magic, blob)?;
    let header_bytes = header.encode();
    let key = derive_key(password, &header.salt, header.kdf)?;
    let cipher = XChaCha20Poly1305::new(key.expose_secret().as_slice().into());
    cipher
        .decrypt(
            XNonce::from_slice(&header.nonce),
            Payload {
                msg: ciphertext,
                aad: &header_bytes,
            },
        )
        .map_err(|_| Error::BadPassword)
}

/// Constant-time scrub for plaintext buffers.
pub fn scrub(buf: &mut [u8]) {
    buf.zeroize();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fast_params() -> KdfParams {
        KdfParams {
            m_cost: 8 * 1024,
            t_cost: 1,
            p_cost: 1,
        }
    }

    fn encrypt_with(password: &[u8], plaintext: &[u8], params: KdfParams) -> Vec<u8> {
        let mut header = Header::new_random(params);
        header.kdf = params;
        let header_bytes = header.encode();
        let key = derive_key(password, &header.salt, header.kdf).unwrap();
        let cipher = XChaCha20Poly1305::new(key.expose_secret().as_slice().into());
        let ct = cipher
            .encrypt(
                XNonce::from_slice(&header.nonce),
                Payload {
                    msg: plaintext,
                    aad: &header_bytes,
                },
            )
            .unwrap();
        let mut out = header_bytes;
        out.extend(ct);
        out
    }

    #[test]
    fn roundtrip() {
        let blob = encrypt_with(b"hunter2", b"secrets go here", fast_params());
        let pt = decrypt(b"hunter2", &blob).unwrap();
        assert_eq!(pt, b"secrets go here");
    }

    #[test]
    fn wrong_password_fails() {
        let blob = encrypt_with(b"hunter2", b"x", fast_params());
        assert!(matches!(decrypt(b"wrong", &blob), Err(Error::BadPassword)));
    }

    #[test]
    fn flipped_ciphertext_byte_fails() {
        let mut blob = encrypt_with(b"hunter2", b"abcdef", fast_params());
        let last = blob.len() - 1;
        blob[last] ^= 0x01;
        assert!(matches!(
            decrypt(b"hunter2", &blob),
            Err(Error::BadPassword)
        ));
    }

    #[test]
    fn flipped_header_byte_fails() {
        let mut blob = encrypt_with(b"hunter2", b"abc", fast_params());
        blob[10] ^= 0x01;
        assert!(decrypt(b"hunter2", &blob).is_err());
    }

    #[test]
    fn truncated_fails() {
        let blob = encrypt_with(b"hunter2", b"abc", fast_params());
        assert!(matches!(
            decrypt(b"hunter2", &blob[..Header::SIZE + 1]),
            Err(Error::BadPassword)
        ));
    }

    #[test]
    fn bad_magic_fails() {
        let mut blob = encrypt_with(b"hunter2", b"abc", fast_params());
        blob[0] = b'X';
        assert!(matches!(decrypt(b"hunter2", &blob), Err(Error::BadFormat)));
    }
}
