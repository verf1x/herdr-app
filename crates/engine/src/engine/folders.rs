//! Check the destination before accepting a new message. A reader keeps
//! requests from its own connection in order. A stalled mount must not stop
//! the engine, another client, or the host that's finishing a turn.
use super::{Engine, In, Refusal, Request, VERSION};
use crate::chat::attachments::{self, Stamp};
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};
use talk::kit::Kit;
use talk::wire::PhoneAction;
use talk::wire::WindowCall as Call;

const TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone)]
pub(super) struct Checks {
    profile: Arc<Path>,
    workers: Arc<OnceLock<mpsc::SyncSender<Job>>>,
}

struct Job {
    place: Place,
    until: Instant,
    reply: mpsc::Sender<Outcome>,
}

type Outcome = Result<Verified, Issue>;

#[derive(Default)]
pub(super) struct Verified {
    project: Option<String>,
    stamps: Vec<Stamp>,
}

pub(super) struct Issue {
    why: Refusal,
    detail: String,
}

#[derive(Clone, PartialEq, Eq)]
struct Project {
    name: String,
    known: Arc<[String]>,
}

/// A name can be a session alias. Check both the resolved id and the
/// directory again when the reader comes back.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Place {
    chat: Option<String>,
    folder: String,
    project: Option<Project>,
    files: Vec<String>,
}

impl Place {
    fn check(&self, profile: &Path) -> Outcome {
        let resolved = self
            .project
            .as_ref()
            .map(|project| {
                super::threads::project_for_start(&project.name, &self.folder, &project.known)
            })
            .transpose()
            .map_err(|why| Issue {
                why: Refusal::FolderUnavailable,
                detail: format!("{why:#}"),
            })?;
        let path = resolved.as_deref().unwrap_or(&self.folder);
        destination(profile, path).map_err(|why| Issue::new(why, path))?;
        let stamps = if self.files.is_empty() {
            vec![]
        } else {
            attachments::inspect(&self.files, Instant::now() + TIMEOUT).unwrap_or_default()
        };
        Ok(Verified {
            project: resolved,
            stamps,
        })
    }
}

impl Issue {
    fn new(why: Refusal, path: &str) -> Self {
        let detail = if why == Refusal::MissingFolder {
            format!("The folder {path} is gone")
        } else {
            format!("Cannot open the folder {path}. Check the connection and permissions")
        };
        Self { why, detail }
    }
}

pub(super) enum Input {
    Unknown(u64),
    Locate(Box<Call>, mpsc::Sender<(Box<Call>, Place)>),
    Ready(Box<Call>, Option<(Place, Outcome)>),
}

fn sending(request: &Request) -> bool {
    matches!(
        request,
        Request::New { .. }
            | Request::Send { .. }
            | Request::JoinQueue { .. }
            | Request::Schedule { .. }
            | Request::AnswerFiles { .. }
            | Request::SendEarly { .. }
            | Request::ResumeInterrupted { .. }
            | Request::Pass { .. }
            | Request::Rewrite { .. }
            | Request::PhoneDo {
                action: PhoneAction::New(_) | PhoneAction::Send(_),
                ..
            }
            | Request::Kit {
                version: VERSION,
                command: Kit::Send { .. } | Kit::New(_) | Kit::Transfer { copy: false, .. },
                ..
            }
    )
}

pub(super) fn local(path: &str) -> bool {
    let here = Path::new(path);
    !path.starts_with("//")
        && !path.starts_with(r"\\")
        && !here.starts_with("/Volumes")
        && !here.starts_with("/net")
        && !here.starts_with("/mnt")
}

fn unavailable(path: &str, kind: ErrorKind) -> Refusal {
    if matches!(kind, ErrorKind::NotFound | ErrorKind::NotADirectory) && local(path) {
        Refusal::MissingFolder
    } else {
        Refusal::FolderUnavailable
    }
}

pub(super) fn destination(profile: &Path, path: &str) -> Result<(), Refusal> {
    client::place::worktree::space::check(profile, path).map_err(|_| Refusal::FolderUnavailable)?;
    directory(path)
}

pub(crate) fn directory(path: &str) -> Result<(), Refusal> {
    if crate::wsl::folder(path).is_err() {
        return Err(Refusal::FolderUnavailable);
    }
    let info = Path::new(path)
        .metadata()
        .map_err(|e| unavailable(path, e.kind()))?;
    info.is_dir().then_some(()).ok_or(Refusal::MissingFolder)
}

// A second worker keeps local lookups available when a system call stalls
// on a remote volume. Hold the lock only while taking the next request.
fn workers(check: impl Fn(&Place) -> Outcome + Clone + Send + 'static) -> mpsc::SyncSender<Job> {
    let (work, jobs) = mpsc::sync_channel::<Job>(96);
    let jobs = Arc::new(Mutex::new(jobs));
    for _ in 0..2 {
        let jobs = jobs.clone();
        let check = check.clone();
        let _ = std::thread::Builder::new()
            .name("directory".into())
            .spawn(move || {
                loop {
                    let job = jobs.lock().unwrap().recv();
                    let Ok(job) = job else { return };
                    if Instant::now() < job.until {
                        let _ = job.reply.send(check(&job.place));
                    }
                }
            });
    }
    work
}

impl Checks {
    pub(super) fn new(home: &client::Home) -> Self {
        Self {
            profile: home.path().into(),
            workers: Arc::default(),
        }
    }

    pub(super) fn available(&self, folder: String) -> bool {
        self.inspect(&Place {
            chat: None,
            folder,
            project: None,
            files: vec![],
        })
        .is_ok()
    }

    fn inspect(&self, place: &Place) -> Outcome {
        let work = self.workers.get_or_init(|| {
            let profile = self.profile.clone();
            workers(move |place| place.check(&profile))
        });
        let unavailable = || Issue::new(Refusal::FolderUnavailable, &place.folder);
        let (reply, result) = mpsc::channel();
        work.try_send(Job {
            place: place.clone(),
            until: Instant::now() + TIMEOUT,
            reply,
        })
        .map_err(|_| unavailable())?;
        result
            .recv_timeout(TIMEOUT)
            .unwrap_or_else(|_| Err(unavailable()))
    }

    pub(super) fn read(&self, engine: &mpsc::Sender<In>, id: u64, line: Option<Vec<u8>>) {
        let Some(line) = line else {
            let _ = engine.send(In::Asked(id, None));
            return;
        };
        let Ok(call) = serde_json::from_slice::<Box<Call>>(&line) else {
            let line: serde_json::Value = serde_json::from_slice(&line).unwrap_or_default();
            let to = line["id"].as_u64().unwrap_or(0);
            let _ = engine.send(In::Asked(id, Some(Input::Unknown(to))));
            return;
        };
        let packet = if sending(&call.request) {
            let (send, receive) = mpsc::channel();
            let _ = engine.send(In::Asked(id, Some(Input::Locate(call, send))));
            let Ok((call, place)) = receive.recv() else {
                return;
            };
            let result = self.inspect(&place);
            Input::Ready(call, Some((place, result)))
        } else {
            Input::Ready(call, None)
        };
        let _ = engine.send(In::Asked(id, Some(packet)));
    }
}

impl Engine {
    fn destination(&self, request: &Request) -> Option<Place> {
        if let Some(guest) = client::wsl::current()
            && !crate::wsl::accepts(&guest.paths, request)
        {
            return None;
        }
        let new = |folder: &String| {
            Some(Place {
                chat: None,
                folder: folder.clone(),
                project: None,
                files: vec![],
            })
        };
        let target = |key: &str| self.target(key).ok().flatten();
        let chat = match request {
            Request::New { folder, .. } => return new(folder),
            Request::Pass { chat, .. }
            | Request::Send { chat, .. }
            | Request::JoinQueue { chat, .. }
            | Request::Schedule { chat, .. }
            | Request::AnswerFiles { chat, .. }
            | Request::SendEarly { chat, .. }
            | Request::ResumeInterrupted { chat, .. }
            | Request::Rewrite { chat, .. }
            | Request::PhoneDo { chat, .. } => chat.clone(),
            Request::Kit {
                caller,
                command,
                folder,
                ..
            } => {
                let source = match caller {
                    Some(key) => Some(target(key).filter(|id| self.chats.contains_key(id))?),
                    None => None,
                };
                match command {
                    Kit::New(start) if start.project.is_some() => {
                        return Some(Place {
                            chat: source,
                            folder: folder.clone(),
                            files: vec![],
                            project: Some(Project {
                                name: start.project.clone()?,
                                known: self.projects_for_kit().into(),
                            }),
                        });
                    }
                    Kit::New(_) if source.is_none() => return new(folder),
                    Kit::Transfer { .. } | Kit::New(_) => source?,
                    Kit::Send {
                        target: key,
                        confirmed,
                        ..
                    } => {
                        match self
                            .recipient(source.as_ref(), key, *confirmed, true)
                            .ok()?
                        {
                            Some(id) => id,
                            None => return new(&self.external(key).ok()?.folder),
                        }
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        let folder = self
            .chats
            .get(&chat)
            .map(|chat| &chat.kept.folder)
            .or_else(|| self.closed.get(&chat).map(|closed| &closed.past.folder))?;
        Some(Place {
            chat: Some(chat),
            folder: folder.clone(),
            project: None,
            files: match request {
                Request::Schedule { message, .. } => message.files.clone(),
                Request::AnswerFiles { reply, .. } => reply.paths(),
                _ => vec![],
            },
        })
    }

    pub(super) fn received(&mut self, client: u64, input: Input) -> anyhow::Result<()> {
        let (to, mark, error) = match input {
            Input::Unknown(to) => (to, None, Some(Refusal::Unknown)),
            Input::Locate(ref call, _) | Input::Ready(ref call, _)
                if !self.may_submit(client, call) =>
            {
                return Ok(());
            }
            Input::Locate(call, reply) => {
                // A closed or unreadable record still owns its id, even when
                // the new path is gone. A prewarmed chat may be taken over and
                // still needs its folder checked before that happens.
                if let Request::New { chat, .. } = &call.request
                    && match self.chats.get(chat) {
                        Some(existing) => existing.ahead().is_none(),
                        None => self.journal.contains(chat)?,
                    }
                {
                    return self.request(client, *call);
                }
                if let Some(place) = self.destination(&call.request) {
                    let _ = reply.send((call, place));
                    return Ok(());
                }
                return self.request(client, *call);
            }
            Input::Ready(mut call, checked) => {
                let Some((place, status)) = checked else {
                    return self.request(client, *call);
                };
                let outcome = if self.destination(&call.request).as_ref() == Some(&place) {
                    status
                } else {
                    Err(Issue::new(Refusal::FolderUnavailable, &place.folder))
                };
                match outcome {
                    Ok(Verified { stamps, .. })
                        if matches!(
                            call.request,
                            Request::Schedule { .. } | Request::AnswerFiles { .. }
                        ) =>
                    {
                        // Only the engine's own reader can supply these observations.
                        // Neither action needs to load an older prefix of history.
                        let file = match &call.request {
                            Request::AnswerFiles { chat, reply } => {
                                Some((chat.clone(), reply.expected.ask.id.clone()))
                            }
                            _ => None,
                        };
                        let (id, mark) = (call.id, call.mark);
                        let error = self.asked_checked(client, *call, stamps)?;
                        if error.is_none()
                            && let Some((chat, token)) = file
                        {
                            self.await_file(chat, token, client, id, mark);
                            return Ok(());
                        }
                        (id, mark, error)
                    }
                    Ok(Verified { project, .. }) => {
                        if let Request::Kit {
                            command: Kit::New(new),
                            ..
                        } = &mut call.request
                        {
                            new.project = project;
                        }
                        return self.request(client, *call);
                    }
                    Err(issue) if matches!(call.request, Request::Kit { .. }) => {
                        self.print_result(client, Err(anyhow::anyhow!(issue.detail)));
                        (call.id, call.mark, None)
                    }
                    Err(issue) => (call.id, call.mark, Some(issue.why)),
                }
            }
        };
        self.complete(client, to, mark, error);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_local_folder_is_reported_as_gone() {
        for kind in [
            ErrorKind::PermissionDenied,
            ErrorKind::TimedOut,
            ErrorKind::NotConnected,
        ] {
            assert_eq!(unavailable("/shop", kind), Refusal::FolderUnavailable);
        }
        for path in [
            "//server/shop",
            "//wsl.localhost/shop",
            "/Volumes/shop",
            "/mnt/shop",
            "/net/shop",
        ] {
            assert_eq!(
                unavailable(path, ErrorKind::NotFound),
                Refusal::FolderUnavailable
            );
        }
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("my shop");
        let text = folder.to_str().unwrap();
        assert_eq!(directory(text), Err(Refusal::MissingFolder));
        std::fs::write(&folder, "file").unwrap();
        assert_eq!(directory(text), Err(Refusal::MissingFolder));
        std::fs::remove_file(&folder).unwrap();
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(directory(text), Ok(()));
    }

    #[test]
    fn an_unreachable_share_cannot_hold_another_clients_local_request() {
        let (entered, waiting) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let resume = Arc::new(Mutex::new(resume));
        let jobs = workers(move |place| {
            if place.folder == "//server/share" {
                entered.send(()).unwrap();
                resume
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(8))
                    .unwrap();
            }
            Ok(Verified::default())
        });
        let ask = |folder: &str| {
            let (reply, result) = mpsc::channel();
            let place = Place {
                chat: None,
                folder: folder.into(),
                project: None,
                files: vec![],
            };
            jobs.send(Job {
                place,
                until: Instant::now() + TIMEOUT,
                reply,
            })
            .unwrap();
            result
        };
        let remote = ask("//server/share");
        waiting.recv_timeout(TIMEOUT).unwrap();
        let other = ask("shop").recv_timeout(TIMEOUT);
        release.send(()).unwrap();
        assert!(matches!(other, Ok(Ok(_))));
        assert!(matches!(remote.recv_timeout(TIMEOUT), Ok(Ok(_))));
    }
}
