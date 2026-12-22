//! Images of the web, and what the app does with links in every Markdown text.

use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::Duration;

use futures::channel::oneshot;
use gpui_kit::{App, Global, Image, ImageFormat, Task};
use kit::markdown::Web;

use super::Fetched;
use crate::util;

/// How web images load, set as a global in place of the network; tests record with it.
#[derive(Clone)]
pub struct ImageFetch(pub Arc<dyn Fn(&str) -> Fetched + Send + Sync>);

impl Global for ImageFetch {}

/// Web images load a few at a time on threads of their own, so a slow host cannot stall callers.
fn web_image(url: String, cx: &App) -> Task<Fetched> {
    type Job = (String, Option<ImageFetch>, oneshot::Sender<Fetched>);
    static QUEUE: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        let config = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10)));
        let agent = ureq::Agent::new_with_config(config.build());
        for _ in 0..4 {
            let (rx, agent) = (rx.clone(), agent.clone());
            let work = move || {
                loop {
                    let job = rx.lock().map(|rx| rx.recv());
                    let Ok(Ok((url, fetch, tx))) = job else {
                        return;
                    };
                    tx.send(fetch.map_or_else(|| get(&agent, &url), |f| f.0(&url)))
                        .ok();
                }
            };
            thread::Builder::new()
                .name("images".into())
                .spawn(work)
                .ok();
        }
        tx
    });
    let (tx, rx) = oneshot::channel();
    queue.send((url, cx.try_global().cloned(), tx)).ok();
    cx.foreground_executor()
        .spawn(async move { rx.await.ok().flatten() })
}

fn get(agent: &ureq::Agent, url: &str) -> Option<Arc<Image>> {
    let mut response = agent.get(url).call().ok()?;
    let mime = response.body().mime_type()?.to_string();
    let bytes = response
        .body_mut()
        .with_config()
        .limit(5 << 20)
        .read_to_vec()
        .ok()?;
    Some(Arc::new(Image::from_bytes(
        ImageFormat::from_mime_type(&mime)?,
        bytes,
    )))
}

pub(crate) fn register(cx: &mut App) {
    cx.set_global(Web {
        open: Rc::new(util::open_link),
        image: Rc::new(|url, cx| web_image(url, cx)),
    });
}
