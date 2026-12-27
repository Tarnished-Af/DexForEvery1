//! End-to-end encryption (ECDH P-256 + SHA-256 KDF + AES-256-GCM) matching CryptoChannel.java.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use p256::ecdh::EphemeralSecret;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::PublicKey;
use rand_core::OsRng;
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};

pub const PUBKEY_LEN: usize = 65;
pub const MAX_ENCRYPTED_FRAME: usize = 4 * 1024 * 1024 + 64;

pub const NONCE_CTRL_C2S: u32 = 0x4332_5300; // "C2S\0"
pub const NONCE_CTRL_S2C: u32 = 0x5332_4300; // "S2C\0"
pub const NONCE_VID0: u32 = 0x5649_4430;     // "VID0"
pub const NONCE_AUD0: u32 = 0x4155_4430;     // "AUD0"

#[derive(Clone)]
pub struct SessionKeys {
    pub c2s_key: [u8; 32],
    pub s2c_key: [u8; 32],
    pub media_key: [u8; 32],
}

pub struct StreamCipher {
    cipher: Aes256Gcm,
    prefix: u32,
    seq: u64,
}

impl StreamCipher {
    pub fn new(key: &[u8; 32], prefix: u32) -> Self {
        Self {
            cipher: Aes256Gcm::new_from_slice(key).expect("32-byte AES-256 key"),
            prefix,
            seq: 0,
        }
    }

    pub fn write_encrypted<W: Write>(&mut self, w: &mut W, plaintext: &[u8]) -> io::Result<()> {
        let nonce_bytes = make_nonce(self.prefix, self.seq);
        self.seq = self.seq.wrapping_add(1);
        let ct = self
            .cipher
            .encrypt(Nonce::from_slice(&nonce_bytes), plaintext)
            .map_err(|_| io::Error::new(io::ErrorKind::Other, "AES-GCM encrypt failed"))?;
        w.write_all(&(ct.len() as u32).to_be_bytes())?;
        w.write_all(&ct)?;
        w.flush()
    }

    pub fn read_encrypted<R: Read>(&mut self, r: &mut R) -> io::Result<Vec<u8>> {
        let mut len_buf = [0u8; 4];
        r.read_exact(&mut len_buf)?;
        let len = u32::from_be_bytes(len_buf) as usize;
        if len < 16 || len > MAX_ENCRYPTED_FRAME {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid encrypted length"));
        }
        let mut ct = vec![0u8; len];
        r.read_exact(&mut ct)?;
        let nonce_bytes = make_nonce(self.prefix, self.seq);
        self.seq = self.seq.wrapping_add(1);
        self.cipher
            .decrypt(Nonce::from_slice(&nonce_bytes), ct.as_ref())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "AES-GCM auth/decrypt failed"))
    }
}

/// Client-side ECDH P-256 handshake over CTRL right after sending "CTRL".
pub fn handshake_client<S: Read + Write>(stream: &mut S) -> io::Result<SessionKeys> {
    let secret = EphemeralSecret::random(&mut OsRng);
    let client_pub_pt = secret.public_key().to_encoded_point(false);
    let client_pub = client_pub_pt.as_bytes();
    if client_pub.len() != PUBKEY_LEN {
        return Err(io::Error::new(io::ErrorKind::Other, "bad local P-256 key"));
    }
    stream.write_all(client_pub)?;
    stream.flush()?;

    let mut server_pub = [0u8; PUBKEY_LEN];
    stream.read_exact(&mut server_pub)?;

    let peer_key = PublicKey::from_sec1_bytes(&server_pub)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid server P-256 key"))?;
    let shared = secret.diffie_hellman(&peer_key);
    let shared_bytes = shared.raw_secret_bytes();

    Ok(SessionKeys {
        c2s_key: kdf(shared_bytes.as_slice(), b"DEX4E1-C2S", client_pub, &server_pub),
        s2c_key: kdf(shared_bytes.as_slice(), b"DEX4E1-S2C", client_pub, &server_pub),
        media_key: kdf(shared_bytes.as_slice(), b"DEX4E1-VID", client_pub, &server_pub),
    })
}

fn kdf(shared: &[u8], label: &[u8], client_pub: &[u8], server_pub: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(shared);
    h.update(label);
    h.update(client_pub);
    h.update(server_pub);
    h.finalize().into()
}

fn make_nonce(prefix: u32, seq: u64) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[0..4].copy_from_slice(&prefix.to_be_bytes());
    n[4..12].copy_from_slice(&seq.to_be_bytes());
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn round_trip_aes_gcm() {
        let key = [0x42u8; 32];
        let mut enc = StreamCipher::new(&key, NONCE_CTRL_C2S);
        let mut dec = StreamCipher::new(&key, NONCE_CTRL_C2S);
        let mut wire = Vec::new();
        enc.write_encrypted(&mut wire, b"hello dex").unwrap();
        let plain = dec.read_encrypted(&mut Cursor::new(wire)).unwrap();
        assert_eq!(plain, b"hello dex");
    }
}
