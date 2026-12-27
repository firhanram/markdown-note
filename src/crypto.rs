//! End-to-end encryption for notes that leave this device.
//!
//! A random vault key encrypts everything. It is stored only wrapped twice in a [`Lock`]: once
//! under a key stretched from the passphrase with Argon2id, once under the recovery key. The
//! lock is safe to hand to the sync server; without the passphrase or recovery key it is noise.
//! Every subkey is derived from the vault key with keyed BLAKE2b, so the passphrase can change
//! without re-encrypting any note.
#![allow(dead_code)]

use argon2::{Algorithm, Argon2, Params, Version};
use blake2::Blake2bMac;
use blake2::digest::consts::U32;
use blake2::digest::{FixedOutput, Update};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

const SEALED_VERSION: u8 = 1;
const LOCK_VERSION: u8 = 1;
const NONCE: usize = 24;
const TAG: usize = 16;
pub const KEY: usize = 32;
const SALT: usize = 16;
const WRAPPED: usize = 1 + NONCE + KEY + TAG;
const LOCK_LEN: usize = 1 + 12 + SALT + 2 * WRAPPED;
/// Plaintexts are padded to a multiple of this so ciphertext sizes say little about the note.
const PAD: usize = 512;
const WRAP_AAD: &[u8] = b"markdown-note vault key";
const PASSKEY_AAD: &[u8] = b"markdown-note passkey";

/// Floors on costs read from a lock, so whoever stores it can't weaken the passphrase's stretch.
const MIN_M_KIB: u32 = if cfg!(test) { 64 } else { 19 * 1024 };
const MIN_T: u32 = if cfg!(test) { 1 } else { 2 };
/// Caps on costs read from a lock, so a tampered lock can't make unlocking eat all memory.
const MAX_M_KIB: u32 = 1024 * 1024;
const MAX_T: u32 = 16;
const MAX_P: u32 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    WrongPassphrase,
    WrongRecoveryKey,
    /// The passkey's secret doesn't open the vault this browser now holds.
    WrongPasskey,
    /// The data was tampered with, truncated, or sealed under another vault.
    Damaged,
    /// Written by a newer version of the app.
    Unsupported,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::WrongPassphrase => "Wrong passphrase",
            Self::WrongRecoveryKey => "Wrong recovery key",
            Self::WrongPasskey => "Touch ID didn't unlock these notes. Use your passphrase.",
            Self::Damaged => "The encrypted data is damaged",
            Self::Unsupported => "Encrypted by a newer version of Markdown Note",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cost {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

impl Cost {
    pub const DEFAULT: Self = Self {
        m_kib: 64 * 1024,
        t: 3,
        p: 1,
    };
    #[cfg(test)]
    pub const TEST: Self = Self {
        m_kib: 64,
        t: 1,
        p: 1,
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lock {
    cost: Cost,
    salt: [u8; SALT],
    by_passphrase: [u8; WRAPPED],
    by_recovery: [u8; WRAPPED],
}

impl Lock {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(LOCK_LEN);
        out.push(LOCK_VERSION);
        for n in [self.cost.m_kib, self.cost.t, self.cost.p] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&self.salt);
        out.extend_from_slice(&self.by_passphrase);
        out.extend_from_slice(&self.by_recovery);
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        match bytes.first() {
            Some(&LOCK_VERSION) => {}
            Some(_) => return Err(Error::Unsupported),
            None => return Err(Error::Damaged),
        }
        if bytes.len() != LOCK_LEN {
            return Err(Error::Damaged);
        }
        let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let cost = Cost {
            m_kib: u32_at(1),
            t: u32_at(5),
            p: u32_at(9),
        };
        if !(MIN_M_KIB..=MAX_M_KIB).contains(&cost.m_kib)
            || !(MIN_T..=MAX_T).contains(&cost.t)
            || !(1..=MAX_P).contains(&cost.p)
        {
            return Err(Error::Damaged);
        }
        let rest = &bytes[13..];
        Ok(Self {
            cost,
            salt: rest[..SALT].try_into().unwrap(),
            by_passphrase: rest[SALT..SALT + WRAPPED].try_into().unwrap(),
            by_recovery: rest[SALT + WRAPPED..].try_into().unwrap(),
        })
    }

    pub fn to_hex(&self) -> String {
        hex(&self.to_bytes())
    }

    pub fn from_hex(text: &str) -> Result<Self, Error> {
        Self::from_bytes(&unhex(text).ok_or(Error::Damaged)?)
    }
}

/// The unlocked vault. Holds keys only in memory; nothing here is ever written out unwrapped.
pub struct Vault {
    key: [u8; KEY],
    notes: [u8; KEY],
    blind: [u8; KEY],
    auth: [u8; KEY],
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Vault(..)")
    }
}

pub struct Created {
    pub vault: Vault,
    pub lock: Lock,
    /// Shown to the user once; it is the only way back in without the passphrase.
    pub recovery_key: String,
}

impl Vault {
    pub fn create(passphrase: &str, cost: Cost) -> Created {
        let key = random::<KEY>();
        let recovery = random::<KEY>();
        let vault = Self::from_key(key);
        let lock = Lock {
            cost,
            salt: random(),
            by_passphrase: [0; WRAPPED],
            by_recovery: wrap(&recovery_kek(&recovery), WRAP_AAD, &key),
        };
        let lock = vault.relock(&lock, passphrase, cost);
        Created {
            vault,
            lock,
            recovery_key: encode_recovery(&recovery),
        }
    }

    pub fn unlock(passphrase: &str, lock: &Lock) -> Result<Self, Error> {
        let kek = stretch(passphrase, &lock.salt, lock.cost)?;
        unwrap(&kek, &passphrase_aad(lock.cost, &lock.salt), &lock.by_passphrase)
            .map(Self::from_key)
            .map_err(|e| {
                if e == Error::Damaged {
                    Error::WrongPassphrase
                } else {
                    e
                }
            })
    }

    pub fn recover(recovery_key: &str, lock: &Lock) -> Result<Self, Error> {
        let recovery = decode_recovery(recovery_key).ok_or(Error::WrongRecoveryKey)?;
        unwrap(&recovery_kek(&recovery), WRAP_AAD, &lock.by_recovery)
            .map(Self::from_key)
            .map_err(|e| {
                if e == Error::Damaged {
                    Error::WrongRecoveryKey
                } else {
                    e
                }
            })
    }

    /// A copy of `lock` that opens with `passphrase`; the recovery key keeps working. `cost` is
    /// the caller's, never the stored lock's, which whoever stores it could have weakened.
    pub fn relock(&self, lock: &Lock, passphrase: &str, cost: Cost) -> Lock {
        let salt = random();
        let kek = stretch(passphrase, &salt, cost).expect("costs come from this build");
        Lock {
            cost,
            salt,
            by_passphrase: wrap(&kek, &passphrase_aad(cost, &salt), &self.key),
            by_recovery: lock.by_recovery,
        }
    }

    /// The vault key wrapped under a passkey's PRF secret, so a browser can unlock without the
    /// passphrase. Bound to `lock`'s recovery wrap, which every relock keeps, so it still opens
    /// after a passphrase change but not a different vault.
    pub fn wrap_for_passkey(&self, lock: &Lock, secret: &[u8; KEY]) -> Vec<u8> {
        seal_with(&passkey_kek(secret), &passkey_aad(lock), &self.key)
    }

    pub fn from_passkey(secret: &[u8], lock: &Lock, wrapped: &[u8]) -> Result<Self, Error> {
        let secret: &[u8; KEY] = secret.try_into().map_err(|_| Error::WrongPasskey)?;
        open_with(&passkey_kek(secret), &passkey_aad(lock), wrapped)
            .and_then(|key| key.try_into().map_err(|_| Error::Damaged))
            .map(Self::from_key)
            .map_err(|e| if e == Error::Damaged { Error::WrongPasskey } else { e })
    }

    /// The vault key itself, for the desktop's Keychain. Nothing else may store it.
    pub fn export_key(&self) -> [u8; KEY] {
        self.key
    }

    pub fn import_key(bytes: &[u8]) -> Result<Self, Error> {
        bytes.try_into().map(Self::from_key).map_err(|_| Error::Damaged)
    }

    fn from_key(key: [u8; KEY]) -> Self {
        Self {
            notes: derive(&key, b"mn notes v1", b""),
            blind: derive(&key, b"mn blind v1", b""),
            auth: derive(&key, b"mn auth v1", b""),
            key,
        }
    }

    /// Proves to the sync server that this device holds the vault, without revealing the key.
    pub fn auth_token(&self) -> String {
        hex(&self.auth)
    }

    /// A stable name for a note that reveals nothing about its id, for storing it elsewhere.
    pub fn blind(&self, id: &str) -> String {
        hex(&derive(&self.blind, b"mn note id v1", id.as_bytes())[..16])
    }

    pub fn seal(&self, context: &str, plain: &[u8]) -> Vec<u8> {
        let mut padded = Vec::with_capacity((plain.len() + 4).next_multiple_of(PAD));
        padded.extend_from_slice(&(plain.len() as u32).to_le_bytes());
        padded.extend_from_slice(plain);
        padded.resize(padded.len().next_multiple_of(PAD), 0);
        seal_with(&self.notes, context.as_bytes(), &padded)
    }

    pub fn open(&self, context: &str, sealed: &[u8]) -> Result<Vec<u8>, Error> {
        let mut padded = open_with(&self.notes, context.as_bytes(), sealed)?;
        let len = padded
            .get(..4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
            .filter(|&len| len <= padded.len() - 4)
            .ok_or(Error::Damaged)?;
        padded.truncate(4 + len);
        padded.drain(..4);
        Ok(padded)
    }

    /// Encrypts a note under its blinded id. The real id travels inside the ciphertext.
    pub fn seal_note(&self, id: &str, body: &str) -> (String, Vec<u8>) {
        let blind = self.blind(id);
        let mut plain = Vec::with_capacity(2 + id.len() + body.len());
        plain.extend_from_slice(&(id.len() as u16).to_le_bytes());
        plain.extend_from_slice(id.as_bytes());
        plain.extend_from_slice(body.as_bytes());
        let sealed = self.seal(&note_context(&blind), &plain);
        (blind, sealed)
    }

    /// Returns the note's id and body.
    pub fn open_note(&self, blind: &str, sealed: &[u8]) -> Result<(String, String), Error> {
        let plain = self.open(&note_context(blind), sealed)?;
        let id_len = plain
            .get(..2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]) as usize)
            .filter(|&n| n <= plain.len() - 2)
            .ok_or(Error::Damaged)?;
        let id = std::str::from_utf8(&plain[2..2 + id_len]).map_err(|_| Error::Damaged)?;
        let body = std::str::from_utf8(&plain[2 + id_len..]).map_err(|_| Error::Damaged)?;
        if self.blind(id) != blind {
            return Err(Error::Damaged);
        }
        Ok((id.to_owned(), body.to_owned()))
    }
}

/// A random name for this device, so the server doesn't tell it about its own changes.
pub fn device_id() -> String {
    hex(&random::<8>())
}

fn note_context(blind: &str) -> String {
    format!("note:{blind}")
}

fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    getrandom::fill(&mut out).expect("the system random source failed");
    out
}

fn derive(key: &[u8; KEY], label: &[u8], data: &[u8]) -> [u8; KEY] {
    let mut mac = Blake2bMac::<U32>::new_with_salt_and_personal(Some(key), &[], label)
        .expect("labels fit BLAKE2b's 16-byte personalization");
    mac.update(data);
    let mut out = [0; KEY];
    out.copy_from_slice(&mac.finalize_fixed());
    out
}

fn stretch(passphrase: &str, salt: &[u8; SALT], cost: Cost) -> Result<[u8; KEY], Error> {
    let params = Params::new(cost.m_kib, cost.t, cost.p, Some(KEY)).map_err(|_| Error::Damaged)?;
    let mut out = [0; KEY];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, &mut out)
        .map_err(|_| Error::Damaged)?;
    Ok(out)
}

fn recovery_kek(recovery: &[u8; KEY]) -> [u8; KEY] {
    derive(recovery, b"mn recovery v1", b"")
}

fn passkey_kek(secret: &[u8; KEY]) -> [u8; KEY] {
    derive(secret, b"mn passkey v1", b"")
}

fn passkey_aad(lock: &Lock) -> Vec<u8> {
    [PASSKEY_AAD, &lock.by_recovery[..]].concat()
}

/// Binds the stretch parameters to the wrapped key, so a lock with altered ones won't open.
fn passphrase_aad(cost: Cost, salt: &[u8; SALT]) -> Vec<u8> {
    let mut aad = WRAP_AAD.to_vec();
    aad.push(LOCK_VERSION);
    for n in [cost.m_kib, cost.t, cost.p] {
        aad.extend_from_slice(&n.to_le_bytes());
    }
    aad.extend_from_slice(salt);
    aad
}

fn wrap(kek: &[u8; KEY], aad: &[u8], key: &[u8; KEY]) -> [u8; WRAPPED] {
    seal_with(kek, aad, key)
        .try_into()
        .expect("a wrapped key has a fixed size")
}

fn unwrap(kek: &[u8; KEY], aad: &[u8], wrapped: &[u8; WRAPPED]) -> Result<[u8; KEY], Error> {
    open_with(kek, aad, wrapped)?
        .try_into()
        .map_err(|_| Error::Damaged)
}

fn seal_with(key: &[u8; KEY], aad: &[u8], plain: &[u8]) -> Vec<u8> {
    let nonce = random::<NONCE>();
    let cipher = XChaCha20Poly1305::new(&(*key).into());
    let body = cipher
        .encrypt(&XNonce::from(nonce), Payload { msg: plain, aad })
        .expect("XChaCha20-Poly1305 accepts any length we produce");
    let mut out = Vec::with_capacity(1 + NONCE + body.len());
    out.push(SEALED_VERSION);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&body);
    out
}

fn open_with(key: &[u8; KEY], aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, Error> {
    match sealed.first() {
        Some(&SEALED_VERSION) => {}
        Some(_) => return Err(Error::Unsupported),
        None => return Err(Error::Damaged),
    }
    if sealed.len() < 1 + NONCE + TAG {
        return Err(Error::Damaged);
    }
    let nonce: [u8; NONCE] = sealed[1..1 + NONCE].try_into().unwrap();
    XChaCha20Poly1305::new(&(*key).into())
        .decrypt(
            &XNonce::from(nonce),
            Payload {
                msg: &sealed[1 + NONCE..],
                aad,
            },
        )
        .map_err(|_| Error::Damaged)
}

/// Crockford base32: no I, L, O or U, so it survives being read aloud or handwritten.
const BASE32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn encode_recovery(bytes: &[u8; KEY]) -> String {
    let mut chars = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for &b in bytes {
        acc = (acc << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            chars.push(BASE32[(acc >> bits) as usize & 31]);
        }
    }
    if bits > 0 {
        chars.push(BASE32[(acc << (5 - bits)) as usize & 31]);
    }
    chars
        .chunks(4)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect::<Vec<_>>()
        .join("-")
}

fn decode_recovery(text: &str) -> Option<[u8; KEY]> {
    let mut out = Vec::with_capacity(KEY);
    let (mut acc, mut bits) = (0u32, 0);
    for c in text.chars().filter(|c| !c.is_whitespace() && *c != '-') {
        let c = match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        let value = BASE32.iter().position(|&b| b as char == c)? as u32;
        acc = (acc << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    (acc & ((1 << bits) - 1) == 0).then_some(())?;
    out.try_into().ok()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn created() -> Created {
        Vault::create("correct horse battery staple", Cost::TEST)
    }

    #[test]
    fn unlocks_with_the_passphrase_only() {
        let c = created();
        let vault = Vault::unlock("correct horse battery staple", &c.lock).unwrap();
        assert_eq!(vault.auth_token(), c.vault.auth_token());
        assert_eq!(
            Vault::unlock("wrong", &c.lock).unwrap_err(),
            Error::WrongPassphrase
        );
    }

    #[test]
    fn recovers_with_the_recovery_key() {
        let c = created();
        assert_eq!(c.recovery_key.len(), 52 + 12);
        let sloppy = c
            .recovery_key
            .to_lowercase()
            .replace('-', " ")
            .replace('0', "o");
        let vault = Vault::recover(&sloppy, &c.lock).unwrap();
        assert_eq!(vault.auth_token(), c.vault.auth_token());

        let other = created();
        assert_eq!(
            Vault::recover(&other.recovery_key, &c.lock).unwrap_err(),
            Error::WrongRecoveryKey
        );
        assert_eq!(
            Vault::recover("not a key", &c.lock).unwrap_err(),
            Error::WrongRecoveryKey
        );
    }

    #[test]
    fn relocking_changes_the_passphrase_and_keeps_recovery() {
        let c = created();
        let lock = c.vault.relock(&c.lock, "new passphrase", Cost::TEST);
        assert_eq!(
            Vault::unlock("correct horse battery staple", &lock).unwrap_err(),
            Error::WrongPassphrase
        );
        let vault = Vault::unlock("new passphrase", &lock).unwrap();
        let (blind, sealed) = c.vault.seal_note("a", "body");
        assert_eq!(vault.open_note(&blind, &sealed).unwrap().1, "body");
        assert!(Vault::recover(&c.recovery_key, &lock).is_ok());
    }

    #[test]
    fn lock_round_trips_and_rejects_garbage() {
        let c = created();
        let hex = c.lock.to_hex();
        assert_eq!(Lock::from_hex(&hex).unwrap(), c.lock);
        assert_eq!(Lock::from_hex("zz").unwrap_err(), Error::Damaged);
        assert_eq!(Lock::from_bytes(&[]).unwrap_err(), Error::Damaged);
        assert_eq!(
            Lock::from_bytes(&[9; LOCK_LEN]).unwrap_err(),
            Error::Unsupported
        );

        let mut weak = c.lock.clone();
        weak.cost.m_kib = 8;
        assert_eq!(Lock::from_bytes(&weak.to_bytes()).unwrap_err(), Error::Damaged);

        let mut greedy = c.lock.clone();
        greedy.cost.m_kib = u32::MAX;
        assert_eq!(
            Lock::from_bytes(&greedy.to_bytes()).unwrap_err(),
            Error::Damaged
        );
    }

    #[test]
    fn altered_stretch_parameters_do_not_open() {
        let c = created();
        for alter in [|l: &mut Lock| l.cost.t += 1, |l: &mut Lock| l.salt[0] ^= 1] {
            let mut lock = c.lock.clone();
            alter(&mut lock);
            let lock = Lock::from_bytes(&lock.to_bytes()).unwrap();
            let err = Vault::unlock("correct horse battery staple", &lock).unwrap_err();
            assert_eq!(err, Error::WrongPassphrase);
        }
    }

    #[test]
    fn relocking_uses_the_callers_cost_not_the_stored_one() {
        let c = created();
        let mut stored = c.lock.clone();
        stored.cost.m_kib = 65;
        let lock = c.vault.relock(&stored, "new passphrase", Cost::TEST);
        assert_eq!(lock.cost, Cost::TEST);
        assert!(Vault::unlock("new passphrase", &lock).is_ok());
    }

    #[test]
    fn notes_round_trip_under_blinded_ids() {
        let vault = created().vault;
        let (blind, sealed) = vault.seal_note("shopping-list", "# Shopping list\n- eggs\n");
        assert_eq!(blind.len(), 32);
        assert!(!blind.contains("shopping"));
        assert_eq!(blind, vault.blind("shopping-list"));
        let (id, body) = vault.open_note(&blind, &sealed).unwrap();
        assert_eq!(
            (id.as_str(), body.as_str()),
            ("shopping-list", "# Shopping list\n- eggs\n")
        );
    }

    #[test]
    fn sealing_twice_differs_and_pads_the_length() {
        let vault = created().vault;
        let a = vault.seal("x", b"short");
        let b = vault.seal("x", b"short");
        assert_ne!(a, b);
        assert_eq!(a.len(), vault.seal("x", b"a little longer").len());
        assert_eq!(a.len(), 1 + NONCE + PAD + TAG);
        assert_eq!(vault.seal("x", &[7; PAD]).len(), 1 + NONCE + 2 * PAD + TAG);
    }

    #[test]
    fn tampering_is_detected() {
        let vault = created().vault;
        let (blind, sealed) = vault.seal_note("a", "secret");
        let mut flipped = sealed.clone();
        *flipped.last_mut().unwrap() ^= 1;
        assert_eq!(
            vault.open_note(&blind, &flipped).unwrap_err(),
            Error::Damaged
        );

        let other = vault.blind("b");
        assert_eq!(
            vault.open_note(&other, &sealed).unwrap_err(),
            Error::Damaged
        );
        assert_eq!(
            vault.open_note(&blind, &sealed[..20]).unwrap_err(),
            Error::Damaged
        );

        let stranger = created().vault;
        assert_eq!(
            stranger.open_note(&blind, &sealed).unwrap_err(),
            Error::Damaged
        );

        let mut future = sealed;
        future[0] = 2;
        assert_eq!(
            vault.open_note(&blind, &future).unwrap_err(),
            Error::Unsupported
        );
    }

    #[test]
    fn empty_and_unicode_notes() {
        let vault = created().vault;
        for body in ["", "日本語 ✓ ünïcode\n"] {
            let (blind, sealed) = vault.seal_note("n", body);
            assert_eq!(vault.open_note(&blind, &sealed).unwrap().1, body);
        }
    }

    #[test]
    fn exported_keys_import_to_the_same_vault() {
        let vault = created().vault;
        let again = Vault::import_key(&vault.export_key()).unwrap();
        assert_eq!(again.auth_token(), vault.auth_token());
        assert_eq!(again.blind("a"), vault.blind("a"));
        assert_eq!(Vault::import_key(&[1, 2, 3]).unwrap_err(), Error::Damaged);
    }

    #[test]
    fn a_passkey_secret_opens_the_vault_across_relocks() {
        let c = created();
        let secret = random::<KEY>();
        let wrapped = c.vault.wrap_for_passkey(&c.lock, &secret);
        let relocked = c.vault.relock(&c.lock, "another passphrase", Cost::TEST);
        let again = Vault::from_passkey(&secret, &relocked, &wrapped).unwrap();
        assert_eq!(again.auth_token(), c.vault.auth_token());

        assert_eq!(Vault::from_passkey(&random::<KEY>(), &c.lock, &wrapped).unwrap_err(), Error::WrongPasskey);
        let other = created();
        assert_eq!(Vault::from_passkey(&secret, &other.lock, &wrapped).unwrap_err(), Error::WrongPasskey);
    }

    #[test]
    fn recovery_key_encoding_round_trips() {
        for bytes in [[0u8; KEY], [0xff; KEY], random()] {
            let text = encode_recovery(&bytes);
            assert_eq!(decode_recovery(&text), Some(bytes));
        }
        assert_eq!(decode_recovery("ABC"), None);
        assert_eq!(decode_recovery(&"U".repeat(52)), None);
    }

    #[test]
    fn hex_round_trips() {
        assert_eq!(hex(&[0, 1, 0xab]), "0001ab");
        assert_eq!(unhex("0001ab"), Some(vec![0, 1, 0xab]));
        assert_eq!(unhex("0"), None);
        assert_eq!(unhex("é0"), None);
    }

    #[test]
    fn default_cost_is_accepted_by_argon2() {
        let c = Cost::DEFAULT;
        assert!(Params::new(c.m_kib, c.t, c.p, Some(KEY)).is_ok());
    }
}
