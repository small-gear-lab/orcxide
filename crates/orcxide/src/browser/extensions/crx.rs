//! A package of the Chrome Web Store (CRX3): its signatures are checked as Chromium's `crx_verifier.cc` does, and it
//! is unpacked.
//!
//! "Cr24", the version 3, the size of the header, the header (a protobuf) and a zip archive.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser/extensions/installation/browser-extension-crx.ts` and `browser-extension-archive.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fs;
use std::io::Read as _;
use std::path::{Component, Path};

use ring::signature::{ECDSA_P256_SHA256_ASN1, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use sha2::{Digest as _, Sha256};

use super::id_of;

const SIGNED_DATA_PREFIX: &[u8] = b"CRX3 SignedData\x00";
const MOST_HEADER: usize = 256 * 1024;
/// SHA-256 of the publisher key of the Chrome Web Store; every package of the store carries a proof made with it.
const STORE_KEY_HASH: [u8; 32] = [
    0x61, 0xf7, 0xf2, 0xa6, 0xbf, 0xcf, 0x74, 0xcd, 0x0b, 0xc1, 0xfe, 0x24, 0x97, 0xcc, 0x9b, 0x04,
    0x25, 0x4c, 0x65, 0x8f, 0x79, 0xf2, 0x14, 0x53, 0x92, 0x86, 0x7e, 0xa8, 0x36, 0x63, 0x67, 0xcf,
];
/// What a package may unpack to.
const MOST_UNPACKED: u64 = 1024 * 1024 * 1024;
const MOST_FILES: usize = 20_000;

/// Why a package is not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    NotCrx,
    Version,
    Malformed,
    OtherExtension,
    Unsigned,
    Signature,
    NotOfStore,
    Archive,
}

impl Refused {
    pub const fn said(self) -> &'static str {
        match self {
            Self::NotCrx => "Not a CRX file",
            Self::Version => "Only CRX3 packages are supported",
            Self::Malformed => "Malformed CRX header",
            Self::OtherExtension => "CRX belongs to a different extension",
            Self::Unsigned => "CRX is not signed by its own key",
            Self::Signature => "CRX signature does not verify",
            Self::NotOfStore => "CRX is not signed by the Chrome Web Store",
            Self::Archive => "The extension package could not be unpacked",
        }
    }
}

/// A package whose signatures hold.
#[derive(Debug)]
pub struct Verified<'a> {
    /// The key of its developer (DER, `SubjectPublicKeyInfo`), which its id is made of.
    pub key: &'a [u8],
    pub archive: &'a [u8],
}

fn varint(bytes: &mut &[u8]) -> Result<u64, Refused> {
    let mut value = 0;
    for shift in 0..8 {
        let (&byte, rest) = bytes.split_first().ok_or(Refused::Malformed)?;
        *bytes = rest;
        value |= u64::from(byte & 0x7f) << (7 * shift);
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(Refused::Malformed)
}

fn take<'a>(bytes: &mut &'a [u8], length: u64) -> Result<&'a [u8], Refused> {
    let length = usize::try_from(length).map_err(|_| Refused::Malformed)?;
    let (taken, rest) = bytes.split_at_checked(length).ok_or(Refused::Malformed)?;
    *bytes = rest;
    Ok(taken)
}

/// The fields of a message that have a length; the others are passed over.
fn fields(mut bytes: &[u8]) -> Result<Vec<(u64, &[u8])>, Refused> {
    let mut found = Vec::new();
    while !bytes.is_empty() {
        let key = varint(&mut bytes)?;
        match key % 8 {
            0 => {
                varint(&mut bytes)?;
            }
            1 => {
                take(&mut bytes, 8)?;
            }
            5 => {
                take(&mut bytes, 4)?;
            }
            2 => {
                let length = varint(&mut bytes)?;
                found.push((key / 8, take(&mut bytes, length)?));
            }
            _ => return Err(Refused::Malformed),
        }
    }
    Ok(found)
}

fn field<'a>(fields: &[(u64, &'a [u8])], number: u64) -> Option<&'a [u8]> {
    fields.iter().find(|(n, _)| *n == number).map(|(_, b)| *b)
}

/// One value of DER: its tag, its contents and what follows.
fn der(bytes: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = bytes.split_first()?;
    let (&first, mut rest) = rest.split_first()?;
    let length = if first < 0x80 {
        usize::from(first)
    } else {
        let (digits, after) = rest.split_at_checked(usize::from(first & 0x7f))?;
        rest = after;
        if digits.len() > 3 {
            return None;
        }
        digits.iter().fold(0, |sum, &d| sum * 256 + usize::from(d))
    };
    let (contents, rest) = rest.split_at_checked(length)?;
    Some((tag, contents, rest))
}

/// The key inside a `SubjectPublicKeyInfo`, which is what the signature is checked with.
fn inner_key(info: &[u8]) -> Option<&[u8]> {
    let (0x30, contents, []) = der(info)? else {
        return None;
    };
    let (0x30, _, rest) = der(contents)? else {
        return None;
    };
    let (0x03, bits, []) = der(rest)? else {
        return None;
    };
    bits.strip_prefix(&[0])
}

/// Check the package of the extension `id`: every proof holds over what is signed, one is of the key that the id is
/// made of, and with `publisher` one is of that key.
fn verify_with<'a>(
    package: &'a [u8],
    id: &str,
    publisher: Option<[u8; 32]>,
) -> Result<Verified<'a>, Refused> {
    let mut bytes = package.strip_prefix(b"Cr24").ok_or(Refused::NotCrx)?;
    let number = |bytes: &mut &'a [u8]| {
        let taken = take(bytes, 4).map_err(|_| Refused::NotCrx)?;
        Ok::<_, Refused>(u32::from_le_bytes(
            taken.try_into().map_err(|_| Refused::NotCrx)?,
        ))
    };
    if number(&mut bytes)? != 3 {
        return Err(Refused::Version);
    }
    let size = number(&mut bytes)?;
    if usize::try_from(size).map_or(true, |size| size > MOST_HEADER) {
        return Err(Refused::Malformed);
    }
    let header = take(&mut bytes, u64::from(size))?;
    let archive = bytes;
    let header = fields(header)?;
    let signed = field(&header, 10000).ok_or(Refused::Malformed)?;
    let declared = field(&fields(signed)?, 1)
        .filter(|held| held.len() == 16)
        .ok_or(Refused::Malformed)?;
    let declared: String = declared
        .iter()
        .flat_map(|byte| [byte >> 4, byte & 15])
        .map(|digit| char::from(b'a' + digit))
        .collect();
    if declared != id {
        return Err(Refused::OtherExtension);
    }
    let signed_size = u32::try_from(signed.len()).map_err(|_| Refused::Malformed)?;
    let message = [
        SIGNED_DATA_PREFIX,
        &signed_size.to_le_bytes(),
        signed,
        archive,
    ]
    .concat();
    let (mut developer, mut by_store) = (None, publisher.is_none());
    for &(number, proof) in &header {
        let algorithm: &dyn ring::signature::VerificationAlgorithm = match number {
            2 => &RSA_PKCS1_2048_8192_SHA256,
            3 => &ECDSA_P256_SHA256_ASN1,
            _ => continue,
        };
        let proof = fields(proof)?;
        let (Some(info), Some(signature)) = (field(&proof, 1), field(&proof, 2)) else {
            return Err(Refused::Malformed);
        };
        let key = inner_key(info).ok_or(Refused::Signature)?;
        UnparsedPublicKey::new(algorithm, key)
            .verify(&message, signature)
            .map_err(|_| Refused::Signature)?;
        if id_of(info) == id {
            developer = Some(info);
        }
        let hash: [u8; 32] = Sha256::digest(info).into();
        by_store |= publisher == Some(hash);
    }
    let key = developer.ok_or(Refused::Unsigned)?;
    if !by_store {
        return Err(Refused::NotOfStore);
    }
    Ok(Verified { key, archive })
}

/// Check a package of the store that is to be the extension `id`.
pub fn verify<'a>(package: &'a [u8], id: &str) -> Result<Verified<'a>, Refused> {
    verify_with(package, id, Some(STORE_KEY_HASH))
}

fn number(bytes: &[u8], at: usize, width: usize) -> Result<usize, Refused> {
    let held = bytes.get(at..at + width).ok_or(Refused::Archive)?;
    Ok(held
        .iter()
        .rev()
        .fold(0, |sum, &byte| sum * 256 + usize::from(byte)))
}

/// Unpack the zip `archive` into `folder`, which has nothing yet. Only plain files are written, and only inside it.
pub fn unpack(archive: &[u8], folder: &Path) -> Result<(), Refused> {
    // The end of the central directory is before a comment of at most 64 KiB.
    let lowest = archive.len().saturating_sub(22 + 0xffff);
    let end = (lowest..=archive.len().saturating_sub(22))
        .rev()
        .find(|&at| archive[at..].starts_with(b"PK\x05\x06"))
        .ok_or(Refused::Archive)?;
    let count = number(archive, end + 10, 2)?;
    if count > MOST_FILES {
        return Err(Refused::Archive);
    }
    let mut at = number(archive, end + 16, 4)?;
    let mut left = MOST_UNPACKED;
    for _ in 0..count {
        if !archive
            .get(at..)
            .is_some_and(|a| a.starts_with(b"PK\x01\x02"))
        {
            return Err(Refused::Archive);
        }
        let method = number(archive, at + 10, 2)?;
        let packed = number(archive, at + 20, 4)?;
        let name_length = number(archive, at + 28, 2)?;
        let skipped = number(archive, at + 30, 2)? + number(archive, at + 32, 2)?;
        let local = number(archive, at + 42, 4)?;
        let name = archive
            .get(at + 46..at + 46 + name_length)
            .and_then(|name| std::str::from_utf8(name).ok())
            .ok_or(Refused::Archive)?;
        at += 46 + name_length + skipped;
        let path = Path::new(name);
        let inside = !name.contains('\\')
            && path
                .components()
                .all(|part| matches!(part, Component::Normal(_)));
        if !inside {
            return Err(Refused::Archive);
        }
        // What the store adds to check the files is no part of the extension, and a loaded folder may not have it.
        if name.ends_with('/') || path.starts_with("_metadata") {
            continue;
        }
        let data = local + 30 + number(archive, local + 26, 2)? + number(archive, local + 28, 2)?;
        let data = archive.get(data..data + packed).ok_or(Refused::Archive)?;
        let mut contents = Vec::new();
        match method {
            0 => contents.extend_from_slice(data),
            8 => {
                flate2::read::DeflateDecoder::new(data)
                    .take(left + 1)
                    .read_to_end(&mut contents)
                    .map_err(|_| Refused::Archive)?;
            }
            _ => return Err(Refused::Archive),
        }
        left = u64::try_from(contents.len())
            .ok()
            .and_then(|size| left.checked_sub(size))
            .ok_or(Refused::Archive)?;
        let target = folder.join(path);
        let parent = target.parent().ok_or(Refused::Archive)?;
        fs::create_dir_all(parent).map_err(|_| Refused::Archive)?;
        fs::write(target, contents).map_err(|_| Refused::Archive)?;
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair as _};

    use super::*;
    use crate::browser::import::sources::tests::scratch;

    fn varint_of(mut value: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        loop {
            let low = u8::try_from(value % 128).expect("small");
            value /= 128;
            if value == 0 {
                bytes.push(low);
                return bytes;
            }
            bytes.push(low | 0x80);
        }
    }

    fn message_field(number: usize, contents: &[u8]) -> Vec<u8> {
        [
            varint_of(number * 8 + 2),
            varint_of(contents.len()),
            contents.to_vec(),
        ]
        .concat()
    }

    /// A zip of `files`, stored.
    pub fn zip(files: &[(&str, &str)]) -> Vec<u8> {
        let (mut body, mut central) = (Vec::new(), Vec::new());
        let two = |n: usize| u16::try_from(n).expect("small").to_le_bytes();
        let four = |n: usize| u32::try_from(n).expect("small").to_le_bytes();
        for (name, text) in files {
            let local = body.len();
            body.extend(b"PK\x03\x04");
            body.extend([0; 14]);
            body.extend(four(text.len()));
            body.extend(four(text.len()));
            body.extend(two(name.len()));
            body.extend(two(0));
            body.extend(name.as_bytes());
            body.extend(text.as_bytes());
            central.extend(b"PK\x01\x02");
            central.extend([0; 16]);
            central.extend(four(text.len()));
            central.extend(four(text.len()));
            central.extend(two(name.len()));
            central.extend([0; 12]);
            central.extend(four(local));
            central.extend(name.as_bytes());
        }
        let start = body.len();
        let size = central.len();
        body.extend(central);
        body.extend(b"PK\x05\x06");
        body.extend([0; 4]);
        body.extend(two(files.len()));
        body.extend(two(files.len()));
        body.extend(four(size));
        body.extend(four(start));
        body.extend(two(0));
        body
    }

    /// A signed package of `archive`, with the id of its key.
    fn package(archive: &[u8]) -> (Vec<u8>, String) {
        let random = SystemRandom::new();
        let made =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &random).expect("key");
        let pair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, made.as_ref(), &random)
                .expect("pair");
        // SubjectPublicKeyInfo of a point of P-256.
        let mut info = vec![
            0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06,
            0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
        ];
        info.extend(pair.public_key().as_ref());
        let crx_id = &Sha256::digest(&info)[..16];
        let signed = message_field(1, crx_id);
        let message = [
            SIGNED_DATA_PREFIX,
            &u32::try_from(signed.len()).expect("small").to_le_bytes(),
            &signed,
            archive,
        ]
        .concat();
        let signature = pair.sign(&random, &message).expect("signature");
        let proof = [
            message_field(1, &info),
            message_field(2, signature.as_ref()),
        ]
        .concat();
        let header = [message_field(3, &proof), message_field(10000, &signed)].concat();
        let size = u32::try_from(header.len()).expect("small").to_le_bytes();
        let package = [b"Cr24", &3u32.to_le_bytes()[..], &size, &header, archive].concat();
        (package, id_of(&info))
    }

    #[test]
    fn a_package_is_taken_only_with_its_signatures() {
        let archive = zip(&[("manifest.json", "{}")]);
        let (mut package, id) = package(&archive);
        let verified = verify_with(&package, &id, None).expect("verified");
        assert_eq!(verified.archive, archive);
        assert_eq!(id_of(verified.key), id);
        // Without the proof of the store it is no package of the store.
        assert_eq!(verify(&package, &id).err(), Some(Refused::NotOfStore));
        let other = id_of(b"other");
        assert_eq!(
            verify_with(&package, &other, None).err(),
            Some(Refused::OtherExtension)
        );
        assert_eq!(verify_with(b"PK", &id, None).err(), Some(Refused::NotCrx));
        let last = package.len() - 1;
        package[last] ^= 1;
        assert_eq!(
            verify_with(&package, &id, None).err(),
            Some(Refused::Signature)
        );
    }

    #[test]
    fn a_package_unpacks_only_inside_its_folder() {
        let folder = scratch("crx-unpack");
        unpack(
            &zip(&[
                ("manifest.json", "{}"),
                ("js/a.js", "a"),
                ("_metadata/verified_contents.json", "x"),
            ]),
            &folder,
        )
        .expect("unpacked");
        assert_eq!(
            fs::read_to_string(folder.join("js/a.js")).expect("read"),
            "a"
        );
        assert!(!folder.join("_metadata").exists());
        for name in ["../out", "/out", "a/../../out", "a\\..\\out"] {
            let refused = unpack(&zip(&[(name, "x")]), &scratch("crx-outside"));
            assert_eq!(refused, Err(Refused::Archive), "{name}");
        }
    }
}
