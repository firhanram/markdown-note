//! Opening the browser's encrypted notes: what [`crate::idb`] reads before the passphrase is
//! known, and what it has to write once the vault is open (the lock, notes saved before
//! encryption existed, a welcome note).
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

use std::collections::HashSet;

use rune::time::SystemTime;

use crate::crypto::{Cost, Error, Lock, Vault};
use crate::store::{self, Loaded, Note};

/// The sealing context of the settings record.
pub const SETTINGS: &str = "settings";
/// The sealing context of the sync engine's state.
pub const SYNC: &str = "sync";
pub const MIN_PASSPHRASE: usize = 10;

#[derive(Debug, Clone, PartialEq)]
pub enum Data {
    /// Written before notes were encrypted.
    Plain(String),
    Sealed(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// The note id for a plain row, its blinded id for a sealed one.
    pub key: String,
    pub data: Data,
    pub modified: SystemTime,
}

#[derive(Debug, Default, Clone)]
pub struct Raw {
    pub lock: Option<String>,
    /// `lock` came from the sync server, not this browser: it is stored once it opens.
    pub lock_from_server: bool,
    pub notes: Vec<Row>,
    pub settings: Option<Data>,
    pub sync: Option<Vec<u8>>,
}

pub enum Opening {
    Create(String),
    Unlock(String),
    Recover { key: String, passphrase: String },
    /// A passkey's PRF secret and the vault key wrapped under it.
    Passkey { secret: Vec<u8>, wrapped: Vec<u8> },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Write {
    /// `fresh` writes only if no lock is stored yet, so two tabs can't each create a vault.
    Lock {
        hex: String,
        fresh: bool,
    },
    Note {
        key: String,
        data: Vec<u8>,
        modified: SystemTime,
    },
    Remove(String),
    Settings(Vec<u8>),
}

pub struct Opened {
    pub vault: Vault,
    /// The lock the vault opened with, as it is stored after `writes`.
    pub lock: String,
    /// The passphrase was just changed with the recovery key.
    pub relocked: bool,
    pub loaded: Loaded,
    /// To be committed together, before anything else is written under the vault.
    pub writes: Vec<Write>,
    pub recovery_key: Option<String>,
    pub problems: Vec<String>,
}

impl Raw {
    pub fn has_lock(&self) -> bool {
        self.lock.is_some()
    }

    pub fn open(&self, opening: Opening, cost: Cost) -> Result<Opened, Error> {
        let mut writes = Vec::new();
        let relocked = matches!(opening, Opening::Recover { .. });
        let (vault, recovery_key, lock) = match opening {
            Opening::Create(passphrase) => {
                let created = Vault::create(&passphrase, cost);
                let hex = created.lock.to_hex();
                writes.push(Write::Lock { hex: hex.clone(), fresh: true });
                (created.vault, Some(created.recovery_key), hex)
            }
            Opening::Unlock(passphrase) => {
                self.reopened(Vault::unlock(&passphrase, &self.lock()?)?, &mut writes)
            }
            Opening::Passkey { secret, wrapped } => {
                self.reopened(Vault::from_passkey(&secret, &self.lock()?, &wrapped)?, &mut writes)
            }
            Opening::Recover { key, passphrase } => {
                let lock = self.lock()?;
                let vault = Vault::recover(&key, &lock)?;
                let hex = vault.relock(&lock, &passphrase, cost).to_hex();
                writes.push(Write::Lock { hex: hex.clone(), fresh: self.lock_from_server });
                (vault, None, hex)
            }
        };

        let mut problems = Vec::new();
        let mut notes = Vec::new();
        let mut seen = HashSet::new();
        for row in &self.notes {
            let Data::Sealed(bytes) = &row.data else {
                continue;
            };
            match vault.open_note(&row.key, bytes) {
                Ok((id, body)) if store::valid_id(&id) => {
                    seen.insert(id.clone());
                    notes.push(Note {
                        id,
                        body,
                        modified: row.modified,
                    });
                }
                Ok(_) | Err(_) => problems.push(format!("cannot decrypt note {}", row.key)),
            }
        }
        for row in &self.notes {
            let Data::Plain(body) = &row.data else {
                continue;
            };
            if !store::valid_id(&row.key) {
                continue;
            }
            if seen.insert(row.key.clone()) {
                let (key, data) = vault.seal_note(&row.key, body);
                writes.push(Write::Note {
                    key,
                    data,
                    modified: row.modified,
                });
                notes.push(Note {
                    id: row.key.clone(),
                    body: body.clone(),
                    modified: row.modified,
                });
            }
            writes.push(Write::Remove(row.key.clone()));
        }
        if self.notes.is_empty() {
            let note = Note {
                id: store::new_id(),
                body: store::WELCOME.to_string(),
                modified: SystemTime::now(),
            };
            let (key, data) = vault.seal_note(&note.id, &note.body);
            writes.push(Write::Note {
                key,
                data,
                modified: note.modified,
            });
            notes.push(note);
        }
        notes.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| b.id.cmp(&a.id)));

        let json = match &self.settings {
            None => None,
            Some(Data::Plain(json)) => {
                writes.push(Write::Settings(vault.seal(SETTINGS, json.as_bytes())));
                Some(json.clone())
            }
            Some(Data::Sealed(bytes)) => vault
                .open(SETTINGS, bytes)
                .ok()
                .and_then(|plain| String::from_utf8(plain).ok()),
        };
        let settings = match json {
            Some(json) => store::settings_from_json(&json),
            None if self.settings.is_some() => None,
            None => Some(store::default_settings()),
        }
        .unwrap_or_else(|| {
            problems.push("saved settings are unreadable; using defaults".into());
            store::default_settings()
        });

        let sync_state = self.sync.as_ref().and_then(|bytes| {
            let state = vault.open(SYNC, bytes).ok().and_then(|plain| String::from_utf8(plain).ok());
            if state.is_none() {
                problems.push("the sync state is unreadable; syncing from scratch".into());
            }
            state
        });

        Ok(Opened {
            vault,
            lock,
            relocked,
            loaded: Loaded { notes, settings, sync_state },
            writes,
            recovery_key,
            problems,
        })
    }

    /// A vault opened with the stored lock, kept if it came from the server.
    fn reopened(&self, vault: Vault, writes: &mut Vec<Write>) -> (Vault, Option<String>, String) {
        let hex = self.lock.clone().unwrap_or_default();
        if self.lock_from_server {
            writes.push(Write::Lock { hex: hex.clone(), fresh: true });
        }
        (vault, None, hex)
    }

    fn lock(&self) -> Result<Lock, Error> {
        Lock::from_hex(self.lock.as_deref().ok_or(Error::Damaged)?)
    }
}

/// Why a passphrase can't be used, if it can't.
pub fn passphrase_problem(passphrase: &str, confirm: &str) -> Option<String> {
    if passphrase.chars().count() < MIN_PASSPHRASE {
        Some(format!("Use at least {MIN_PASSPHRASE} characters"))
    } else if passphrase != confirm {
        Some("The passphrases don't match".into())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Settings;
    use std::time::Duration;

    const PASS: &str = "a long passphrase";

    fn at(secs: u64) -> SystemTime {
        rune::time::UNIX_EPOCH + Duration::from_secs(secs)
    }

    /// What the database holds after committing `writes`.
    fn commit(mut raw: Raw, writes: &[Write]) -> Raw {
        for w in writes {
            match w {
                Write::Lock { hex, fresh } => {
                    assert!(!fresh || raw.lock.is_none());
                    raw.lock = Some(hex.clone());
                }
                Write::Note {
                    key,
                    data,
                    modified,
                } => {
                    raw.notes.retain(|r| &r.key != key);
                    raw.notes.push(Row {
                        key: key.clone(),
                        data: Data::Sealed(data.clone()),
                        modified: *modified,
                    });
                }
                Write::Remove(key) => raw.notes.retain(|r| &r.key != key),
                Write::Settings(data) => raw.settings = Some(Data::Sealed(data.clone())),
            }
        }
        raw
    }

    fn plain(id: &str, body: &str, secs: u64) -> Row {
        Row {
            key: id.into(),
            data: Data::Plain(body.into()),
            modified: at(secs),
        }
    }

    #[test]
    fn creating_an_empty_vault_adds_the_welcome_note() {
        let raw = Raw::default();
        let opened = raw.open(Opening::Create(PASS.into()), Cost::TEST).unwrap();
        assert!(opened.recovery_key.is_some());
        assert!(matches!(opened.writes[0], Write::Lock { fresh: true, .. }));
        assert_eq!(opened.loaded.notes.len(), 1);
        assert_eq!(opened.loaded.notes[0].body, store::WELCOME);

        let raw = commit(raw, &opened.writes);
        let again = raw.open(Opening::Unlock(PASS.into()), Cost::TEST).unwrap();
        assert_eq!(again.loaded.notes, opened.loaded.notes);
        assert!(again.writes.is_empty());
        assert!(again.problems.is_empty());
    }

    #[test]
    fn creating_encrypts_notes_and_settings_saved_in_the_clear() {
        let mut settings = store::default_settings();
        settings.theme = "latte".into();
        let raw = Raw {
            lock: None,
            notes: vec![plain("100", "# Old\n", 1), plain("200", "# Newer\n", 2)],
            settings: Some(Data::Plain(store::settings_to_json(&settings))),
            ..Raw::default()
        };
        let opened = raw.open(Opening::Create(PASS.into()), Cost::TEST).unwrap();
        let ids: Vec<_> = opened.loaded.notes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["200", "100"]);
        assert_eq!(opened.loaded.settings.theme, "latte");

        let stored = commit(raw, &opened.writes);
        assert!(
            stored
                .notes
                .iter()
                .all(|r| matches!(r.data, Data::Sealed(_)))
        );
        assert!(
            stored
                .notes
                .iter()
                .all(|r| r.key != "100" && r.key != "200")
        );
        assert!(matches!(stored.settings, Some(Data::Sealed(_))));

        let again = stored
            .open(Opening::Unlock(PASS.into()), Cost::TEST)
            .unwrap();
        assert_eq!(again.loaded.notes, opened.loaded.notes);
        assert_eq!(again.loaded.settings, opened.loaded.settings);
    }

    #[test]
    fn wrong_passphrase_leaves_everything_alone() {
        let raw = Raw::default();
        let raw = commit(
            raw.clone(),
            &raw.open(Opening::Create(PASS.into()), Cost::TEST)
                .unwrap()
                .writes,
        );
        let err = raw
            .open(Opening::Unlock("not the passphrase".into()), Cost::TEST)
            .err();
        assert_eq!(err, Some(Error::WrongPassphrase));
    }

    #[test]
    fn recovery_sets_a_new_passphrase() {
        let raw = Raw::default();
        let created = raw.open(Opening::Create(PASS.into()), Cost::TEST).unwrap();
        let raw = commit(raw, &created.writes);
        let key = created.recovery_key.unwrap();

        let wrong = Opening::Recover {
            key: "0000".into(),
            passphrase: "new one here".into(),
        };
        assert_eq!(
            raw.open(wrong, Cost::TEST).err(),
            Some(Error::WrongRecoveryKey)
        );

        let opening = Opening::Recover {
            key,
            passphrase: "new one here".into(),
        };
        let recovered = raw.open(opening, Cost::TEST).unwrap();
        assert!(matches!(
            recovered.writes[..],
            [Write::Lock { fresh: false, .. }]
        ));
        let raw = commit(raw, &recovered.writes);
        assert!(raw.open(Opening::Unlock(PASS.into()), Cost::TEST).is_err());
        let again = raw
            .open(Opening::Unlock("new one here".into()), Cost::TEST)
            .unwrap();
        assert_eq!(again.loaded.notes, created.loaded.notes);
    }

    #[test]
    fn damaged_rows_are_reported_and_kept() {
        let raw = Raw {
            notes: vec![plain("100", "# Note\n", 1)],
            ..Raw::default()
        };
        let created = raw.open(Opening::Create(PASS.into()), Cost::TEST).unwrap();
        let mut raw = commit(raw, &created.writes);
        if let Data::Sealed(bytes) = &mut raw.notes[0].data {
            *bytes.last_mut().unwrap() ^= 1;
        }
        raw.settings = Some(Data::Sealed(vec![1, 2, 3]));
        let opened = raw.open(Opening::Unlock(PASS.into()), Cost::TEST).unwrap();
        assert!(opened.loaded.notes.is_empty());
        assert_eq!(
            opened.loaded.settings,
            Settings {
                ..store::default_settings()
            }
        );
        assert_eq!(opened.problems.len(), 2);
        assert!(
            opened.writes.is_empty(),
            "nothing overwrites what couldn't be read"
        );
    }

    #[test]
    fn a_plain_copy_of_a_sealed_note_is_dropped() {
        let raw = Raw {
            notes: vec![plain("100", "# Sealed\n", 1)],
            ..Raw::default()
        };
        let created = raw.open(Opening::Create(PASS.into()), Cost::TEST).unwrap();
        let mut raw = commit(raw, &created.writes);
        raw.notes.push(plain("100", "# Stale plain copy\n", 0));
        let opened = raw.open(Opening::Unlock(PASS.into()), Cost::TEST).unwrap();
        assert_eq!(opened.loaded.notes.len(), 1);
        assert_eq!(opened.loaded.notes[0].body, "# Sealed\n");
        assert_eq!(opened.writes, [Write::Remove("100".into())]);
    }

    #[test]
    fn a_lock_from_the_server_is_kept_once_it_opens() {
        let home = Raw::default();
        let created = home.open(Opening::Create(PASS.into()), Cost::TEST).unwrap();
        let fresh = Raw { lock: Some(created.lock.clone()), lock_from_server: true, ..Raw::default() };
        assert_eq!(fresh.open(Opening::Unlock("not it".into()), Cost::TEST).err(), Some(Error::WrongPassphrase));
        let joined = fresh.open(Opening::Unlock(PASS.into()), Cost::TEST).unwrap();
        assert_eq!(joined.vault.auth_token(), created.vault.auth_token());
        assert!(matches!(&joined.writes[0], Write::Lock { hex, fresh: true } if *hex == created.lock));
        assert!(!joined.relocked);
    }

    #[test]
    fn a_passkey_opens_the_vault() {
        let created = Raw::default().open(Opening::Create(PASS.into()), Cost::TEST).unwrap();
        let raw = commit(Raw::default(), &created.writes);
        let opened = raw.open(Opening::Unlock(PASS.into()), Cost::TEST).unwrap();
        let lock = Lock::from_hex(&opened.lock).unwrap();
        let secret = [7u8; crate::crypto::KEY];
        let wrapped = opened.vault.wrap_for_passkey(&lock, &secret);
        let again = raw
            .open(Opening::Passkey { secret: secret.to_vec(), wrapped: wrapped.clone() }, Cost::TEST)
            .unwrap();
        assert_eq!(again.vault.auth_token(), opened.vault.auth_token());
        assert_eq!(again.loaded.notes.len(), opened.loaded.notes.len());
        let wrong = raw.open(Opening::Passkey { secret: vec![8; crate::crypto::KEY], wrapped }, Cost::TEST);
        assert_eq!(wrong.err(), Some(Error::WrongPasskey));
    }

    #[test]
    fn sync_state_is_sealed_and_opens_with_the_vault() {
        let raw = Raw::default();
        let created = raw.open(Opening::Create(PASS.into()), Cost::TEST).unwrap();
        let mut raw = commit(raw, &created.writes);
        raw.sync = Some(created.vault.seal(SYNC, b"{\"state\":1}"));
        let opened = raw.open(Opening::Unlock(PASS.into()), Cost::TEST).unwrap();
        assert_eq!(opened.loaded.sync_state.as_deref(), Some("{\"state\":1}"));
        raw.sync = Some(vec![1, 2, 3]);
        let opened = raw.open(Opening::Unlock(PASS.into()), Cost::TEST).unwrap();
        assert_eq!(opened.loaded.sync_state, None);
        assert_eq!(opened.problems.len(), 1);
    }

    #[test]
    fn passphrase_rules() {
        assert!(passphrase_problem("short", "short").is_some());
        assert!(passphrase_problem("long enough!", "long enough?").is_some());
        assert_eq!(passphrase_problem("long enough!", "long enough!"), None);
    }
}
