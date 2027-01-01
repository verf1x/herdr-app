//! Browser events cross the process boundary as data. Only the isolated
//! document world may report a user action, and only after recent input.

use super::tab::{Asset, BINDING, Tab, WORLD};
use super::{Link, Signal};
use crate::frames::{Input, Update};
use crate::{Answer, Asked, Event, Fail, Hit, Question};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::io::Cursor;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use url::Url;

impl Tab {
    fn recent(&self) -> bool {
        !self.hidden
            && self
                .touched
                .is_some_and(|at| at.elapsed() < Duration::from_secs(3))
    }

    pub(super) fn event(&mut self, link: &mut Link, method: &str, params: Value) {
        match method {
            "Fetch.requestPaused" => self.request(link, &params),
            "Page.screencastFrame" => self.frame(link, params),
            "Runtime.executionContextCreated" => {
                let ctx = &params["context"];
                if ctx["name"] == WORLD
                    && ctx["origin"]
                        .as_str()
                        .is_some_and(|v| v == self.site.start.origin().ascii_serialization())
                {
                    self.context = ctx["id"].as_u64();
                }
            }
            "Runtime.executionContextsCleared" => self.context = None,
            "Runtime.bindingCalled"
                if params["name"] == BINDING
                    && self.context.is_some()
                    && params["executionContextId"].as_u64() == self.context =>
            {
                if let Some(raw) = params["payload"].as_str()
                    && raw.len() <= 36 * 1024 * 1024
                    && let Ok(signal) = serde_json::from_str(raw)
                {
                    self.script(link, signal);
                }
            }
            "Page.windowOpen" if self.recent() && params["userGesture"] == true => {
                self.open_link(&params["url"]);
            }
            "Target.attachedToTarget" => {
                if let Some(target) = params["targetInfo"]["targetId"].as_str()
                    && target != self.target
                {
                    link.close(target);
                }
            }
            "Page.javascriptDialogOpening" => self.dialog(link, &params),
            "Page.javascriptDialogClosed" => self.dialog = None,
            "Page.fileChooserOpened" if self.recent() => {
                let Some(node) = params["backendNodeId"].as_u64() else {
                    return;
                };
                let many = params["mode"] == "selectMultiple";
                self.token += 1;
                let id = self.token;
                self.chooser = Some((id, node));
                let control = self.control.clone();
                self.tell(move || Event::Chooses {
                    many,
                    folders: false,
                    answer: Answer::new(move |paths| {
                        if let Some(control) = control.upgrade() {
                            control.push(Input::Files(id, paths))
                        }
                    }),
                });
            }
            "Inspector.targetCrashed" | "Inspector.detached" => self.fail(Fail::Closed),
            _ => {}
        }
    }

    fn open_link(&self, address: &Value) {
        if let Some(address) = address.as_str().and_then(|u| self.site.link(u)) {
            self.tell(move || Event::Link(address));
        }
    }

    fn request(&mut self, link: &mut Link, p: &Value) {
        let Some(id) = p["requestId"].as_str() else {
            return;
        };
        let mut refuse = || {
            self.send(
                link,
                "Fetch.failRequest",
                json!({"requestId":id,"errorReason":"BlockedByClient"}),
            )
        };
        let req = &p["request"];
        let document = p["resourceType"] == "Document";
        let Some(url) = req["url"].as_str().and_then(|s| Url::parse(s).ok()) else {
            return refuse();
        };
        if document && !self.site.is_page(&url) {
            if self.recent() {
                self.open_link(&req["url"]);
            }
            return refuse();
        }
        if req["method"] != "GET" || url.origin() != self.site.start.origin() {
            return refuse();
        }
        let range = req["headers"]
            .as_object()
            .and_then(|h| h.iter().find(|(k, _)| k.eq_ignore_ascii_case("range")))
            .and_then(|(_, v)| v.as_str())
            .map(str::to_owned);
        let job = Asset {
            session: self.session.clone(),
            id: id.to_owned(),
            document,
            url,
            range,
        };
        if self.files.try_send(job).is_err() {
            refuse();
        }
    }

    fn dialog(&mut self, link: &mut Link, params: &Value) {
        let kind = match params["type"].as_str() {
            Some("alert") => Asked::Alert,
            Some("confirm") => Asked::Confirm,
            Some("prompt") => Asked::Prompt(
                params["defaultPrompt"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(65536)
                    .collect(),
            ),
            _ => return self.send(link, "Page.handleJavaScriptDialog", json!({"accept":true})),
        };
        if self.hidden || self.dialog.is_some() {
            return self.send(link, "Page.handleJavaScriptDialog", json!({"accept":false}));
        }
        self.token += 1;
        let token = self.token;
        self.dialog = Some(token);
        let words = params["message"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(65536)
            .collect();
        let control = self.control.clone();
        self.tell(move || {
            Event::Asks(Question {
                kind,
                words,
                answer: Answer::new(move |value| {
                    if let Some(control) = control.upgrade() {
                        control.push(Input::Dialog(token, value))
                    }
                }),
            })
        });
    }

    fn script(&mut self, link: &mut Link, message: Value) {
        if message["painted"] == true && !self.painted {
            self.painted = true;
            self.cast(link);
        } else if let Some(title) = message["title"].as_str() {
            let title = title.to_owned();
            self.tell(move || Event::Title(title));
        } else if let Some(cursor) = message["cursor"].as_str() {
            let cursor = cursor.chars().take(50).collect();
            let _ = self.out.try_send(Box::new(move || Update::Cursor(cursor)));
        } else if self.movie && message["failed"] == true {
            self.fail(Fail::Mute);
        } else if self.movie
            && let Some(size) = message["movie"].as_array()
        {
            let w = size.first().and_then(Value::as_u64).unwrap_or_default();
            let h = size.get(1).and_then(Value::as_u64).unwrap_or_default();
            if w == 0 || h == 0 {
                self.fail(Fail::Mute);
            } else {
                self.tell(move || Event::Movie(w as u32, h as u32));
            }
        } else if self.recent() {
            self.action(&message);
        }
    }

    fn action(&self, message: &Value) {
        if let Some(text) = message["copied"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 4 << 20)
        {
            let text = text.to_owned();
            let _ = self.out.try_send(Box::new(move || Update::Copy(text)));
        } else if let Some(path) = message["download"]
            .as_str()
            .and_then(|s| self.site.download(s))
        {
            let suggested = message["suggested"].as_str().unwrap_or("").to_owned();
            self.tell(move || Event::Download { path, suggested });
        } else if let Some(hit) = self.hit(&message["menu"]) {
            self.tell(move || Event::Menu(Rc::new(hit)));
        } else {
            self.open_link(&message["link"]);
        }
    }

    fn hit(&self, m: &Value) -> Option<Hit> {
        if m.as_array()?.len() != 8 {
            return None;
        }
        let read = |i: usize, n| m[i].as_str().filter(|v| v.len() <= n);
        let fraction = |i| {
            let x = read(i, 40)?.parse::<f32>().ok()?;
            (0.0..=1.0).contains(&x).then_some(x)
        };
        let pixels = read(7, 32 << 20)?;
        Some(Hit {
            position: [fraction(0)?, fraction(1)?],
            selected: read(2, 4 << 20)?.to_owned(),
            link: self.site.link(read(3, 32768)?).unwrap_or_default(),
            media: self.site.link(read(4, 32768)?).unwrap_or_default(),
            image: read(5, 16)? == "image",
            frame: read(6, 40)?
                .parse::<f64>()
                .ok()
                .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok()),
            pixels: (!pixels.is_empty()).then(|| pixels.into()),
        })
    }

    pub(super) fn frame(&mut self, link: &mut Link, params: Value) {
        let Some(id) = params["sessionId"].as_u64() else {
            return;
        };
        if self.hidden || !self.painted {
            self.acknowledge(link, id);
            return;
        }
        // Keep the final change even when no further frame follows it.
        // Until GPUI consumes the picture, hold at most one encoded successor.
        if self.ack.is_some() {
            if let Some(previous) = self.next_frame.replace(params)
                && let Some(old) = previous["sessionId"].as_u64()
            {
                self.acknowledge(link, old);
            }
            return;
        }
        let Some(data) = params["data"].as_str() else {
            return self.fail(Fail::Closed);
        };
        let before = Instant::now();
        let Some(image) = decode(data) else {
            return self.fail(Fail::Closed);
        };
        let (w, h) = image.dimensions();
        let pending = Arc::new(());
        self.ack = Some((before + delay(w, h), id, Arc::downgrade(&pending)));
        let control = self.control.clone();
        if self
            .out
            .try_send(Box::new(move || {
                drop(pending);
                if let Some(page) = control.upgrade() {
                    let _ = page.handle.0.try_send(Signal::Wake);
                }
                Update::Picture(image)
            }))
            .is_err()
        {
            self.out.close();
            return;
        }
        if !self.shown || self.loading.is_some() {
            self.loading = None;
            self.shown = true;
            self.tell(|| Event::Shown);
            self.tell(|| Event::Loading(false));
        }
    }
}

fn delay(w: u32, h: u32) -> Duration {
    Duration::from_micros(20_000 + 3 * u64::from(w) * u64::from(h) / 1000)
}

fn decode(data: &str) -> Option<image::RgbaImage> {
    let bytes = STANDARD.decode(data).ok()?;
    let mut image = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(96 * 1024 * 1024);
    image.limits(limits);
    let mut pixels = image.decode().ok()?.into_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_frames_reduce_the_rate_and_torn_images_are_never_shown() {
        assert_eq!(delay(1000, 1000), Duration::from_millis(23));
        assert_eq!(delay(2000, 1500), Duration::from_millis(29));
        assert!(decode("AAA=").is_none());
        assert!(decode("").is_none());
    }
}
