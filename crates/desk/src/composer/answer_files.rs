//! Attachments on a question card never join the ordinary draft. A picker
//! and a clipboard write can finish after a replacement card has appeared.
use super::*;
use std::collections::BTreeMap;
use talk::answer_files::{MAX, Target, WithFiles};

pub(super) fn target(row: &wire::Row, ask: &Ask) -> Option<Target> {
    // A Linux window in WSL has a local engine. A Windows window
    // targeting an agent in a different filesystem still cannot attach.
    if client::wsl::current().is_some() {
        return None;
    }
    Target::new(row, ask)
}

#[derive(Debug, PartialEq)]
struct Photo {
    path: PathBuf,
    submitted: Cell<bool>,
}

impl Drop for Photo {
    fn drop(&mut self) {
        // Only unsubmitted images created by this picker are ours.
        if !self.submitted.get() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Selection {
    pub(crate) expected: Target,
    /// The submitting walk can be on another page when its receipt arrives.
    pub(crate) uncertain: Rc<Cell<bool>>,
    paths: BTreeMap<String, Vec<String>>,
    photos: BTreeMap<String, Rc<Photo>>,
}

impl Selection {
    fn new(expected: Target) -> Self {
        Self {
            expected,
            uncertain: Default::default(),
            paths: Default::default(),
            photos: Default::default(),
        }
    }

    pub(crate) fn paths(&self, id: &str) -> &[String] {
        self.paths.get(id).map(Vec::as_slice).unwrap_or_default()
    }

    pub(super) fn invalidate(&mut self) {
        if self.uncertain.replace(false) {
            // Keep the steps that need a new picker, never the old paths.
            self.paths.values_mut().for_each(Vec::clear);
            self.photos.clear();
        }
    }

    pub(crate) fn missing(&self, id: &str) -> bool {
        self.paths.get(id).is_some_and(Vec::is_empty)
    }

    pub(super) fn ready(&self) -> bool {
        !self.uncertain.get() && !self.paths.values().any(Vec::is_empty)
    }

    fn remove(&mut self, id: &str, name: &str) {
        if let Some(paths) = self.paths.get_mut(id) {
            paths.retain(|p| p != name);
            if paths.is_empty() {
                self.paths.remove(id);
            }
        }
        if !self.paths.values().flatten().any(|p| p == name) {
            self.photos.remove(name);
        }
    }

    fn replace(&mut self, id: String, old: &str, paths: Vec<PathBuf>) -> Result<(), &'static str> {
        if paths.len() != 1 || !self.paths(&id).iter().any(|name| name == old) {
            return Err(tr::COULD_NOT_CHOOSE_FILES.get());
        }
        if paths[0].to_str() == Some(old) {
            return Ok(());
        }
        // A bad selection must not discard the old answer or its pasted image.
        let mut next = self.clone();
        next.remove(&id, old);
        next.add(id, paths, None)?;
        *self = next;
        Ok(())
    }

    fn add(
        &mut self,
        id: String,
        paths: Vec<PathBuf>,
        photo: Option<Photo>,
    ) -> Result<(), &'static str> {
        let count = self.paths.values().map(Vec::len).sum::<usize>();
        let old = self.paths(&id);
        let mut added = Vec::new();
        for path in &paths {
            let Some(name) = path.to_str().filter(|s| {
                path.is_absolute()
                    && !s.starts_with("//")
                    && !s.starts_with(r"\\")
                    && !s.chars().any(char::is_control)
            }) else {
                return Err(tr::COULD_NOT_CHOOSE_FILES.get());
            };
            let name = name.to_owned();
            if !old.contains(&name) && !added.contains(&name) {
                if count + added.len() >= MAX {
                    return Err(tr::ANSWER_FILE_LIMIT.get());
                }
                added.push(name);
            }
        }
        if !added.is_empty() {
            if let Some(photo) = photo {
                self.photos.insert(added[0].clone(), Rc::new(photo));
            }
            self.paths.entry(id).or_default().extend(added);
        }
        Ok(())
    }

    pub(crate) fn checked(&self, answers: BTreeMap<String, Vec<String>>) -> WithFiles {
        // A lost acknowledgement is not proof the agent never received
        // the answer. Preserve a submitted image like any ordinary paste.
        for image in self.photos.values() {
            image.submitted.set(true)
        }
        WithFiles {
            expected: self.expected.clone(),
            answers,
            files: self.paths.clone(),
        }
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct Step {
    target: Rc<Target>,
    id: String,
    at: usize,
    replace: Option<(String, String)>,
    /// Two otherwise identical questions can appear consecutively.
    instance: Rc<crate::walk::Card>,
}

impl Step {
    pub(crate) fn reselect(&self, id: &str) -> Self {
        Self {
            id: id.into(),
            ..self.clone()
        }
    }

    pub(crate) fn replace(&self, id: &str, name: &str) -> Self {
        Self {
            replace: Some((id.into(), name.into())),
            ..self.clone()
        }
    }
}

impl Composer {
    pub(super) fn answer_file_state_ok(&self, cx: &App) -> bool {
        let model = self.model.read(cx);
        if self.reading_answer == Some(model.field_action) {
            return false;
        }
        let Some(files) = self.walk.as_ref().and_then(|w| w.files.as_ref()) else {
            return true;
        };
        model
            .desk
            .open()
            .zip(self.ask(cx))
            .and_then(|(row, ask)| target(row, ask))
            .as_ref()
            == Some(&files.expected)
    }

    pub(crate) fn answer_step(&self, cx: &App) -> Option<Step> {
        let m = self.model.read(cx);
        if self.parent.is_some()
            || m.edit().is_some()
            || m.desk.next_agent().is_some()
            || m.remote_machine().is_some()
        {
            return None;
        }
        let walk = self.walk.as_ref()?;
        let ask = self.ask(cx)?;
        let AskWhat::Questions { questions } = &ask.what else {
            return None;
        };
        let question = questions
            .get(walk.at)
            .filter(|q| q.attachments || walk.files.is_some())?;
        Some(Step {
            target: Rc::new(target(m.desk.open()?, ask)?),
            id: question.id.clone(),
            at: walk.at,
            replace: None,
            instance: walk.card.clone(),
        })
    }

    fn same_step(&self, step: &Step, cx: &App) -> bool {
        self.can_edit_answer(cx)
            && self.answer_step(cx).is_some_and(|s| {
                s.at == step.at
                    && s.target == step.target
                    && Rc::ptr_eq(&s.instance, &step.instance)
            })
    }

    fn finish_read(
        &mut self,
        step: Step,
        action: u64,
        result: Result<(Vec<PathBuf>, Option<Photo>), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reading_answer != Some(action) {
            return;
        }
        self.reading_answer = None;
        cx.notify();
        if self.model.read(cx).field_action != action || !self.same_step(&step, cx) {
            return;
        }
        let outcome = result.and_then(|(paths, photo)| {
            if paths.is_empty() {
                return Ok(());
            }
            let walk = self.walk.as_mut().expect("same question");
            let files = walk
                .files
                .get_or_insert_with(|| Selection::new(Rc::unwrap_or_clone(step.target)));
            let result = match step.replace {
                Some((id, old)) => files.replace(id, &old, paths),
                None => files.add(step.id, paths, photo),
            };
            if files.paths.is_empty() {
                walk.files = None
            }
            result.map_err(str::to_owned)
        });
        if let Err(why) = outcome {
            self.model.update(cx, |m, cx| m.say(why, cx));
        }
        self.focus(window, cx);
    }

    pub(crate) fn choose_answer_files(
        &mut self,
        step: &Step,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.same_step(step, cx) {
            return;
        }
        let step = step.clone();
        let action = self.model.update(cx, Model::begin_action);
        self.reading_answer = Some(action);
        cx.notify();
        let label = if step.replace.is_some() {
            tr::ANSWER_REPLACE
        } else {
            tr::ANSWER_ATTACH
        };
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: step.replace.is_none(),
            prompt: Some(label.get().into()),
        });
        cx.spawn_in(window, async move |c, cx| {
            let result = match paths.await {
                Ok(Ok(Some(paths))) if crate::launch::in_wsl() => paths
                    .into_iter()
                    .map(|path| Composer::attachment_name(&path).map(PathBuf::from))
                    .collect::<Option<Vec<_>>>()
                    .map(|paths| (paths, None))
                    .ok_or_else(|| tr::COULD_NOT_CHOOSE_FILES.get().to_owned()),
                Ok(Ok(Some(paths))) => Ok((paths, None)),
                Ok(Ok(None)) | Err(_) => Ok((Vec::new(), None)),
                Ok(Err(_)) => Err(tr::COULD_NOT_CHOOSE_FILES.get().into()),
            };
            let _ = c.update_in(cx, |c, w, cx| c.finish_read(step, action, result, w, cx));
        })
        .detach();
    }

    pub(crate) fn paste_answer_image(
        &mut self,
        step: &Step,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.same_step(step, cx) {
            return;
        }
        let Some(folder) = self.model.read(cx).pasted() else {
            return;
        };
        let picture = cx.read_from_clipboard().and_then(|b| {
            b.entries.into_iter().find_map(|e| match e {
                gpui::ClipboardEntry::Image(image) => Some(image),
                _ => None,
            })
        });
        let Some(image) = picture else {
            self.model
                .update(cx, |m, cx| m.say(tr::THIS_IS_NOT_PICTURE.get().into(), cx));
            return;
        };
        let step = step.clone();
        let action = self.model.update(cx, Model::begin_action);
        self.reading_answer = Some(action);
        cx.notify();
        let read = cx.background_executor().spawn(async move {
            let (kind, data) = crate::pasted::as_known(&image)
                .ok_or_else(|| tr::THIS_IS_NOT_PICTURE.get().to_owned())?;
            let path = crate::pasted::keep(&folder, kind, &data)
                .map_err(|_| tr::PASTE_COULD_NOT_BE_SAVED.get().to_owned())?;
            Ok((
                vec![path.clone()],
                Some(Photo {
                    path,
                    submitted: Cell::new(false),
                }),
            ))
        });
        cx.spawn_in(window, async move |c, cx| {
            let result = read.await;
            let _ = c.update_in(cx, |c, w, cx| c.finish_read(step, action, result, w, cx));
        })
        .detach();
    }

    pub(crate) fn remove_answer_file(&mut self, step: &Step, name: &str, cx: &mut Context<Self>) {
        if self.same_step(step, cx)
            && let Some(walk) = self.walk.as_mut()
            && let Some(files) = walk.files.as_mut()
        {
            files.remove(&step.id, name);
            if files.paths.is_empty() {
                walk.files = None
            }
            cx.notify();
        }
    }

    pub(crate) fn answer_with_files(
        &mut self,
        step: &Step,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.same_step(step, cx)
            || !self
                .walk
                .as_ref()
                .is_some_and(|w| w.is_ready(Instant::now()))
        {
            return;
        }
        let draft = self.draft(cx);
        if draft.files.is_empty() && (!draft.text.trim().is_empty() || !self.notes(cx).is_empty()) {
            self.locate(comments::Origin::Field { now: false }, window, cx);
        } else {
            self.pick(None, cx);
        }
    }
}
