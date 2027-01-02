//! Explicit, cancellable selection of the main repositories for one
//! conversation. The sender remains disabled until its destination is known.
use super::*;
use client::place::worktree::group::{Plan, Remaining};
use gpui::{AsyncWindowContext, PromptButton, PromptLevel, WeakEntity};

struct DraftAt {
    profile: PathBuf,
    target: DraftTarget,
}

impl DraftAt {
    fn current(&self, m: &Model) -> bool {
        m.opening_folder
            && m.desk.page == Page::New
            && !m.places.starting()
            && m.draft_target().as_ref() == Some(&self.target)
    }

    async fn review(&self, model: &WeakEntity<Model>, cx: &mut AsyncWindowContext) -> Option<Plan> {
        let mut paths = Vec::new();
        loop {
            let choose = model
                .update(cx, |m, cx| {
                    self.current(m).then(|| {
                        cx.prompt_for_paths(PathPromptOptions {
                            files: false,
                            directories: true,
                            multiple: true,
                            prompt: Some(
                                if paths.is_empty() {
                                    tr::GROUP_PICK.get()
                                } else {
                                    tr::GROUP_MORE.get()
                                }
                                .into(),
                            ),
                        })
                    })
                })
                .ok()??;
            match choose.await {
                Ok(Ok(Some(add))) if !add.is_empty() => paths.extend(add),
                Ok(Ok(_)) | Err(_) => return None,
                _ => {
                    let _ = model.update(cx, |m, cx| {
                        m.failure(tr::COULDNT_SELECT_A_FOLDER.get().into(), cx)
                    });
                    return None;
                }
            }
            if paths.len() < 2 {
                continue;
            }
            let folders = paths.clone();
            let profile = self.profile.clone();
            let plan = cx
                .background_executor()
                .spawn(async move { Plan::new(&profile, &id(), &folders) })
                .await;
            if !model.update(cx, |m, _| self.current(m)).ok()? {
                return None;
            }
            let Ok(plan) = plan else {
                let _ = model.update(cx, |m, cx| {
                    m.failure(tr::GROUP_UNAVAILABLE.get().into(), cx)
                });
                return None;
            };
            let mut buttons = vec![
                PromptButton::Ok(tr::GROUP_CREATE.get().into()),
                PromptButton::Cancel(tr::CANCEL.get().into()),
            ];
            if paths.len() < 8 {
                buttons.push(PromptButton::Other(tr::GROUP_MORE.get().into()))
            }
            match cx
                .prompt(
                    PromptLevel::Warning,
                    tr::GROUP_CHECK.get(),
                    Some(&description(&plan)),
                    &buttons,
                )
                .await
            {
                Ok(0) => return Some(plan),
                Ok(2) if paths.len() < 8 => {}
                _ => return None,
            }
        }
    }
}

fn description(plan: &Plan) -> String {
    let projects = plan
        .sources()
        .map(|(path, head)| format!("{path}  ·  {}", &head[..10]))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "{projects}\n\n{}  {}\n{}  {}\n\n{}",
        tr::BRANCH.get(),
        plan.branch(),
        tr::FOLDER.get(),
        plan.root(),
        tr::GROUP_ABOUT.get()
    )
}

fn retained(root: &str, branch: &str, left: Remaining) -> String {
    if !left.root {
        return tr::GROUP_CHANGED.get().into();
    }
    let mut lines = vec![root.into(), format!("{}  {branch}", tr::BRANCH.get())];
    let yes = |state| match state {
        Some(true) => tr::YES.get(),
        Some(false) => tr::NO.get(),
        None => "?",
    };
    for entry in left.entries {
        lines.push(format!(
            "{}  ·  {} {}  ·  {} {}  ·  Git {}",
            entry.label,
            tr::FOLDER.get(),
            yes(entry.files),
            tr::BRANCH.get(),
            yes(entry.branch),
            yes(entry.registered)
        ));
    }
    lines.push(tr::GROUP_REMAINS.get().into());
    lines.join("\n")
}

impl Model {
    pub(in crate::model) fn choose_repositories(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_start_private() {
            return;
        }
        let Some(target) = self.draft_target() else {
            return;
        };
        let draft = DraftAt {
            profile: self.home_folder().unwrap().to_owned(),
            target,
        };
        self.opening_folder = true;
        self.start_ahead(cx);
        cx.notify();
        cx.spawn_in(window, async move |model, cx| {
            let plan = draft.review(&model, cx).await;
            let active = model.update_in(cx, |m, w, cx| {
                if plan.is_some() && draft.current(m) && w.is_visible() && w.is_window_active() {
                    true
                } else {
                    m.opening_folder = false;
                    cx.emit(Happened::Field);
                    cx.notify();
                    false
                }
            });
            let Some(plan) = plan.filter(|_| matches!(active, Ok(true))) else {
                return;
            };
            let root = plan.root().to_owned();
            let branch = plan.branch().to_owned();
            let result = cx
                .background_executor()
                .spawn(async move { plan.create() })
                .await;
            let _ = model.update_in(cx, |m, w, cx| {
                let current = draft.current(m);
                m.opening_folder = false;
                cx.notify();
                match result {
                    Ok(_) if current => {
                        m.choose_project(root, cx);
                        cx.emit(Happened::Field);
                    }
                    Ok(_) => m.warn(tr::GROUP_READY.get(), root, cx),
                    Err(left) => {
                        let detail = retained(&root, &branch, left);
                        let _answer = w.prompt(
                            PromptLevel::Warning,
                            tr::GROUP_FAILED.get(),
                            Some(&detail),
                            &[PromptButton::Ok(tr::CLOSE.get().into())],
                            cx,
                        );
                        m.warn(tr::GROUP_FAILED.get(), detail, cx);
                    }
                }
            });
        })
        .detach();
    }
}
