//! Moving [`crate::remote`]'s requests to the sync server and back, and hearing from its socket
//! when another device changed something. On the desktop each runs on a thread of its own; in a
//! browser, `fetch` and `WebSocket` do it. Everything here is already sealed.

/// One request; a [`Transport`] carries one at a time.
pub enum Call {
    GetLock,
    PutLock(String),
    Sync(String),
}

/// The status and body of the reply, or why there was none.
pub type Answer = Result<(u16, String), String>;

/// A Cloudflare Access service token, which lets the desktop app past the sign-in page that
/// guards the server. A browser signs in itself and needs none.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub struct Access {
    pub id: String,
    pub secret: String,
}

/// Cloudflare Access turned the request away before it reached the sync server: it redirects to
/// its sign-in page, or answers 401 to a wrong service token. The server's own 401 is JSON, and
/// its only 403 is its own check of what Access signed.
pub fn turned_away(status: u16, body: &str) -> bool {
    let json = matches!(crate::store::parse_json(body), Some(crate::store::Json::Obj(_)));
    (300..400).contains(&status) || status == 403 || (status == 401 && !json)
}

#[cfg(not(target_arch = "wasm32"))]
pub use desktop::*;
#[cfg(target_arch = "wasm32")]
pub use web::*;

#[cfg(not(target_arch = "wasm32"))]
mod desktop {
    use std::io::ErrorKind;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Arc, Mutex, Once};
    use std::time::{Duration, Instant};

    use rune::Waker;
    use tungstenite::client::IntoClientRequest;
    use tungstenite::stream::MaybeTlsStream;
    use tungstenite::{Message, WebSocket};

    use super::{Access, Answer, Call};

    const TIMEOUT: Duration = Duration::from_secs(30);
    /// Under the idle timeouts of proxies and Cloudflare's edge; the server answers without waking.
    const PING: Duration = Duration::from_secs(40);
    const RECONNECT_MAX: Duration = Duration::from_secs(120);
    const BODY_LIMIT: u64 = 64 * 1024 * 1024;

    /// ureq and tungstenite both use the process's rustls provider.
    pub fn tls() {
        static PROVIDER: Once = Once::new();
        // ring rather than the default aws-lc-rs, which needs a C toolchain and CMake to build.
        #[allow(deprecated)]
        PROVIDER.call_once(|| {
            let _ = rustls::crypto::ring::default_provider().install_default();
        });
    }

    fn agent() -> ureq::Agent {
        tls();
        ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .http_status_as_error(false)
            .max_redirects(0)
            .user_agent("markdown-note")
            .build()
            .into()
    }

    fn through<B>(req: ureq::RequestBuilder<B>, access: Option<&Access>) -> ureq::RequestBuilder<B> {
        match access {
            Some(a) => req.header("cf-access-client-id", &a.id).header("cf-access-client-secret", &a.secret),
            None => req,
        }
    }

    fn read(mut res: ureq::http::Response<ureq::Body>) -> Answer {
        let status = res.status().as_u16();
        let body = res
            .body_mut()
            .with_config()
            .limit(BODY_LIMIT)
            .read_to_string()
            .map_err(|e| e.to_string())?;
        Ok((status, body))
    }

    /// `GET {base}/api/lock`, for joining a vault before any key is known.
    pub fn fetch_lock(base: &str, access: Option<&Access>) -> Result<Option<String>, String> {
        let res = through(agent().get(format!("{base}/api/lock")), access).call().map_err(|e| e.to_string())?;
        let (status, text) = read(res)?;
        if super::turned_away(status, &text) {
            return Err(match access {
                None => format!(
                    "This server is behind Cloudflare Access. Save a service token for it in the Keychain as \"{}\" (the client ID as the account, the secret as the password), then try again.",
                    crate::link::ACCESS
                ),
                Some(_) => format!("Cloudflare Access refused the service token in the Keychain item \"{}\".", crate::link::ACCESS),
            });
        }
        if status != 200 {
            return Err(format!("the server answered {status}; is this a Markdown Note sync server?"));
        }
        match crate::store::parse_json(&text) {
            Some(crate::store::Json::Obj(fields)) => Ok(fields.into_iter().find_map(|(k, v)| match (k.as_str(), v) {
                ("lock", crate::store::Json::Str(lock)) => Some(lock),
                _ => None,
            })),
            _ => Err("the server's reply is not JSON; is this a Markdown Note sync server?".into()),
        }
    }

    pub struct Transport {
        calls: Sender<Call>,
        answer: Arc<Mutex<Option<Answer>>>,
        nudge: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
    }

    impl Transport {
        pub fn start(base: &str, access: Option<Access>, token: &str, device: &str, waker: Waker) -> Transport {
            let access = access.map(Arc::new);
            let (calls, rx) = mpsc::channel();
            let answer = Arc::new(Mutex::new(None));
            let nudge = Arc::new(AtomicBool::new(false));
            let stop = Arc::new(AtomicBool::new(false));
            let http = Http {
                base: base.to_owned(),
                token: token.to_owned(),
                device: device.to_owned(),
                access: access.clone(),
                answer: answer.clone(),
                waker: waker.clone(),
            };
            let spawned = std::thread::Builder::new().name("markdown-note-sync".into()).spawn(move || http.run(rx));
            if let Err(e) = spawned {
                *answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(Err(e.to_string()));
            }
            let socket = Socket {
                url: socket_url(base, device),
                token: token.to_owned(),
                access,
                nudge: nudge.clone(),
                stop: stop.clone(),
                waker,
            };
            let _ = std::thread::Builder::new().name("markdown-note-socket".into()).spawn(move || socket.run());
            Transport { calls, answer, nudge, stop }
        }

        pub fn send(&self, call: Call) {
            if self.calls.send(call).is_err() {
                *self.answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(Err("the sync thread stopped".into()));
            }
        }

        pub fn take(&self) -> Option<Answer> {
            self.answer.lock().unwrap_or_else(|e| e.into_inner()).take()
        }

        pub fn take_nudge(&self) -> bool {
            self.nudge.swap(false, Ordering::AcqRel)
        }
    }

    impl Drop for Transport {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
        }
    }

    struct Http {
        base: String,
        token: String,
        device: String,
        access: Option<Arc<Access>>,
        answer: Arc<Mutex<Option<Answer>>>,
        waker: Waker,
    }

    impl Http {
        fn run(self, calls: Receiver<Call>) {
            let agent = agent();
            let auth = format!("Bearer {}", self.token);
            let access = self.access.as_deref();
            while let Ok(call) = calls.recv() {
                let sent = match call {
                    Call::GetLock => through(agent.get(format!("{}/api/lock", self.base)), access).call(),
                    Call::PutLock(body) => through(agent.put(format!("{}/api/lock", self.base)), access)
                        .header("authorization", &auth)
                        .content_type("application/json")
                        .send(body),
                    Call::Sync(body) => through(agent.post(format!("{}/api/sync", self.base)), access)
                        .header("authorization", &auth)
                        .header("x-device", &self.device)
                        .content_type("application/json")
                        .send(body),
                };
                let answer = sent.map_err(|e| e.to_string()).and_then(read);
                *self.answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(answer);
                (self.waker)();
            }
        }
    }

    fn socket_url(base: &str, device: &str) -> String {
        let rest = base.strip_prefix("https://").map(|r| format!("wss://{r}"));
        let url = rest.or_else(|| base.strip_prefix("http://").map(|r| format!("ws://{r}"))).unwrap_or_default();
        format!("{url}/api/ws?device={device}")
    }

    struct Socket {
        url: String,
        token: String,
        access: Option<Arc<Access>>,
        nudge: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
        waker: Waker,
    }

    impl Socket {
        fn stopped(&self) -> bool {
            self.stop.load(Ordering::Acquire)
        }

        fn run(self) {
            tls();
            let mut wait = Duration::from_secs(2);
            while !self.stopped() {
                let began = Instant::now();
                if let Err(e) = self.listen() {
                    eprintln!("markdown-note: sync socket: {e}");
                }
                if began.elapsed() > Duration::from_secs(60) {
                    wait = Duration::from_secs(2);
                }
                let until = Instant::now() + wait;
                while Instant::now() < until && !self.stopped() {
                    std::thread::sleep(Duration::from_millis(250));
                }
                wait = (wait * 2).min(RECONNECT_MAX);
            }
        }

        fn listen(&self) -> Result<(), String> {
            let mut request = self.url.as_str().into_client_request().map_err(|e| e.to_string())?;
            let auth = format!("Bearer {}", self.token).parse().map_err(|_| "bad token")?;
            let headers = request.headers_mut();
            headers.insert("authorization", auth);
            if let Some(a) = &self.access {
                headers.insert("cf-access-client-id", a.id.parse().map_err(|_| "bad Access client ID")?);
                headers.insert("cf-access-client-secret", a.secret.parse().map_err(|_| "bad Access client secret")?);
            }
            let (mut ws, _) = tungstenite::connect(request).map_err(|e| e.to_string())?;
            set_timeout(&ws, Duration::from_secs(1))?;
            let mut pinged = Instant::now();
            while !self.stopped() {
                match ws.read() {
                    Ok(Message::Text(text)) if text.as_str() != "pong" => {
                        self.nudge.store(true, Ordering::Release);
                        (self.waker)();
                    }
                    Ok(Message::Close(_)) => return Ok(()),
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                    Err(e) => return Err(e.to_string()),
                }
                if pinged.elapsed() >= PING {
                    ws.send(Message::text("ping")).map_err(|e| e.to_string())?;
                    pinged = Instant::now();
                }
            }
            let _ = ws.close(None);
            Ok(())
        }
    }

    /// Lets a blocked read come back now and then, to ping and to notice a stop.
    fn set_timeout(ws: &WebSocket<MaybeTlsStream<std::net::TcpStream>>, t: Duration) -> Result<(), String> {
        let tcp = match ws.get_ref() {
            MaybeTlsStream::Plain(s) => s,
            MaybeTlsStream::Rustls(s) => s.get_ref(),
            _ => return Ok(()),
        };
        tcp.set_read_timeout(Some(t)).map_err(|e| e.to_string())
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use rune::Waker;
    use wasm_bindgen::prelude::*;

    use super::{Access, Answer, Call};

    #[wasm_bindgen(inline_js = r#"
let token = '';
let device = '';
let wake = null;
let socket = null;
let retry = 2000;
let pinger = null;

function connect() {
    if (!wake) return;
    const scheme = location.protocol === 'https:' ? 'wss:' : 'ws:';
    let ws;
    try {
        ws = new WebSocket(`${scheme}//${location.host}/api/ws?device=${device}`, ['mn-sync', 'bearer.' + token]);
    } catch (e) {
        return setTimeout(connect, retry);
    }
    socket = ws;
    ws.onopen = () => { retry = 2000; };
    ws.onmessage = e => { if (e.data !== 'pong') wake(); };
    ws.onclose = () => {
        if (socket !== ws) return;
        socket = null;
        setTimeout(connect, retry);
        retry = Math.min(retry * 2, 120000);
    };
}

export function mnSyncStart(t, d, w) {
    token = t;
    device = d;
    wake = w;
    connect();
    pinger = setInterval(() => { if (socket?.readyState === 1) socket.send('ping'); }, 40000);
    document.addEventListener('visibilitychange', () => { if (!document.hidden) wake?.(); });
    addEventListener('online', () => wake?.());
}

export function mnSyncCall(method, path, body, auth, done) {
    const headers = { 'content-type': 'application/json' };
    if (auth) {
        headers.authorization = 'Bearer ' + token;
        headers['x-device'] = device;
    }
    // Access sends a page whose sign-in ran out to its login; following that from fetch only fails.
    fetch(path, { method, headers, body: body ?? undefined, cache: 'no-store', redirect: 'manual' }).then(
        async r => r.type === 'opaqueredirect' ? done(302, '', null) : done(r.status, await r.text(), null),
        e => done(0, '', String(e?.message ?? e)),
    );
}
"#)]
    extern "C" {
        #[wasm_bindgen(js_name = mnSyncStart)]
        fn js_start(token: &str, device: &str, wake: JsValue);
        #[wasm_bindgen(js_name = mnSyncCall)]
        fn js_call(method: &str, path: &str, body: Option<String>, auth: bool, done: JsValue);
    }

    pub struct Transport {
        answer: Rc<RefCell<Option<Answer>>>,
        nudge: Rc<Cell<bool>>,
        waker: Waker,
    }

    impl Transport {
        /// The page talks to its own origin, behind the sign-in it was loaded with, so `base` and
        /// `access` are ignored.
        pub fn start(_base: &str, _access: Option<Access>, token: &str, device: &str, waker: Waker) -> Transport {
            let nudge = Rc::new(Cell::new(false));
            let (n, w) = (nudge.clone(), waker.clone());
            let wake = Closure::<dyn Fn()>::new(move || {
                n.set(true);
                w();
            });
            js_start(token, device, wake.into_js_value());
            Transport { answer: Rc::new(RefCell::new(None)), nudge, waker }
        }

        pub fn send(&self, call: Call) {
            let (method, path, body, auth) = match call {
                Call::GetLock => ("GET", "/api/lock", None, false),
                Call::PutLock(body) => ("PUT", "/api/lock", Some(body), true),
                Call::Sync(body) => ("POST", "/api/sync", Some(body), true),
            };
            let (slot, waker) = (self.answer.clone(), self.waker.clone());
            let done = Closure::once_into_js(move |status: JsValue, text: JsValue, error: JsValue| {
                *slot.borrow_mut() = Some(match error.as_string() {
                    Some(e) => Err(e),
                    None => Ok((status.as_f64().unwrap_or(0.0) as u16, text.as_string().unwrap_or_default())),
                });
                waker();
            });
            js_call(method, path, body, auth, done);
        }

        pub fn take(&self) -> Option<Answer> {
            self.answer.borrow_mut().take()
        }

        pub fn take_nudge(&self) -> bool {
            self.nudge.replace(false)
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn access_refusals_are_told_apart_from_the_servers_own() {
        assert!(turned_away(302, ""));
        assert!(turned_away(401, "<html>Forbidden</html>"));
        assert!(turned_away(403, r#"{"error":"not signed in through Cloudflare Access"}"#));
        assert!(!turned_away(401, r#"{"error":"wrong token"}"#));
        assert!(!turned_away(200, "{}"));
        assert!(!turned_away(409, r#"{"error":"no vault"}"#));
    }

    /// Answers each connection with `reply` and hands back the requests it read.
    fn serve(reply: &'static str, times: usize) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            (0..times)
                .map(|_| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut buf = [0; 4096];
                    let n = stream.read(&mut buf).unwrap();
                    stream.write_all(reply.as_bytes()).unwrap();
                    String::from_utf8_lossy(&buf[..n]).into_owned()
                })
                .collect()
        });
        (base, handle)
    }

    #[test]
    fn a_sign_in_redirect_asks_for_the_service_token_instead_of_being_followed() {
        let (base, server) = serve("HTTP/1.1 302 Found\r\nlocation: https://team.cloudflareaccess.com/login\r\ncontent-length: 0\r\nconnection: close\r\n\r\n", 1);
        let err = fetch_lock(&base, None).unwrap_err();
        assert!(err.contains("behind Cloudflare Access"), "{err}");
        server.join().unwrap();
    }

    #[test]
    fn the_service_token_goes_with_the_request() {
        let body = r#"{"lock":null,"epoch":null}"#;
        let reply: &'static str = Box::leak(
            format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len())
                .into_boxed_str(),
        );
        let (base, server) = serve(reply, 1);
        let access = Access { id: "client.access".into(), secret: "shh".into() };
        assert_eq!(fetch_lock(&base, Some(&access)).unwrap(), None);
        let request = server.join().unwrap().remove(0).to_ascii_lowercase();
        assert!(request.contains("cf-access-client-id: client.access"), "{request}");
        assert!(request.contains("cf-access-client-secret: shh"), "{request}");
    }
}
