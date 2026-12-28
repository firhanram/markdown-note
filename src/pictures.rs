//! The pictures a note's images (`![alt](src)`) show, loaded by their address. In a browser
//! Rune's cache fetches them itself; on the desktop Rune has no HTTP client, so web addresses
//! come down through ureq here.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use rune::{Image, ImageCache, Waker};

/// The widest a note's text runs (the preview's `max_w`), so an SVG rasterizes sharp.
const WIDTH_PT: f32 = 860.0;
const SCALE: f32 = 2.0;

#[derive(Clone)]
pub struct Pictures(Rc<Inner>);

struct Inner {
    cache: ImageCache,
    /// The cache holds images weakly and abandons a load nobody holds, so every image asked
    /// for stays here.
    held: RefCell<HashMap<String, Image>>,
    settled: Cell<usize>,
}

impl Pictures {
    pub fn new(waker: Waker) -> Self {
        Self(Rc::new(Inner { cache: ImageCache::new(waker), held: RefCell::default(), settled: Cell::new(0) }))
    }

    pub fn get(&self, src: &str) -> Option<Image> {
        let src = src.trim();
        if src.is_empty() {
            return None;
        }
        if let Some(image) = self.0.held.borrow().get(src) {
            return Some(image.clone());
        }
        let image = self.load(src);
        self.0.held.borrow_mut().insert(src.to_owned(), image.clone());
        Some(image)
    }

    /// Whether a picture finished loading (or failed) since the last call, so the view redraws.
    pub fn changed(&self) -> bool {
        let settled = self.0.held.borrow().values().filter(|i| i.is_ready() || i.error().is_some()).count();
        settled != self.0.settled.replace(settled)
    }

    fn load(&self, src: &str) -> Image {
        let cache = &self.0.cache;
        #[cfg(not(target_arch = "wasm32"))]
        if src.starts_with("http://") || src.starts_with("https://") {
            use blake2::{Blake2s256, Digest};
            let key: [u8; 32] = Blake2s256::digest(src.as_bytes()).into();
            let url = src.to_owned();
            return cache.fetch_keyed(key, move |max| {
                desktop::fetch(&url, max).map(Into::into).map_err(rune::ImageError)
            });
        }
        cache.url(src, WIDTH_PT, SCALE)
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod desktop {
    use std::time::Duration;

    pub fn fetch(url: &str, max: usize) -> Result<Vec<u8>, String> {
        crate::net::tls();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent("markdown-note")
            .build()
            .into();
        let mut res = agent.get(url).call().map_err(|e| e.to_string())?;
        res.body_mut().with_config().limit(max as u64).read_to_vec().map_err(|e| e.to_string())
    }
}
