//! What the menus of the message field offer.

use crate::menu::{self, Do, Line, Lines};
use crate::model::Model;
use crate::words::{access, effort, name};
use feed::acts;
use feed::lang::{book as tr, tokens};
use talk::wire::Turn;
use talk::*;

/// Models that the menu shows at first.
const FEW: usize = 5;
/// More of them than this have a field over them.
pub(crate) const MANY: usize = 12;
/// Models shown at a time, however many there are.
const MODELS: usize = 80;

/// How full the memory of the agent is, in words.
pub(crate) fn room(used: u64, most: u64) -> String {
    let limit = u128::from(most.max(1));
    format!(
        "{}: {} {} {}, {}%",
        tr::CONTEXT.get(),
        tokens(used),
        tr::OF.get(),
        tokens(most),
        ((u128::from(used) * 100 + limit / 2) / limit).min(100)
    )
}

/// The context with what can be done about it.
pub(crate) fn context_lines(model: &Model) -> Vec<Line> {
    let context = model.here().and_then(|o| o.head.context);
    let agent = model.desk.agent_here();
    let head = context.map(|(used, most)| Line::Say(room(used, most)));
    let compact = agent.map(|agent| match agent.can.compact {
        true => Line::pick(tr::COMPACT_CONTEXT.get(), false, Do::Compact)
            .about(tr::COMPACTION_HINT.get()),
        false => Line::Say(format!(
            "{} {}",
            agent.name,
            tr::CANNOT_COMPACT_ON_REQUEST.get()
        )),
    });
    head.into_iter().chain(compact).collect()
}

/// A label is not an identity. Two integrations can share a display
/// name and must stay distinguishable to both mouse and keyboard users.
fn agent_label(model: &Model, agent: &wire::AgentRow) -> String {
    let name = agent.name.trim();
    if name.is_empty() {
        return agent.agent.clone();
    }
    if model
        .desk
        .agents
        .iter()
        .any(|other| other.agent != agent.agent && other.name.trim().eq_ignore_ascii_case(name))
    {
        format!("{name} ({})", agent.agent)
    } else {
        name.to_owned()
    }
}

pub(crate) fn model_lines(model: &Model, words: &str) -> Lines {
    let desk = &model.desk;
    if model
        .menu
        .as_ref()
        .is_some_and(|m| m.of == "model" && m.installers)
    {
        let mut lines = vec![Line::pick(tr::BACK.get(), false, Do::Installers).with("arrow-left")];
        append_installers(model, &mut lines);
        return lines.into();
    }
    let Some(agent) = desk.agent_here().filter(|a| a.installed) else {
        let mut lines = agent_lines(model);
        if lines.is_empty() {
            lines.push(Line::Say(tr::NO_AGENT_IS_INSTALLED.get().into()));
        }
        return lines.into();
    };
    let mut force = desk.in_force();
    // In the speed picker, "As configured" and an explicit "Standard"
    // are distinct even if the configured speed is currently standard.
    force.speed = desk.settings().speed;
    let told = model.here().and_then(|o| o.head.model.clone());
    let known = desk.model(told.as_deref());
    let is_whole = menu::is_whole(model, "model");
    let mut lines = vec![Line::Head(agent_label(model, agent))];
    if agent.models.is_empty() {
        // Where the agent can say it only once it has started.
        let words = match model.commands() {
            None => tr::ASKING_FOR_LIST_OF_MODELS.get(),
            Some(None) => tr::AGENT_DID_NOT_TELL_ITS_MODELS.get(),
            Some(Some(_)) => tr::AGENT_CHOOSES_MODEL_ITSELF.get(),
        };
        lines.push(Line::Say(words.into()));
    }
    models(
        agent,
        known,
        &force,
        Some(agent.can.speed_costs),
        is_whole,
        words,
        &mut lines,
    );
    if !is_whole {
        let agents = desk
            .agents
            .iter()
            .filter(|a| a.installed)
            .collect::<Vec<_>>();
        if agents.len() > 1 {
            lines.push(Line::Rule);
            if agents.len() == 2 {
                lines.push(Line::Buttons(
                    agents
                        .into_iter()
                        .map(|a| {
                            (
                                agent_label(model, a),
                                a.agent == agent.agent,
                                Do::Agent(a.agent.clone()),
                            )
                        })
                        .collect(),
                ));
            } else {
                lines.extend(agents.into_iter().map(|a| {
                    Line::pick(
                        agent_label(model, a),
                        a.agent == agent.agent,
                        Do::Agent(a.agent.clone()),
                    )
                    .with(feed::icons::agent_mark(&a.agent))
                }));
            }
        }
        if installable(model).next().is_some() {
            lines.push(Line::pick(tr::INSTALL_AGENT.get(), false, Do::Installers).with("plus"));
        }
    }
    let mut foot = vec![];
    if model.terminal
        && let Some(command) = agent.login()
    {
        foot.push(
            Line::pick(
                tr::LOG_IN_VIA_TERMINAL.get(),
                false,
                Do::Launch(crate::Launch::Login(command)),
            )
            .with("terminal"),
        );
    }
    if model.terminal && !is_whole {
        foot.push(
            Line::pick(
                tr::UPGRADE_AGENT.get(),
                false,
                Do::Launch(crate::Launch::Upgrade(agent.agent.clone())),
            )
            .with("terminal"),
        );
    }
    if model.home_folder().is_some() && !is_whole {
        foot.push(Line::pick(tr::AGENT_SETUP.get(), false, Do::ConfigureAgent));
    }
    Lines {
        all: lines,
        foot,
        find: (is_whole && agent.models.len() > MANY).then_some(tr::FIND_MODEL),
    }
}

/// The composer and installed panels share filtering, effort and model selection.
/// A panel cannot request a change of billing speed.
pub(crate) fn models(
    agent: &talk::wire::AgentRow,
    known: Option<&Model_>,
    force: &Settings,
    costs: Option<bool>,
    is_whole: bool,
    words: &str,
    lines: &mut Vec<Line>,
) {
    let words = words.to_lowercase();
    let on = |m: &Model_| known.is_some_and(|k| k.id == m.id);
    let fits = |m: &Model_| {
        [&m.name, &m.id]
            .iter()
            .any(|n| n.to_lowercase().contains(&words))
    };
    let all = agent.models.iter().enumerate();
    let shown: Vec<&Model_> = match is_whole {
        true => all.map(|m| m.1).filter(|m| fits(m)).collect(),
        false => all
            .filter(|(n, m)| *n < FEW || on(m))
            .map(|m| m.1)
            .collect(),
    };
    let line = |m: &&Model_| {
        Line::pick(acts::model_label(m), on(m), Do::Model(Some(m.id.clone())))
            .about(m.about.clone())
    };
    lines.extend(shown.iter().take(MODELS).map(line));
    if is_whole {
        match shown.len() {
            0 if !words.is_empty() => {
                let none = tr::THERE_IS_NO_SUCH_MODEL.get();
                lines.push(Line::Say(none.into()));
            }
            all if all > MODELS => lines.push(Line::Say(
                format!("{} {}", tr::AND_MORE.get(), all - MODELS) + tr::NARROW_SEARCH.get(),
            )),
            _ => {}
        }
    } else if shown.len() < agent.models.len() {
        let more = agent.models.len() - shown.len();
        let words = format!("{} {more}", tr::MORE_LABEL.get());
        lines.push(Line::pick(words, false, Do::Whole));
    }
    // A search is for a model alone.
    if let Some(known) = known.filter(|_| words.is_empty()) {
        speeds(known, force, costs, agent.can.reset_speed, lines);
    }
}

/// How hard and how fast the model works.
fn speeds(
    model: &Model_,
    force: &Settings,
    costs: Option<bool>,
    reset_speed: bool,
    lines: &mut Vec<Line>,
) {
    if !model.efforts.is_empty() {
        lines.push(Line::Rule);
        lines.push(Line::Head(tr::EFFORT.get().into()));
        let all = model.efforts.iter().map(|e| {
            let on = force.effort.as_ref() == Some(e);
            (effort(e), on, Do::Effort(Some(e.clone())))
        });
        let usual = tr::USUAL.get().to_owned();
        let usual = (usual, force.effort.is_none(), Do::Effort(None));
        lines.push(Line::Buttons([usual].into_iter().chain(all).collect()));
    }
    if let Some(costs) = costs
        && !model.speeds.is_empty()
    {
        lines.push(Line::Head(tr::SPEED.get().into()));
        let speed = force.speed.as_deref();
        let mut choices = Vec::new();
        if reset_speed {
            choices.push((
                tr::AS_CONFIGURED.get().to_owned(),
                speed.is_none(),
                Do::Speed(None),
            ));
        }
        choices.push((
            tr::STANDARD.get().to_owned(),
            speed == Some("default") || !reset_speed && speed.is_none(),
            Do::Speed(reset_speed.then(|| "default".into())),
        ));
        choices.extend(
            model
                .speeds
                .iter()
                .filter(|(id, _)| id != "default")
                .map(|(id, name)| {
                    (
                        name.clone(),
                        speed == Some(id.as_str()),
                        Do::Speed(Some(id.clone())),
                    )
                }),
        );
        lines.push(Line::Buttons(choices));
        let words = match costs {
            true => tr::FASTER_ANSWER_IS_PAID_FROM_USAGE.get(),
            false => tr::FAST_MODE_HINT.get(),
        };
        lines.push(Line::Say(words.into()));
    }
}

type Model_ = talk::Model;

pub(crate) fn access_lines(model: &Model) -> Vec<Line> {
    let now = model.desk.settings().access;
    // A different agent can start with the same or narrower permissions.
    if model.desk.next_agent().is_some()
        && let Some(row) = model.desk.open()
    {
        let agent = model.desk.agent_here();
        return [Access::Ask, Access::Edits, Access::Plan, Access::Full]
            .into_iter()
            .filter(|&a| {
                a <= row.settings.allows()
                    && agent
                        .and_then(|a| a.acp.as_ref())
                        .is_none_or(|p| p.modes.contains(&a))
            })
            .map(|a| {
                let (name, about) = crate::words::agent_access(agent.map(|a| a.agent.as_str()), a);
                Line::pick(name, now == Some(a), Do::Access(Some(a))).about(about)
            })
            .collect();
    }
    let agent = model.desk.agent_here();
    let own = agent.and_then(|a| a.usual.access);
    let describe = |a| crate::words::agent_access(agent.map(|a| a.agent.as_str()), a);
    let usual = Line::pick(tr::AS_CONFIGURED.get(), now.is_none(), Do::Access(None))
        .about(tr::WHAT_AGENTS_OWN_SETTINGS_SAY.get())
        .tail(own.map_or("", |own| describe(own).0));
    if let Some(info) = agent.and_then(|a| a.acp.as_ref()) {
        let reset = own.filter(|a| info.modes.contains(a)).map(|_| usual);
        let modes = info.modes.iter().map(|&a| {
            let (name, about) = describe(a);
            Line::pick(name, now == Some(a), Do::Access(Some(a))).about(about)
        });
        return reset.into_iter().chain(modes).collect();
    }
    let all = [Access::Ask, Access::Edits, Access::Plan, Access::Full].map(|a| {
        let (name, about) = access(a);
        Line::pick(name, now == Some(a), Do::Access(Some(a))).about(about)
    });
    [usual].into_iter().chain(all).collect()
}

/// Projects that are shown at first; more are found by their name.
const PROJECTS: usize = 40;
/// Those taken out of the list, found by their name.
const REMOVED: usize = 5;

pub(crate) fn project_lines(model: &Model, words: &str) -> Lines {
    let desk = &model.desk;
    let words = words.trim().to_lowercase();
    let fits = |name: &str| name.to_lowercase().contains(&words);
    let projects = desk.projects();
    let out = tr::REMOVE_FROM_LIST.get();
    let found = projects.iter().filter(|p| fits(&p.name)).take(PROJECTS);
    let found = found.map(|p| {
        let line = Line::pick(
            p.name.clone(),
            p.path == desk.kept.folder,
            Do::Folder(p.path.clone()),
        );
        line.tail(p.hint.clone().unwrap_or_default())
            .with("folder")
            .cross(out, Do::Project(p.path.clone(), Turn::Hide))
    });
    let hidden = &desk.projects.hidden;
    let gone = hidden.iter().filter(|p| !words.is_empty() && fits(name(p)));
    let gone = gone.take(REMOVED).map(|p| {
        Line::pick(name(p), false, Do::TakeBack(p.clone()))
            .tail(tr::REMOVED_ITEM.get())
            .with("folder")
    });
    let mut all: Vec<Line> = found.chain(gone).collect();
    if all.is_empty() && !words.is_empty() {
        let none = tr::THERE_IS_NO_SUCH_PROJECT.get();
        all.push(Line::Say(none.into()));
    }
    let add = Line::pick(tr::ADD_FOLDER.get(), false, Do::AddFolder);
    let scratch = model.can_start_private().then(|| {
        Line::pick(
            tr::NO_PROJECT.get(),
            desk.scratch(&desk.kept.folder),
            Do::Scratch,
        )
        .with("message-square")
        .about(tr::SCRATCH_ABOUT.get())
    });
    let repositories = model.can_start_private().then(|| {
        Line::pick(tr::GROUP_MENU.get(), false, Do::Repositories)
            .with("worktree")
            .about(tr::GROUP_HINT.get())
    });
    let rule = (!all.is_empty()).then_some(Line::Rule);
    let long = projects.len() > 8 || !hidden.is_empty();
    Lines {
        all,
        foot: rule
            .into_iter()
            .chain([add.with("folder-plus")])
            .chain(scratch)
            .chain(repositories)
            .collect(),
        find: long.then_some(tr::FIND_PROJECT),
    }
}

/// A terminal can start elsewhere without moving the draft or adding a project.
pub(crate) fn terminal_lines(model: &Model, _: &str) -> Lines {
    use crate::Launch;
    use std::path::Path;

    let desk = &model.desk;
    let home = std::env::home_dir();
    let row = desk.open();
    let current = model.terminal_folder();
    let project = row.map_or(current, crate::projects::of);
    let at = Path::new(current);
    let mut all = Vec::new();
    let remote = model.remote_machine();
    if let Some(machine) = remote {
        all.push(
            Line::pick(machine.to_owned(), false, Do::Launch(model.new_shell()))
                .with("terminal")
                .tail(crate::keys::hint("terminal")),
        );
    } else if at.is_absolute() {
        all.push(
            Line::pick(name(current), false, Do::Launch(Launch::In(at.into())))
                .with("terminal")
                .tail(crate::keys::hint("terminal")),
        );
    }
    for p in desk
        .projects()
        .into_iter()
        .filter(|p| {
            let folder = Path::new(&p.path);
            folder.is_absolute()
                && (remote.is_some() || (folder != at && folder != Path::new(project)))
                && Some(folder) != home.as_deref()
        })
        .take(7)
    {
        all.push(
            Line::pick(p.name, false, Do::Launch(Launch::In(p.path.into())))
                .with("folder")
                .tail(p.hint.unwrap_or_default()),
        );
    }
    for machine in model.machines.iter().filter(|m| Some(m.as_str()) != remote) {
        all.push(
            Line::pick(
                machine.clone(),
                false,
                Do::Launch(Launch::Remote {
                    machine: machine.clone(),
                    folder: None,
                }),
            )
            .with("terminal"),
        );
    }
    let mut foot = Vec::new();
    if !all.is_empty() {
        foot.push(Line::Rule);
    }
    if let Some(home) = home.filter(|p| remote.is_some() || p != at) {
        let line = Line::pick(tr::HOME_FOLDER.get(), false, Do::Launch(Launch::In(home)));
        foot.push(
            if current.is_empty() && remote.is_none() {
                line.tail(crate::keys::hint("terminal"))
            } else {
                line
            }
            .with("folder"),
        );
    }
    foot.push(Line::pick(tr::CHOOSE_FOLDER.get(), false, Do::PickTerminalFolder).with("search"));
    if let Some(agent) = desk
        .agent_here()
        .filter(|a| a.installed && remote.is_none())
    {
        foot.push(Line::Rule);
        let label = format!("{} {}", agent.name, tr::IN_NEW_TERMINAL.get());
        foot.push(Line::pick(label, false, Do::NewTerminal).with("terminal"));
    }
    if let Some(line) = row.and_then(|r| resume_line(model, r)) {
        foot.push(line);
    }
    Lines {
        all,
        foot,
        find: None,
    }
}

pub(crate) fn resume_line(model: &Model, row: &talk::wire::Row) -> Option<Line> {
    can_resume(model, row).then(|| {
        Line::pick(
            tr::CONTINUE_IN_TERMINAL.get(),
            false,
            Do::ResumeTerminal(row.chat.clone()),
        )
        .with("terminal")
    })
}

pub(crate) fn can_resume(model: &Model, row: &talk::wire::Row) -> bool {
    let Some(a) = model.desk.agent(&row.agent) else {
        return false;
    };
    !model.desk.kept.disable_terminal_resume
        && !talk::snapshot::is_view(&row.chat)
        && model.terminal
        && a.installed
        && row.status == Status::Idle
        && !row.reading
        && !row.copy
        && row.live.is_none()
        && row.going.is_none()
        && a.acp.as_ref().is_none_or(|p| !p.resume.is_empty())
}

pub(crate) fn agent_lines(model: &Model) -> Vec<Line> {
    let here = model.desk.agent_here().map(|a| a.agent.clone());
    let agents = model.desk.agents.iter().filter(|a| a.installed);
    let lines = agents.map(|a| {
        let mark = feed::icons::agent_mark(&a.agent);
        Line::pick(
            agent_label(model, a),
            here.as_ref() == Some(&a.agent),
            Do::Agent(a.agent.clone()),
        )
        .with(mark)
    });
    let mut lines: Vec<_> = lines.collect();
    append_installers(model, &mut lines);
    if model.home_folder().is_some() && !model.desk.agents.is_empty() {
        lines.push(Line::Rule);
        lines.push(Line::pick(tr::AGENT_SETUP.get(), false, Do::ConfigureAgent));
    }
    lines
}

pub(crate) fn installable(model: &Model) -> impl Iterator<Item = (&wire::AgentRow, &str)> {
    let windows = cfg!(windows) && client::wsl::current().is_none();
    model
        .desk
        .agents
        .iter()
        .filter(|a| !a.installed)
        .filter_map(move |a| Some((a, a.installer_for(windows)?)))
}

fn append_installers(model: &Model, lines: &mut Vec<Line>) {
    let mut missing = installable(model)
        .map(|(a, recipe)| {
            let install = recipe.to_owned();
            Line::pick(
                agent_label(model, a),
                false,
                if model.terminal {
                    Do::Launch(crate::Launch::Install(install))
                } else {
                    Do::Clipboard(install)
                },
            )
            .with(feed::icons::agent_mark(&a.agent))
            .tail(
                a.acp
                    .as_ref()
                    .map(|p| p.minimum.clone())
                    .unwrap_or_default(),
            )
        })
        .peekable();
    if missing.peek().is_some() {
        lines.push(Line::Head(
            if model.terminal {
                tr::INSTALL_VIA_TERMINAL.get()
            } else {
                tr::COPY_INSTALLATION_COMMAND.get()
            }
            .into(),
        ));
        lines.extend(missing);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_context_is_told_in_thousands() {
        assert_eq!(
            super::room(1_050_000, 2_000_000),
            "Context: 1.1M of 2M, 53%"
        );
        assert_eq!(
            super::room(999_499, 1_949_999),
            "Context: 999K of 1.9M, 51%"
        );
        assert!(super::room(u64::MAX, u64::MAX).ends_with(", 100%"));
        assert_eq!(super::room(120_000, 200_000), "Context: 120K of 200K, 60%");
        assert_eq!(super::room(210_400, 200_000), "Context: 210K of 200K, 100%");
    }
}
