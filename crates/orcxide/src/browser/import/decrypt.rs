//! What Chromium encrypted with the key that it keeps in the keyring: cookies and passwords.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser/cookies/sources/browser-cookie-decryption.ts` and `browser-cookie-key.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::num::NonZeroU32;

use aes::cipher::{BlockModeDecrypt as _, KeyIvInit as _, block_padding::Pkcs7};
use ring::{aead, hkdf, pbkdf2};
use sha2::{Digest as _, Sha256};

use super::secrets::Secrets;

/// Cookie databases of schema 24 and later put a hash of the host before each value.
const HASHED_HOST_SCHEMA: i64 = 24;

/// Says of a plain text that only the right key could have given it.
pub type Proves<'a> = &'a dyn Fn(&[u8]) -> bool;

/// The keys of one browser. It is not `Debug`, so that it is never written to a log.
pub struct Keys {
    /// For what was written without a keyring.
    v10: [u8; 16],
    /// For what was written with the password of the keyring; none when it could not be read.
    v11: Option<[u8; 16]>,
    /// What Chromium wrote with when its keyring gave an empty password: taken only where a hash proves it right.
    empty: [u8; 16],
    /// For what was written with a secret of the desktop portal.
    portal: Vec<[u8; 32]>,
}

fn cbc_key(password: &[u8]) -> [u8; 16] {
    let mut key = [0; 16];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA1,
        NonZeroU32::MIN,
        b"saltysalt",
        password,
        &mut key,
    );
    key
}

struct Length;

impl hkdf::KeyType for Length {
    fn len(&self) -> usize {
        32
    }
}

fn portal_key(secret: &[u8]) -> Option<[u8; 32]> {
    let mut key = [0; 32];
    let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, b"fdo_portal_secret_salt");
    let extracted = salt.extract(secret);
    let info = [&b"HKDF-SHA-256 AES-256-GCM"[..]];
    extracted.expand(&info, Length).ok()?.fill(&mut key).ok()?;
    Some(key)
}

/// The version that an encrypted value begins with, such as `v11`.
fn version(value: &[u8]) -> Option<&[u8]> {
    let version = value.get(..3)?;
    (version[0] == b'v' && version[1..].iter().all(u8::is_ascii_digit)).then_some(version)
}

fn open_cbc(key: &[u8; 16], sealed: &[u8]) -> Option<Vec<u8>> {
    cbc::Decryptor::<aes::Aes128>::new(&(*key).into(), &[b' '; 16].into())
        .decrypt_padded_vec::<Pkcs7>(sealed)
        .ok()
}

/// A nonce of 12 bytes, what is encrypted, and a tag of 16.
fn open_gcm(key: &[u8; 32], sealed: &[u8]) -> Option<Vec<u8>> {
    let (nonce, sealed) = sealed.split_at_checked(12)?;
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).ok()?);
    let nonce = aead::Nonce::try_assume_unique_for_key(nonce).ok()?;
    let mut held = sealed.to_vec();
    let opened = key
        .open_in_place(nonce, aead::Aad::empty(), &mut held)
        .ok()?;
    let length = opened.len();
    held.truncate(length);
    Some(held)
}

impl Keys {
    pub fn new(secrets: &Secrets) -> Self {
        Self {
            v10: cbc_key(b"peanuts"),
            v11: secrets.password.as_deref().map(cbc_key),
            empty: cbc_key(b""),
            portal: secrets
                .portal
                .iter()
                .filter_map(|s| portal_key(s))
                .collect(),
        }
    }

    /// Decrypt a value. `proves` says of a plain text that only the right key could have given it, and without it the
    /// empty password is not tried.
    pub fn open(&self, value: &[u8], proves: Option<Proves<'_>>) -> Option<Vec<u8>> {
        let version = version(value)?;
        let sealed = &value[3..];
        if version == b"v12" {
            return self.portal.iter().find_map(|key| open_gcm(key, sealed));
        }
        let key = match version {
            b"v10" => Some(&self.v10),
            b"v11" => self.v11.as_ref(),
            _ => return None,
        };
        let plain = key.and_then(|key| open_cbc(key, sealed));
        let Some(proves) = proves else {
            return plain;
        };
        if plain.as_deref().is_some_and(proves) {
            return plain;
        }
        open_cbc(&self.empty, sealed)
            .filter(|fallback| proves(fallback))
            .or(plain)
    }

    /// The value of a cookie of `host` in a database of schema `schema`; none for one that cannot be read.
    pub fn cookie(&self, encrypted: &[u8], host: &str, schema: Option<i64>) -> Option<String> {
        let hash = Sha256::digest(host.as_bytes());
        let hashed = |plain: &[u8]| plain.starts_with(&hash);
        let before = schema.is_some_and(|schema| schema < HASHED_HOST_SCHEMA);
        let proves: Option<Proves<'_>> = if before { None } else { Some(&hashed) };
        let plain = self.open(encrypted, proves)?;
        let (plain, matched) = match () {
            () if before => (&plain[..], false),
            () if hashed(&plain) => (&plain[hash.len()..], true),
            // Written with a hash that does not fit: it was opened with a wrong key.
            () if schema.is_some() => return None,
            () => (&plain[..], false),
        };
        match std::str::from_utf8(plain) {
            Ok(text) => Some(text.to_owned()),
            // A hash or a tag that fits proves the key, and then raw bytes are a real value.
            Err(_) if matched || version(encrypted) == Some(b"v12") => Some(latin1(plain)),
            // Otherwise a wrong key that passes the padding almost never gives text.
            Err(_) => None,
        }
    }
}

/// Each byte as the character of its number.
pub fn latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

/// What a browser would have written, for tests that fabricate its files.
#[cfg(test)]
pub mod seal {
    use aes::cipher::{BlockModeEncrypt as _, block_padding::Pkcs7};

    use super::*;

    pub fn cbc(version: &str, password: &[u8], plain: &[u8]) -> Vec<u8> {
        let key = cbc_key(password);
        let sealed = ::cbc::Encryptor::<aes::Aes128>::new(&key.into(), &[b' '; 16].into())
            .encrypt_padded_vec::<Pkcs7>(plain);
        [version.as_bytes(), &sealed].concat()
    }

    pub fn portal(secret: &[u8], plain: &[u8]) -> Vec<u8> {
        let key = portal_key(secret).expect("key");
        let key =
            aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &key).expect("key"));
        let nonce = [7; 12];
        let mut held = plain.to_vec();
        key.seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::empty(),
            &mut held,
        )
        .expect("sealed");
        [&b"v12"[..], &nonce, &held].concat()
    }

    /// The value of a cookie of `host`, as schema 24 keeps it.
    pub fn hashed(host: &str, value: &str) -> Vec<u8> {
        [&Sha256::digest(host.as_bytes())[..], value.as_bytes()].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::seal::{cbc, hashed, portal};
    use super::*;

    fn keys(password: Option<&[u8]>) -> Keys {
        Keys::new(&Secrets {
            password: password.map(<[u8]>::to_vec),
            portal: vec![b"portal".to_vec()],
        })
    }

    #[test]
    fn each_version_is_opened_with_its_own_key() {
        let keys = keys(Some(b"made-up"));
        let plain = hashed(".a.test", "value");
        for sealed in [
            cbc("v10", b"peanuts", &plain),
            cbc("v11", b"made-up", &plain),
            // Chromium wrote these when its keyring gave an empty password.
            cbc("v11", b"", &plain),
            portal(b"portal", &plain),
        ] {
            let opened = keys.cookie(&sealed, ".a.test", Some(24));
            assert_eq!(opened.as_deref(), Some("value"));
        }
        // Of an older schema there is no hash.
        let old = cbc("v11", b"made-up", b"value");
        assert_eq!(
            keys.cookie(&old, ".a.test", Some(23)).as_deref(),
            Some("value")
        );
        // Of another host, of an app-bound key, and with a wrong password: nothing.
        let other = cbc("v11", b"made-up", &plain);
        assert_eq!(keys.cookie(&other, ".b.test", Some(24)), None);
        assert_eq!(keys.cookie(b"v20abcdef", ".a.test", Some(24)), None);
        let wrong = cbc("v11", b"another", &plain);
        assert_eq!(keys.cookie(&wrong, ".a.test", Some(24)), None);
    }
}
