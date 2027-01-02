//! One page on the shared browser pipe. An in-flight key or press fences
//! the following mouse input. Dialog replies must be able to pass that fence.

use super::{Control, Id, Link, Output, Signal, Wait, failed, input, site::Site};
use crate::frames::{Gesture, Input, Update};
use crate::{Event, Fail, Want};
use serde_json::{Value, json};
use std::sync::{
    Arc, Weak,
    mpsc::{self, SyncSender},
};
use std::thread;
use std::time::{Duration, Instant};
use url::Url;

pub(super) const WORLD: &str = "herdr-local-preview";
pub(super) const BINDING: &str = "herdrPreviewEvent";

pub(super) struct Asset {
    pub session: String,
    pub id: String,
    pub document: bool,
    pub url: Url,
    pub range: Option<String>,
}

pub(super) struct Tab {
    pub id: Id,
    pub target: String,
    pub session: String,
    pub site: Arc<Site>,
    pub movie: bool,
    pub out: Output,
    pub control: Weak<Control>,
    pub files: SyncSender<Asset>,
    pub context: Option<u64>,
    pub token: u64,
    pub dialog: Option<u64>,
    pub chooser: Option<(u64, u64)>,
    pub hidden: bool,
    blurring: Option<(u64, Instant)>,
    pub painted: bool,
    pub shown: bool,
    pub failed: bool,
    pub ack: Option<(Instant, u64, Weak<()>)>,
    pub next_frame: Option<Value>,
    pub loading: Option<Instant>,
    pub touched: Option<Instant>,
    width: u32,
    height: u32,
    scale: f32,
    dark: bool,
    busy: bool,
}

impl Tab {
    pub fn new(
        id: Id,
        want: Want,
        out: Output,
        control: Weak<Control>,
        events: &SyncSender<Signal>,
    ) -> Result<Self, Fail> {
        let site = Arc::new(Site::new(&want, id)?);
        let assets = site.clone();
        let reply = events.clone();
        let (files, inbox) = mpsc::sync_channel::<Asset>(96);
        let active = control.clone();
        thread::Builder::new()
            .name("page resources".into())
            .spawn(move || {
                for job in inbox {
                    if active.strong_count() == 0 {
                        break;
                    }
                    let response = assets.serve(&job.url, job.range.as_deref(), job.document);
                    // Bound the bytes in the two queues, including a stalled
                    // browser. Allow only one resource per tab in transit.
                    let (done, delivered) = mpsc::channel();
                    if reply
                        .send(Signal::Resource {
                            tab: id,
                            session: job.session,
                            id: job.id,
                            document: job.document,
                            response,
                            done,
                        })
                        .is_err()
                    {
                        break;
                    }
                    // A reply, a closed tab and a dropped pipe all release
                    // the sole sender. The UI never waits for this thread.
                    let _ = delivered.recv();
                }
            })
            .map_err(|why| Fail::Other(why.to_string()))?;
        Ok(Self {
            id,
            target: String::new(),
            session: String::new(),
            site,
            movie: want.plays,
            out,
            control,
            files,
            context: None,
            token: 0,
            dialog: None,
            chooser: None,
            hidden: false,
            blurring: None,
            painted: false,
            shown: false,
            failed: false,
            ack: None,
            next_frame: None,
            loading: None,
            touched: None,
            width: 800,
            height: 600,
            scale: 1.,
            dark: want.dark,
            busy: false,
        })
    }

    pub fn alive(&self) -> bool {
        !self.failed && !self.out.is_closed() && self.control.strong_count() > 0
    }

    pub fn create(&mut self, link: &mut Link) {
        self.target.clear();
        self.session.clear();
        self.context = None;
        self.blurring = None;
        self.busy = false;
        self.dialog = None;
        self.chooser = None;
        self.ack = None;
        self.next_frame = None;
        self.touched = None;
        self.painted = false;
        self.shown = false;
        self.loading = Some(Instant::now());
        self.tell(|| Event::Loading(true));
        link.call(
            self.id,
            "",
            "Target.createTarget",
            json!({"url":"about:blank","background":true}),
            Some(Wait::Created),
        );
    }

    pub fn fail(&mut self, why: Fail) {
        if !self.failed {
            failed(&self.out, why);
        }
        self.failed = true;
    }

    pub fn tell(&self, make: impl FnOnce() -> Event + Send + 'static) {
        if self
            .out
            .try_send(Box::new(move || Update::Page(make())))
            .is_err()
        {
            // Silently losing a prompt would leave the renderer blocked.
            self.out.close();
        }
    }

    pub fn send(&self, link: &mut Link, method: &str, params: Value) {
        link.call(self.id, &self.session, method, params, None);
    }

    fn ask(&self, link: &mut Link, method: &str, params: Value, wait: Wait) {
        link.call(self.id, &self.session, method, params, Some(wait));
    }

    fn engage(&mut self, link: &mut Link, method: &str, params: Value) {
        self.busy = true;
        self.ask(link, method, params, Wait::Input);
    }

    fn metrics(&self, link: &mut Link) {
        let pixels = f64::from(self.width) * f64::from(self.height);
        let scale = f64::from(self.scale).min((16_000_000. / pixels).sqrt());
        self.send(
            link,
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width":self.width,"height":self.height,"deviceScaleFactor":scale,"mobile":false
            }),
        );
    }

    fn dress(&self, link: &mut Link) {
        let dark = self.dark;
        self.send(
            link,
            "Emulation.setEmulatedMedia",
            json!({"features":[
                {"name":"prefers-color-scheme","value": if dark {"dark"}else{"light"}}
            ]}),
        );
    }

    pub fn cast(&self, link: &mut Link) {
        if self.painted && !self.hidden {
            self.send(
                link,
                "Page.startScreencast",
                json!({"format":"jpeg","quality":92,"everyNthFrame":1}),
            );
        }
    }

    fn install(&self, link: &mut Link) {
        self.send(link, "Page.enable", json!({}));
        self.send(link, "Runtime.enable", json!({}));
        self.send(
            link,
            "Page.setInterceptFileChooserDialog",
            json!({"enabled":true}),
        );
        self.send(
            link,
            "Network.setBypassServiceWorker",
            json!({"bypass":true}),
        );
        self.send(
            link,
            "Runtime.addBinding",
            json!({"name":BINDING,"executionContextName":WORLD}),
        );
        // The document can ask to write text, but cannot obtain the host
        // clipboard or call the isolated world's native binding.
        self.send(
            link,
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source":include_str!("../clipboard.js")}),
        );
        let source = include_str!("page.js").replace(
            "// CONTEXT_MENU",
            concat!(
                include_str!("../selection.js"),
                "\n",
                include_str!("../choices.js")
            ),
        );
        self.ask(
            link,
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source":source,"worldName":WORLD}),
            Wait::Script,
        );
        // A popup must never turn this preview into another browser.
        self.send(
            link,
            "Target.setAutoAttach",
            json!({"autoAttach":true,"waitForDebuggerOnStart":true,"flatten":true}),
        );
        self.metrics(link);
        self.dress(link);
    }

    pub fn reply(&mut self, link: &mut Link, wait: Wait, m: &Value) {
        let result = &m["result"];
        let error = m["error"]["message"]
            .as_str()
            .or_else(|| result["errorText"].as_str());
        if let Some(error) = error
            && !matches!(
                wait,
                Wait::Input | Wait::Paste(_) | Wait::Resource(_) | Wait::Blur
            )
        {
            self.fail(Fail::Other(error.to_owned()));
            return;
        }
        match wait {
            Wait::Created => {
                let Some(target) = result["targetId"].as_str() else {
                    return self.fail(Fail::Closed);
                };
                self.target = target.to_owned();
                link.call(
                    self.id,
                    "",
                    "Target.attachToTarget",
                    json!({"targetId":target,"flatten":true}),
                    Some(Wait::Attached),
                );
            }
            Wait::Attached => {
                let Some(session) = result["sessionId"].as_str() else {
                    return self.fail(Fail::Closed);
                };
                self.session = session.to_owned();
                self.install(link);
            }
            // Fetch is handled in the browser process. It may acknowledge
            // before the renderer has installed the first-document listener.
            Wait::Script => self.ask(
                link,
                "Fetch.enable",
                json!({"patterns":[{"urlPattern":"*","requestStage":"Request"}]}),
                Wait::Configured,
            ),
            Wait::Configured => {
                if !self.hidden {
                    self.focus(link);
                }
                self.ask(
                    link,
                    "Page.navigate",
                    json!({"url":self.site.start.as_str()}),
                    Wait::Navigate,
                );
            }
            Wait::Navigate => {}
            Wait::Blur => self.freeze(link),
            Wait::Resource(done) => drop(done),
            Wait::Input => self.busy = false,
            Wait::Paste(text) => {
                if result["result"]["value"] == true {
                    self.engage(link, "Input.insertText", json!({"text":text}));
                } else {
                    self.busy = false;
                }
            }
        }
    }

    pub fn resource(
        &mut self,
        link: &mut Link,
        id: String,
        document: bool,
        response: Result<Value, Fail>,
        done: mpsc::Sender<()>,
    ) {
        match response {
            Ok(mut params) => {
                params["requestId"] = id.into();
                self.ask(link, "Fetch.fulfillRequest", params, Wait::Resource(done));
            }
            Err(why) => {
                self.send(
                    link,
                    "Fetch.failRequest",
                    json!({"requestId":id,"errorReason":"Failed"}),
                );
                if document {
                    self.fail(why);
                }
            }
        }
    }

    pub fn suspended(&self) -> bool {
        self.dialog.is_some() || self.chooser.is_some() || self.hidden
    }

    fn focus(&mut self, link: &mut Link) {
        if let Some((id, _)) = self.blurring.take() {
            link.waiting.remove(&id);
        }
        self.send(link, "Page.bringToFront", json!({}));
        self.send(
            link,
            "Emulation.setFocusEmulationEnabled",
            json!({"enabled":true}),
        );
    }

    fn freeze(&mut self, link: &mut Link) {
        if let Some((id, _)) = self.blurring.take() {
            link.waiting.remove(&id);
            self.send(link, "Page.setWebLifecycleState", json!({"state":"frozen"}));
        }
    }

    fn resume_deadlines(&mut self, link: &mut Link) {
        let now = Instant::now();
        if self.loading.is_some() {
            self.loading = Some(now);
        }
        for (id, _, then) in link.waiting.values_mut() {
            if *id == self.id {
                *then = now;
            }
        }
    }

    pub fn due(&self) -> Option<Instant> {
        if self.failed {
            return Some(Instant::now());
        }
        let deadline = self
            .loading
            .filter(|_| !self.suspended())
            .map(|t| t + Duration::from_secs(30));
        self.ack
            .as_ref()
            .filter(|(_, _, pending)| pending.strong_count() == 0)
            .map(|(at, _, _)| *at)
            .into_iter()
            .chain(deadline)
            .chain(self.blurring.map(|(_, at)| at))
            .min()
    }

    pub fn pump(&mut self, link: &mut Link, now: Instant) {
        if self.blurring.is_some_and(|(_, at)| at <= now) {
            self.freeze(link);
        }
        if !self.suspended()
            && self
                .loading
                .is_some_and(|t| now.saturating_duration_since(t) >= Duration::from_secs(30))
        {
            self.fail(Fail::Closed);
            return;
        }
        if let Some((at, id, pending)) = &self.ack
            && *at <= now
            && pending.strong_count() == 0
        {
            self.acknowledge(link, *id);
            self.ack = None;
            if let Some(params) = self.next_frame.take() {
                self.frame(link, params);
            }
        }
        let Some(control) = self.control.upgrade() else {
            return;
        };
        if self.session.is_empty() {
            return;
        }
        loop {
            let input = {
                let mut queue = control.queue.lock().unwrap();
                if queue.overflow {
                    return self.fail(Fail::Closed);
                }
                queue.take(self.busy, self.dialog.is_some() || self.chooser.is_some())
            };
            let Some(input) = input else { break };
            self.input(link, input);
        }
    }

    pub fn acknowledge(&self, link: &mut Link, id: u64) {
        self.send(link, "Page.screencastFrameAck", json!({"sessionId":id}));
    }

    fn input(&mut self, link: &mut Link, command: Input) {
        match command {
            Input::Pause if self.hidden => {}
            Input::Pause => {
                self.touched = None;
                self.hidden = true;
                self.chooser = None;
                if self.dialog.take().is_some() {
                    self.send(link, "Page.handleJavaScriptDialog", json!({"accept":false}));
                }
                self.ack = None;
                self.next_frame = None;
                self.send(link, "Page.stopScreencast", json!({}));
                self.send(link,"Runtime.evaluate",json!({"expression":"document.querySelectorAll('video,audio').forEach(el => el.pause())"}));
                // Chromium tracks document visibility in the renderer and
                // lifecycle in the browser. Wait for the renderer to drop
                // focus first. A quick switch back cancels this request.
                self.ask(
                    link,
                    "Emulation.setFocusEmulationEnabled",
                    json!({"enabled":false}),
                    Wait::Blur,
                );
                self.blurring = Some((link.seq, Instant::now() + Duration::from_millis(250)));
            }
            Input::Resize {
                width,
                height,
                scale,
            } => {
                let dimensions = (
                    width.clamp(1, 8192),
                    height.clamp(1, 8192),
                    if scale.is_finite() {
                        scale.clamp(1., 4.)
                    } else {
                        1.
                    },
                );
                if (self.width, self.height, self.scale) != dimensions {
                    (self.width, self.height, self.scale) = dimensions;
                    self.metrics(link);
                }
                if self.hidden {
                    self.hidden = false;
                    self.resume_deadlines(link);
                    self.send(link, "Page.setWebLifecycleState", json!({"state":"active"}));
                    self.focus(link);
                    self.metrics(link);
                    self.cast(link);
                }
            }
            Input::Dark(dark) => {
                self.dark = dark;
                self.dress(link);
            }
            Input::Reload => {
                self.send(link, "Page.stopScreencast", json!({}));
                self.ack = None;
                self.next_frame = None;
                self.painted = false;
                self.touched = None;
                self.loading = Some(Instant::now());
                self.tell(|| Event::Loading(true));
                self.ask(
                    link,
                    "Page.reload",
                    json!({"ignoreCache":true}),
                    Wait::Navigate,
                );
            }
            Input::Dialog(token, answer) if self.dialog == Some(token) => {
                self.dialog = None;
                self.resume_deadlines(link);
                self.send(
                    link,
                    "Page.handleJavaScriptDialog",
                    json!({"accept":answer.is_some(),"promptText":answer.unwrap_or_default()}),
                );
            }
            Input::Files(token, files) if self.chooser.is_some_and(|(id, _)| id == token) => {
                let (_, node) = self.chooser.take().unwrap();
                self.resume_deadlines(link);
                if let Some(files) = files {
                    self.send(
                        link,
                        "DOM.setFileInputFiles",
                        json!({"backendNodeId":node,"files":files}),
                    );
                }
            }
            Input::Files(..) | Input::Dialog(..) => {}
            _ if self.hidden => {}
            Input::Mouse {
                at,
                gesture,
                button,
                modifiers,
            } => {
                if matches!(gesture, Gesture::Press(_) | Gesture::Release(_)) {
                    self.touched = Some(Instant::now());
                }
                self.engage(
                    link,
                    "Input.dispatchMouseEvent",
                    input::mouse(at, gesture, button, modifiers),
                );
            }
            Input::Key {
                key,
                typed,
                modifiers,
                repeat,
            } => {
                if let Some([down, up]) = input::key(&key, typed.as_deref(), modifiers, repeat) {
                    self.touched = Some(Instant::now());
                    self.send(link, "Input.dispatchKeyEvent", down);
                    self.engage(link, "Input.dispatchKeyEvent", up);
                }
            }
            Input::Paste(text) => {
                let Some(context) = self.context else { return };
                self.touched = Some(Instant::now());
                self.busy = true;
                self.ask(link,"Runtime.callFunctionOn",json!({
                    "executionContextId":context,
                    "functionDeclaration":"function(text){const d=new DataTransfer();d.setData('text/plain',text);return (document.activeElement||document).dispatchEvent(new ClipboardEvent('paste',{bubbles:true,cancelable:true,clipboardData:d}))}",
                    "arguments":[{"value":text}],"returnByValue":true,"userGesture":true
                }),Wait::Paste(text));
            }
        }
    }
}
