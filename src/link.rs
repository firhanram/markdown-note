//! Linking the desktop app to a sync server: it joins the vault the browser version created,
//! unlocking the server's lock with the passphrase once, then keeps the vault key in the
//! Keychain so the passphrase is never asked again.

use std::sync::{Arc, Mutex};

use rune::credentials::Credentials;
use rune::{TextEdit, Waker};

use crate::crypto::{Error, Lock, Vault};
use crate::net::Access;

const SERVICE: &str = "dev.markdown-note.sync";
/// Set up by hand, not by the app: the Cloudflare Access service token for the server, with the
/// client ID as the account and the client secret as the password.
pub const ACCESS: &str = "dev.markdown-note.access";

/// Work done off the UI thread: Argon2id, the network and the Keychain all block.
pub struct Job<T> {
    slot: Arc<Mutex<Option<T>>>,
}

impl<T: Send + 'static> Job<T> {
    pub fn spawn(waker: Waker, work: impl FnOnce() -> T + Send + 'static) -> Job<T> {
        let slot = Arc::new(Mutex::new(None));
        let out = slot.clone();
        std::thread::spawn(move || {
            let result = work();
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
            waker();
        });
        Job { slot }
    }

    pub fn take(&self) -> Option<T> {
        self.slot.try_lock().ok()?.take()
    }
}

pub enum Done {
    /// Linked: the server's URL and its vault.
    Linked(String, Vault, Option<Access>),
    /// The vault key stored for the linked server, read back at launch.
    Loaded(Vault, Option<Access>),
    Failed(String),
}

/// The settings window's sync form.
pub struct Link {
    pub url: TextEdit,
    pub pass: TextEdit,
    pub error: Option<String>,
    job: Option<Job<Done>>,
    /// The Keychain was asked for the linked server's key this launch.
    pub loading: bool,
}

impl Default for Link {
    fn default() -> Self {
        let mut pass = TextEdit::new("");
        pass.set_secure(true);
        Link { url: TextEdit::new(""), pass, error: None, job: None, loading: false }
    }
}

impl Link {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn take(&mut self) -> Option<Done> {
        let done = self.job.as_ref()?.take()?;
        self.job = None;
        Some(done)
    }

    /// Joins the vault on the server typed into the form.
    pub fn connect(&mut self, waker: Waker) {
        if self.busy() {
            return;
        }
        let url = match normalize(&self.url.text) {
            Ok(url) => url,
            Err(e) => return self.error = Some(e),
        };
        if self.pass.text.is_empty() {
            self.error = Some("Enter the passphrase you chose in the browser".into());
            return;
        }
        self.error = None;
        let passphrase = std::mem::take(&mut self.pass.text);
        self.pass = Link::default().pass;
        self.job = Some(Job::spawn(waker, move || match join(&url, &passphrase) {
            Ok((vault, access)) => Done::Linked(url, vault, access),
            Err(e) => Done::Failed(e),
        }));
    }

    /// Reads the key of the server linked before.
    pub fn load(&mut self, url: &str, waker: Waker) {
        if self.loading || self.busy() {
            return;
        }
        self.loading = true;
        let url = url.to_owned();
        self.job = Some(Job::spawn(waker, move || match load_key(&url) {
            Ok((vault, access)) => Done::Loaded(vault, access),
            Err(e) => Done::Failed(e),
        }));
    }
}

/// The server's origin, as `https://host[:port]` without a trailing slash.
pub fn normalize(text: &str) -> Result<String, String> {
    let url = text.trim().trim_end_matches('/');
    let url = if url.contains("://") { url.to_owned() } else { format!("https://{url}") };
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"));
    match rest {
        Some(host) if !host.is_empty() && !host.contains(['/', '?', '#', ' ']) => Ok(url),
        _ => Err("Enter the address of the web version, like notes.example.workers.dev".into()),
    }
}

fn access() -> Result<Option<Access>, String> {
    let found = Credentials::system()
        .read(ACCESS)
        .map_err(|e| format!("Couldn't read the Cloudflare Access token from the Keychain: {e}"))?;
    let Some(c) = found else { return Ok(None) };
    let secret = String::from_utf8(c.secret().to_vec()).map_err(|_| format!("The Keychain item \"{ACCESS}\" isn't text"))?;
    Ok(Some(Access { id: c.account().to_owned(), secret }))
}

fn join(url: &str, passphrase: &str) -> Result<(Vault, Option<Access>), String> {
    let access = access()?;
    let lock = crate::net::fetch_lock(url, access.as_ref())?
        .ok_or("This server has no notes yet. Open it in a browser and choose a passphrase there first.")?;
    let lock = Lock::from_hex(&lock).map_err(|e| e.to_string())?;
    let vault = Vault::unlock(passphrase, &lock).map_err(|e| match e {
        Error::WrongPassphrase => "That passphrase doesn't open the notes on this server".to_owned(),
        e => e.to_string(),
    })?;
    Credentials::system()
        .write(SERVICE, url, &vault.export_key())
        .map_err(|e| format!("Couldn't save the key in the Keychain: {e}"))?;
    Ok((vault, access))
}

fn load_key(url: &str) -> Result<(Vault, Option<Access>), String> {
    let found = Credentials::system()
        .read(SERVICE)
        .map_err(|e| format!("Couldn't read the sync key from the Keychain: {e}"))?;
    match found {
        Some(c) if c.account() == url => Ok((Vault::import_key(c.secret()).map_err(|e| e.to_string())?, access()?)),
        _ => Err("The sync key is missing from the Keychain. Turn sync off and on again.".into()),
    }
}

/// Removes the stored key; the notes on this Mac stay.
pub fn forget(waker: Waker) {
    Job::spawn(waker, || {
        if let Err(e) = Credentials::system().delete(SERVICE) {
            eprintln!("markdown-note: cannot remove the sync key: {e}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_addresses_are_normalized() {
        assert_eq!(normalize(" notes.example.workers.dev/ ").unwrap(), "https://notes.example.workers.dev");
        assert_eq!(normalize("http://127.0.0.1:8787").unwrap(), "http://127.0.0.1:8787");
        assert!(normalize("").is_err());
        assert!(normalize("https://host/path").is_err());
        assert!(normalize("ftp://host").is_err());
    }
}
