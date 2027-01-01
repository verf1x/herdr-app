//! One browser for the live previews of a window thread. The window sends
//! input without waiting for a browser request or for process teardown.

mod events;
mod input;
mod launch;
mod pipe;
mod site;
mod tab;
#[cfg(test)]
mod tests;

use crate::frames::{Delivery, Frames, Input, Update};
use crate::{Event, Fail, Page, Want};
use input::Queue;
use pipe::Pipe;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{
    Arc, Mutex, Weak,
    mpsc::{self, SyncSender},
};
use std::thread;
use std::time::{Duration, Instant};
use tab::Tab;

type Id = u64;
type Output = async_channel::Sender<Delivery>;

thread_local! {
    static BROWSERS: RefCell<Option<Browsers>> = const { RefCell::new(None) };
}

struct Browsers {
    current: Weak<Handle>,
    quitting: Arc<AtomicBool>,
    // Each worker holds a sender until its pipe and profile are gone. The
    // last sender closes the channel even if a newer worker has taken over.
    active: mpsc::Sender<()>,
    done: mpsc::Receiver<()>,
}

impl Browsers {
    fn new() -> Self {
        let (active, done) = mpsc::channel();
        Self {
            current: Weak::new(),
            quitting: Arc::default(),
            active,
            done,
        }
    }
}

struct Handle(SyncSender<Signal>);

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = self.0.try_send(Signal::Wake);
    }
}

struct Control {
    handle: Arc<Handle>,
    queue: Mutex<Queue>,
}

impl Control {
    fn push(&self, input: Input) {
        let mut queue = self.queue.lock().unwrap();
        let wake =
            queue.empty() || matches!(input, Input::Dialog(..) | Input::Files(..) | Input::Pause);
        queue.push(input);
        let overflow = queue.overflow;
        drop(queue);
        if wake || overflow {
            // Every message also drains the inputs, so a full channel
            // already contains a wakeup.
            let _ = self.handle.0.try_send(Signal::Wake);
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        let _ = self.handle.0.try_send(Signal::Wake);
    }
}

enum Signal {
    Open(Id, Want, Output, Weak<Control>),
    Wake,
    Wire(u64, Option<Value>),
    Resource {
        tab: Id,
        session: String,
        id: String,
        document: bool,
        response: Result<Value, Fail>,
        done: mpsc::Sender<()>,
    },
}

/// After the window thread's event loop exits, let all its previews retire.
/// Closing a single window or tab never waits for a browser.
pub fn shutdown() {
    let Some(browsers) = BROWSERS.take() else {
        return;
    };
    browsers.quitting.store(true, Ordering::Release);
    if let Some(handle) = browsers.current.upgrade() {
        // A full queue already wakes the worker. Older workers were woken
        // by their last handle going away.
        let _ = handle.0.try_send(Signal::Wake);
    }
    drop(browsers.active);
    // Allow two seconds for Browser.close, one for the Windows job and
    // one for the profile. All workers share this deadline.
    if let Err(mpsc::RecvTimeoutError::Timeout) = browsers.done.recv_timeout(Duration::from_secs(4))
    {
        eprintln!("herdr-native: timed out closing local previews");
    }
}

pub fn open(want: Want) -> Option<Box<dyn Page>> {
    if !want.path.is_absolute() || !want.root.is_absolute() {
        return None;
    }
    static IDS: AtomicU64 = AtomicU64::new(1);
    let id = IDS.fetch_add(1, Ordering::Relaxed);
    let handle = BROWSERS.with_borrow_mut(|slot| {
        let browsers = slot.get_or_insert_with(Browsers::new);
        if let Some(handle) = browsers.current.upgrade() {
            return Some(handle);
        }
        let (sender, inbox) = mpsc::sync_channel(32);
        let handle = Arc::new(Handle(sender.clone()));
        let owner = Arc::downgrade(&handle);
        let active = browsers.active.clone();
        let quitting = browsers.quitting.clone();
        thread::Builder::new()
            .name("live previews".into())
            .spawn(move || {
                run(sender, inbox, owner, &quitting);
                drop(active);
            })
            .ok()?;
        browsers.current = Arc::downgrade(&handle);
        Some(handle)
    })?;
    let (out, changes) = async_channel::bounded(32);
    let control = Arc::new(Control {
        handle,
        queue: Default::default(),
    });
    control
        .handle
        .0
        .try_send(Signal::Open(id, want, out, Arc::downgrade(&control)))
        .ok()?;
    Some(Box::new(Frames::new(changes, move |input| {
        control.push(input)
    })))
}

enum Wait {
    Created,
    Attached,
    Navigate,
    Blur,
    Input,
    Paste(String),
    Script,
    Configured,
    Resource(mpsc::Sender<()>),
}

struct Link {
    pipe: Pipe,
    seq: u64,
    waiting: HashMap<u64, (Id, Wait, Instant)>,
    broken: bool,
}

impl Link {
    fn connect(generation: u64, sender: &SyncSender<Signal>) -> Result<Self, Fail> {
        let bin = launch::program().ok_or(Fail::NoBrowser)?;
        let events = sender.clone();
        let pipe = Pipe::start(&bin, move |message| {
            events.send(Signal::Wire(generation, message)).is_ok()
        })
        .map_err(|why| Fail::Other(why.to_string()))?;
        let mut link = Self {
            pipe,
            seq: 0,
            waiting: HashMap::new(),
            broken: false,
        };
        link.call(
            0,
            "",
            "Browser.setDownloadBehavior",
            json!({"behavior":"deny"}),
            None,
        );
        Ok(link)
    }

    fn call(&mut self, id: Id, session: &str, method: &str, params: Value, wait: Option<Wait>) {
        self.seq += 1;
        let mut m = json!({"id":self.seq,"method":method});
        m["params"] = params;
        if !session.is_empty() {
            m["sessionId"] = session.into();
        }
        if let Some(wait) = wait {
            self.waiting.insert(self.seq, (id, wait, Instant::now()));
        }
        if !self.pipe.send(m) {
            self.broken = true;
        }
    }

    fn drain(&mut self, tabs: &mut HashMap<Id, Tab>, mut msg: Value) {
        if let Some(id) = msg["id"].as_u64() {
            if let Some((id, wait, _)) = self.waiting.remove(&id)
                && let Some(tab) = tabs.get_mut(&id)
            {
                tab.reply(self, wait, &msg);
            } else if let Some(target) = msg["result"]["targetId"].as_str() {
                // createTarget finished after the panel had been closed.
                self.close(target);
            }
        } else if let Some(session) = msg["sessionId"].as_str()
            && let Some(tab) = tabs.values_mut().find(|t| t.session == session)
        {
            let params = msg["params"].take();
            tab.event(self, msg["method"].as_str().unwrap_or_default(), params);
        }
    }
    fn close(&mut self, target: &str) {
        if !target.is_empty() {
            self.call(
                0,
                "",
                "Target.closeTarget",
                json!({"targetId":target}),
                None,
            );
        }
    }
}

fn failed(out: &Output, why: Fail) {
    let _ = out.try_send(Box::new(move || Update::Page(Event::Fails(why))));
}

/// A hung renderer should leave a retry button on its own tab. Reopening
/// the entire browser would also lose the forms of other visible pages.
fn reply_timeout(
    tabs: &mut HashMap<Id, Tab>,
    waiting: &HashMap<u64, (Id, Wait, Instant)>,
    now: Instant,
) -> Option<Duration> {
    let (id, _, start) = waiting
        .values()
        .filter(|(id, _, _)| tabs.get(id).is_some_and(|tab| !tab.suspended()))
        .min_by_key(|(_, _, start)| start)?;
    let left = (*start + Duration::from_secs(20)).saturating_duration_since(now);
    if left.is_zero() {
        tabs.get_mut(id)?.fail(Fail::Closed);
    }
    Some(left)
}

/// A stopped page cannot park the GPUI executor or any other page waiting
/// for an asset. The last dropped control wakes this thread to close the pipe.
fn run(
    sender: SyncSender<Signal>,
    inbox: mpsc::Receiver<Signal>,
    owner: Weak<Handle>,
    quitting: &AtomicBool,
) {
    #[cfg(test)]
    let _worker = tests::Worker::enter();
    let mut tabs = HashMap::<Id, Tab>::new();
    let mut connection: Option<Link> = None;
    let mut generation = 0u64;
    let mut last_crash = None;
    let mut wait = None;
    loop {
        let next = match wait {
            None => inbox.recv().ok(),
            Some(until) => match inbox.recv_timeout(until) {
                Ok(message) => Some(message),
                Err(mpsc::RecvTimeoutError::Timeout) => Some(Signal::Wake),
                Err(_) => None,
            },
        };
        let Some(next) = next else { return };
        if quitting.load(Ordering::Acquire) {
            return;
        }
        match next {
            Signal::Open(id, want, out, control) => {
                match Tab::new(id, want, out.clone(), control, &sender) {
                    Ok(mut tab) => {
                        if let Some(link) = &mut connection {
                            tab.create(link);
                        }
                        tabs.insert(id, tab);
                    }
                    Err(why) => failed(&out, why),
                }
            }
            Signal::Wire(g, msg) if g == generation => {
                if let Some(link) = &mut connection {
                    match msg {
                        Some(msg) => link.drain(&mut tabs, msg),
                        None => link.broken = true,
                    }
                }
            }
            Signal::Resource {
                tab,
                session,
                id,
                document,
                response,
                done,
            } => {
                if let (Some(link), Some(tab)) = (&mut connection, tabs.get_mut(&tab))
                    && tab.session == session
                {
                    tab.resource(link, id, document, response, done)
                }
            }
            _ => {}
        }
        let now = Instant::now();
        if let Some(link) = &mut connection {
            tabs.retain(|_, tab| {
                if !tab.alive() {
                    link.close(&tab.target);
                    return false;
                }
                tab.pump(link, now);
                true
            });
            link.waiting.retain(|_, (id, _, _)| tabs.contains_key(id));
            if link.broken {
                connection.take();
                if last_crash.is_some_and(|last| now.duration_since(last) < Duration::from_secs(3))
                {
                    for (_, tab) in tabs.drain() {
                        failed(&tab.out, Fail::Closed);
                    }
                }
                last_crash = Some(now);
            }
        }
        // A new control may be in transit during teardown. The handle
        // belongs to the window, while the pipe only lives with its tabs.
        if tabs.is_empty() {
            connection.take();
            wait = None;
            if owner.strong_count() == 0 {
                return;
            }
            continue;
        }
        if connection.is_none() {
            // A broken pipe can spend the entire close timeout above.
            if quitting.load(Ordering::Acquire) {
                return;
            }
            generation += 1;
            match Link::connect(generation, &sender) {
                Ok(mut link) => {
                    for tab in tabs.values_mut() {
                        tab.create(&mut link);
                    }
                    connection = Some(link);
                }
                Err(why) => {
                    for (_, tab) in tabs.drain() {
                        failed(&tab.out, why.clone());
                    }
                    if owner.strong_count() == 0 {
                        return;
                    }
                    wait = None;
                    continue;
                }
            }
        }
        let now = Instant::now();
        wait = tabs
            .values()
            .filter_map(Tab::due)
            .min()
            .map(|deadline| deadline.saturating_duration_since(now));
        if let Some(link) = &mut connection {
            if link.broken {
                wait = Some(Duration::ZERO);
            }
            if let Some(left) = reply_timeout(&mut tabs, &link.waiting, now) {
                wait = Some(wait.unwrap_or(left).min(left));
            }
        }
    }
}
