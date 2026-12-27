//! Unlocking the browser's notes with Touch ID: a platform passkey whose WebAuthn PRF output
//! wraps the vault key ([`crate::crypto::Vault::wrap_for_passkey`]). The browser stores only the
//! credential id, the PRF salt and the wrapped key; the secret comes back from the authenticator
//! after each successful Touch ID check.

use std::cell::RefCell;
use std::rc::Rc;

use js_sys::Uint8Array;
use rune::Waker;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(inline_js = r#"
const TIMEOUT = 60000;

function random(n) {
    return crypto.getRandomValues(new Uint8Array(n));
}

function base64url(bytes) {
    let s = '';
    for (const b of bytes) s += String.fromCharCode(b);
    return btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

function secretOf(cred) {
    const first = cred?.getClientExtensionResults?.()?.prf?.results?.first;
    return first ? new Uint8Array(first) : null;
}

// NotAllowedError covers a dismissed prompt, a timeout and a call made without a user gesture:
// none of them is worth an error message.
function failure(e) {
    if (e?.name === 'NotAllowedError' || e?.name === 'AbortError') return ['cancel', null, null, null];
    return ['error', null, null, String(e?.message ?? e)];
}

async function assertion(id, salt) {
    const cred = await navigator.credentials.get({
        publicKey: {
            challenge: random(32),
            allowCredentials: [{ type: 'public-key', id }],
            userVerification: 'required',
            timeout: TIMEOUT,
            extensions: { prf: { eval: { first: salt } } },
        },
    });
    return secretOf(cred);
}

export async function mnPasskeyAvailable(done) {
    let ok = false;
    try {
        if (window.PublicKeyCredential && navigator.credentials) {
            const caps = await PublicKeyCredential.getClientCapabilities?.();
            if (caps && caps['extension:prf'] === false) ok = false;
            else if (caps && 'userVerifyingPlatformAuthenticator' in caps) ok = !!caps.userVerifyingPlatformAuthenticator;
            else ok = await PublicKeyCredential.isUserVerifyingPlatformAuthenticatorAvailable();
        }
    } catch {
        ok = false;
    }
    done(ok);
}

export async function mnPasskeyCreate(salt, done) {
    let out;
    try {
        const cred = await navigator.credentials.create({
            publicKey: {
                rp: { name: 'Markdown Note' },
                user: { id: random(16), name: `Notes on ${location.hostname}`, displayName: 'Markdown Note' },
                challenge: random(32),
                pubKeyCredParams: [{ type: 'public-key', alg: -7 }, { type: 'public-key', alg: -257 }],
                authenticatorSelection: {
                    authenticatorAttachment: 'platform',
                    residentKey: 'preferred',
                    userVerification: 'required',
                },
                timeout: TIMEOUT,
                extensions: { prf: { eval: { first: salt } } },
            },
        });
        const id = new Uint8Array(cred.rawId);
        const prf = cred.getClientExtensionResults?.()?.prf;
        let secret = secretOf(cred);
        if (!secret && !prf?.enabled) {
            mnPasskeyForget(id);
            out = ['unsupported', null, null, null];
        } else if (secret) {
            out = ['ok', id, secret, null];
        } else {
            // Some authenticators only evaluate the PRF when signing in, which takes a second
            // prompt; a browser that wants a fresh gesture for it gets a button to press.
            try {
                secret = await assertion(id, salt);
                out = secret ? ['ok', id, secret, null] : ['unsupported', null, null, null];
            } catch (e) {
                out = failure(e);
                if (out[0] === 'cancel') out = ['confirm', id, null, null];
            }
        }
    } catch (e) {
        out = failure(e);
    }
    done(...out);
}

export async function mnPasskeyGet(id, salt, done) {
    let out;
    try {
        const secret = await assertion(id, salt);
        out = secret ? ['ok', id, secret, null] : ['unsupported', null, null, null];
    } catch (e) {
        out = failure(e);
    }
    done(...out);
}

// Asks the passkey provider to delete a passkey nothing will use again, where it can.
export function mnPasskeyForget(id) {
    try {
        PublicKeyCredential.signalUnknownCredential?.({ rpId: location.hostname, credentialId: base64url(id) })
            ?.catch?.(() => {});
    } catch {}
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = mnPasskeyAvailable)]
    fn js_available(done: JsValue);
    #[wasm_bindgen(js_name = mnPasskeyCreate)]
    fn js_create(salt: Uint8Array, done: JsValue);
    #[wasm_bindgen(js_name = mnPasskeyGet)]
    fn js_get(id: Uint8Array, salt: Uint8Array, done: JsValue);
    #[wasm_bindgen(js_name = mnPasskeyForget)]
    fn js_forget(id: Uint8Array);
}

/// What this browser keeps to unlock with its passkey.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub id: Vec<u8>,
    pub salt: Vec<u8>,
    pub wrapped: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Secret { id: Vec<u8>, secret: Vec<u8> },
    /// The passkey was made, but reading its secret needs another press.
    Confirm { id: Vec<u8> },
    Cancelled,
    /// The browser or passkey provider has no PRF support.
    Unsupported,
    Failed(String),
}

/// A WebAuthn call in flight; its outcome lands here and wakes the app.
pub struct Request {
    slot: Rc<RefCell<Option<Outcome>>>,
}

impl Request {
    pub fn take(&self) -> Option<Outcome> {
        self.slot.borrow_mut().take()
    }
}

fn bytes(value: &JsValue) -> Vec<u8> {
    value.dyn_ref::<Uint8Array>().map(Uint8Array::to_vec).unwrap_or_default()
}

fn request(waker: Waker, call: impl FnOnce(JsValue)) -> Request {
    let slot = Rc::new(RefCell::new(None));
    let landed = slot.clone();
    let done = Closure::once_into_js(move |kind: JsValue, id: JsValue, secret: JsValue, message: JsValue| {
        let outcome = match kind.as_string().as_deref() {
            Some("ok") => Outcome::Secret { id: bytes(&id), secret: bytes(&secret) },
            Some("confirm") => Outcome::Confirm { id: bytes(&id) },
            Some("cancel") => Outcome::Cancelled,
            Some("unsupported") => Outcome::Unsupported,
            _ => Outcome::Failed(message.as_string().unwrap_or_default()),
        };
        *landed.borrow_mut() = Some(outcome);
        waker();
    });
    call(done);
    Request { slot }
}

/// Makes a passkey and reads its secret for `salt`. Call from a press handler: browsers want a
/// user gesture.
pub fn create(salt: &[u8], waker: Waker) -> Request {
    request(waker, |done| js_create(Uint8Array::from(salt), done))
}

pub fn get(id: &[u8], salt: &[u8], waker: Waker) -> Request {
    request(waker, |done| js_get(Uint8Array::from(id), Uint8Array::from(salt), done))
}

pub fn forget(id: &[u8]) {
    js_forget(Uint8Array::from(id));
}

/// Whether this browser has a platform authenticator, answered into the returned slot.
pub fn probe(waker: Waker) -> Rc<RefCell<Option<bool>>> {
    let slot = Rc::new(RefCell::new(None));
    let landed = slot.clone();
    let done = Closure::once_into_js(move |ok: JsValue| {
        *landed.borrow_mut() = Some(ok.as_bool() == Some(true));
        waker();
    });
    js_available(done);
    slot
}

pub fn new_salt() -> Vec<u8> {
    let mut salt = vec![0; 32];
    getrandom::fill(&mut salt).expect("the system random source failed");
    salt
}

/// The passkey work in progress, for the unlock screen and the command palette.
#[derive(Default)]
pub struct Passkey {
    /// `None` until the browser answers whether it can make one.
    pub available: Option<bool>,
    probe: Option<Rc<RefCell<Option<bool>>>>,
    pending: Option<(Purpose, Request)>,
    /// A passkey made whose secret is still to be read, with its salt.
    pub unconfirmed: Option<(Vec<u8>, Vec<u8>)>,
    /// Set once the unlock screen has asked for Touch ID by itself.
    pub tried: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    Unlock,
    Enroll { salt: Vec<u8> },
}

impl Passkey {
    pub fn busy(&self) -> Option<&Purpose> {
        self.pending.as_ref().map(|(p, _)| p)
    }

    pub fn start(&mut self, purpose: Purpose, request: Request) {
        self.pending = Some((purpose, request));
    }

    pub fn probe(&mut self, waker: Waker) {
        if self.available.is_none() && self.probe.is_none() {
            self.probe = Some(probe(waker));
        }
    }

    /// The finished call, if one landed; and whether the probe answered.
    pub fn take(&mut self) -> (Option<(Purpose, Outcome)>, bool) {
        let mut probed = false;
        if let Some(answer) = self.probe.as_ref().and_then(|p| *p.borrow()) {
            self.available = Some(answer);
            self.probe = None;
            probed = true;
        }
        let landed = self.pending.as_ref().and_then(|(_, r)| r.take());
        let done = landed.map(|outcome| (self.pending.take().unwrap().0, outcome));
        (done, probed)
    }
}
