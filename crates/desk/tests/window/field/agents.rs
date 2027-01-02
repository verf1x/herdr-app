//! Installation and sign-in choices are checked without running a shell.
use super::*;
use crate::pages::record_launches;

fn discovered(id: &str, installed: bool) -> Word {
    Word::News(News::Agent(AgentRow {
        installed,
        ..agent(id)
    }))
}

fn available_to_install(id: &str) -> AgentRow {
    let mut other = agent(id);
    other.installed = false;
    other.acp = Some(Box::new(AcpInfo {
        modes: vec![Access::Ask],
        install: "install shop".into(),
        minimum: "1.0".into(),
        site: String::new(),
        login: vec![],
        resume: vec![],
    }));
    other
}

#[gpui::test]
fn switching_agents_during_model_search_shows_the_new_catalogue_above_the_draft(
    cx: &mut TestAppContext,
) {
    let mut claude = agent("claude");
    claude.models = (0..13).map(|n| named(&format!("m{n}"))).collect();
    let mut scene = scene(cx, claude, Head::default());
    scene.go(Page::New);
    scene.write("keep this draft");
    scene.adapter(true);
    scene.press("model");
    let agents = scene.cx.debug_bounds("choice: codex").unwrap();
    assert!(agents.bottom() <= scene.cx.debug_bounds("pick-model-m0").unwrap().top());
    scene.spoken_click("More: 8");
    scene.write("m12");
    assert!(scene.sees("pick-model-m12") && !scene.sees("pick-model-m0"));
    let switch = scene.cx.debug_bounds("choice: codex").expect("agent above results");
    let result = scene.cx.debug_bounds("pick-model-m12").unwrap();
    assert!(switch.bottom() <= result.top());
    scene.asked();
    scene.press("choice: codex");
    assert!(!scene.asked().iter().any(|r| matches!(r, Request::Commands { .. })));
    assert_eq!(scene.desk(|d| d.agent_here().unwrap().agent.clone()), "codex");
    assert!(scene.sees("pick-model-big") && scene.sees("pick-model-small"));
    assert!(!scene.sees("pick-model-m12"));
    scene.keys("escape");
    assert!(!scene.sees("popup: model"));
    assert_eq!(scene.field(), "keep this draft");
    scene.write("!");
    assert_eq!(scene.field(), "keep this draft!");
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn switching_from_model_search_requests_an_empty_catalogue_once(cx: &mut TestAppContext) {
    let mut claude = agent("claude");
    claude.models = (0..13).map(|n| named(&format!("m{n}"))).collect();
    let mut cursor = available_to_install("cursor");
    cursor.installed = true;
    for mut target in [agent("codex"), cursor] {
        let mut scene = scene(cx, claude.clone(), Head::default());
        target.models.clear();
        scene.hear(vec![Word::News(News::Agent(target.clone()))]);
        scene.adapter(true);
        scene.press("model");
        scene.spoken_click("More: 8");
        scene.write("m12");
        assert!(scene.sees("pick-model-m12"));
        scene.asked();
        let button = if target.acp.is_some() { "choice: cursor" } else { "choice: codex" };
        scene.press(button);
        let requests = scene.asked();
        let commands: Vec<_> = requests
            .iter()
            .filter(|r| matches!(r, Request::Commands { .. }))
            .collect();
        assert_eq!(
            commands,
            [&Request::Commands {
                agent: target.agent.clone(),
                folder: "/w/shop".into(),
                model: None,
            }]
        );
        assert!(scene.sees("menu: Asking for the list of models…"));
        let acp = target.acp.is_some();
        let id = target.agent.clone();
        target.models.push(named("response"));
        scene.hear(vec![Word::News(News::Agent(target))]);
        assert!(scene.sees("pick-model-response"));
        assert!(!scene.sees("menu: Asking for the list of models…"));

        scene.keys("escape");
        scene.press("agent");
        scene.press("to-claude");
        let mut known = row("a", 1, Status::Idle);
        known.others.insert(id.clone(), Settings {
            model: Some("response".into()),
            ..Settings::default()
        });
        scene.rows(vec![known], &[]);
        scene.press("model");
        scene.spoken_click("More: 8");
        scene.asked();
        scene.press(button);
        assert!(scene.sees("pick-model-response"));
        let requests = scene.asked();
        let commands: Vec<_> = requests.iter().filter(|r| matches!(r, Request::Commands { .. })).collect();
        if acp {
            // ACP choices depend on the target's restored model even when the list is populated.
            assert_eq!(commands, [&Request::Commands {
                agent: id,
                folder: "/w/shop".into(),
                model: Some("response".into()),
            }]);
        } else {
            assert!(commands.is_empty());
        }
    }
}

#[gpui::test]
fn reselecting_the_next_agent_during_search_keeps_plan_access_and_the_chosen_model(
    cx: &mut TestAppContext,
) {
    let mut current = row("a", 1, Status::Idle);
    current.settings.access = Some(Access::Full);
    let mut codex = agent("codex");
    codex.models = (0..13).map(|n| named(&format!("m{n}"))).collect();
    let mut scene = Scene::new(cx, None, vec![current]);
    scene.hear(vec![Word::News(News::Agent(codex))]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.adapter(true);
    scene.press("model");
    scene.press("choice: codex");
    scene.press("access");
    scene.press("line-2");
    scene.press("model");
    scene.press("pick-model-m2");
    let chosen = scene.desk(|d| d.settings());
    assert_eq!(chosen.access, Some(Access::Plan));
    assert_eq!(chosen.model.as_deref(), Some("m2"));

    scene.press("model");
    scene.spoken_click("More: 8");
    scene.write("m12");
    assert!(scene.sees("pick-model-m12") && !scene.sees("pick-model-m2"));
    scene.press("choice: codex");
    assert!(scene.desk(|d| d.next_agent().is_some_and(|n| n.agent == "codex")));
    assert_eq!(scene.desk(|d| d.settings()), chosen);
    assert!(scene.sees("pick-model-m2"));
    // The short menu closes on selection but keeps the same handover.
    scene.press("choice: codex");
    assert!(!scene.sees("popup: model"));
    assert_eq!(scene.desk(|d| d.settings()), chosen);
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn the_model_menu_opens_only_missing_installers_and_returns_to_the_same_draft(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::with(cx, Head::default());
    let launches = record_launches(&mut scene);
    scene.adapter(true);
    scene.write("draft");
    scene.press("model");
    assert!(!scene.sees("agent-installers"));
    scene.keys("escape");
    let mut other = available_to_install("cursor");
    scene.hear(vec![Word::News(News::Agent(other.clone()))]);
    scene.asked();
    scene.press("model");
    assert!(scene.sees("choice: codex"));
    scene.control("Install an agent");
    scene.press("agent-installers");
    assert!(scene.asked().contains(&Request::Agents));
    assert!(!scene.sees("choice: codex"));
    assert!(scene.sees("line-2") && !scene.sees("line-3"));
    scene.control("cursor");
    scene.spoken_click("Back");
    assert!(scene.sees("choice: codex") && launches.borrow().is_empty());
    scene.press("agent-installers");
    scene.press("line-2");
    assert_eq!(
        launches.take(),
        [desk::Launch::Install("install shop".into())]
    );
    assert_eq!(scene.field(), "draft");
    other.installed = true;
    scene.hear(vec![Word::News(News::Agent(other))]);
    scene.press("model");
    assert!(!scene.sees("agent-installers"));
    scene.press("to-cursor");
    assert_eq!(
        scene.desk(|d| d.agent_here().unwrap().agent.clone()),
        "cursor"
    );
    assert_eq!(scene.field(), "draft");
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn an_unavailable_preference_returns_when_the_program_is_installed_again(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let launches = record_launches(&mut scene);
    scene.go(Page::New);
    scene.adapter(true);
    scene.write("new thread");
    scene.press("model");
    scene.press("choice: codex");
    let chosen = |scene: &Scene| scene.desk(|d| d.agent_here().map(|a| a.agent.clone()));
    assert_eq!(chosen(&scene).as_deref(), Some("codex"));
    scene.hear(vec![discovered("codex", false)]);
    assert_eq!(chosen(&scene).as_deref(), Some("claude"));
    scene.hear(vec![discovered("claude", false)]);
    assert_eq!(chosen(&scene), None);
    assert!(scene.sees("model label: Install an agent"));
    scene.hear(vec![discovered("claude", true), discovered("codex", true)]);
    assert_eq!(chosen(&scene).as_deref(), Some("codex"));
    scene.press("model");
    scene.spoken_click("Log in via terminal");
    assert_eq!(
        launches.take(),
        [desk::Launch::Login(vec!["codex".into(), "login".into()])]
    );
    assert!(scene.sent().is_empty());
    assert_eq!(scene.field(), "new thread");
}

#[gpui::test]
fn an_unknown_saved_agent_keeps_its_id_and_offers_the_installed_alternatives(
    cx: &mut TestAppContext,
) {
    let mut old = row("a", 1, Status::Idle);
    old.agent = "previous".into();
    let mut scene = Scene::new(cx, None, vec![old]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    let launches = record_launches(&mut scene);
    scene.adapter(true);
    scene.control("previous");
    assert!(!scene.sees("model label: Install an agent"));
    scene.press("model");
    assert!(scene.sees("to-claude") && scene.sees("to-codex"));
    scene.press("to-codex");
    assert_eq!(
        scene.desk(|d| d.agent_here().unwrap().agent.clone()),
        "codex"
    );
    assert_eq!(scene.desk(|d| d.open().unwrap().agent.clone()), "previous");
    scene.hear(vec![
        discovered("claude", false),
        discovered("codex", false),
    ]);
    assert!(scene.sees("model label: Install an agent"));
    scene.press("model");
    assert!(scene.sees("line-1"));
    assert!(launches.borrow().is_empty() && scene.sent().is_empty());
}

#[gpui::test]
fn a_new_installation_cannot_move_a_different_command_under_the_enter_key(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let launches = record_launches(&mut scene);
    let mut first = available_to_install("cursor");
    scene.hear(vec![
        Word::News(News::Agent(first.clone())),
        Word::News(News::Agent(available_to_install("kimi"))),
    ]);
    scene.press("model");
    scene.press("agent-installers");
    scene.keys("down");
    first.installed = true;
    scene.hear(vec![Word::News(News::Agent(first))]);
    scene.keys("enter");
    assert!(scene.sees("to-cursor"));
    assert!(launches.borrow().is_empty());
}

#[gpui::test]
fn repeated_catalogues_keep_agents_with_the_same_name_distinct(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.go(Page::New);
    scene.write("draft");
    scene.adapter(true);
    let known = |id: &str, name: &str| {
        Word::News(News::Agent(AgentRow {
            name: name.into(),
            ..agent(id)
        }))
    };
    for _ in 0..3 {
        scene.hear(vec![known("claude", "Helper"), known("codex", "Helper")]);
    }
    scene.press("model");
    scene.control("Helper (claude)");
    scene.control("Helper (codex)");
    scene.press("choice: Helper (codex)");
    assert_eq!(
        scene.desk(|d| d.agent_here().unwrap().agent.clone()),
        "codex"
    );
    scene.press("agent");
    assert!(scene.sees("to-claude") && scene.sees("to-codex") && !scene.sees("line-2"));
    scene.press("to-claude");
    assert_eq!(
        scene.desk(|d| d.agent_here().unwrap().agent.clone()),
        "claude"
    );
    scene.hear(vec![known("codex", "Coder")]);
    scene.press("model");
    assert!(!scene.sees("choice: Helper (claude)") && scene.sees("choice: Helper"));
    scene.press("choice: Coder");
    assert_eq!(scene.field(), "draft");
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn updating_an_installed_agent_forwards_only_its_id_and_keeps_the_draft(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let launches = record_launches(&mut scene);
    scene.adapter(true);
    scene.write("draft");
    scene.press("model");
    assert!(scene.sees("agent-upgrade"));
    scene.control("Update via terminal…");
    scene.press("agent-upgrade");
    assert_eq!(launches.take(), [desk::Launch::Upgrade("claude".into())]);
    let mut other = available_to_install("cursor");
    other.installed = true;
    other.acp.as_mut().unwrap().install = "ignored install recipe".into();
    scene.hear(vec![Word::News(News::Agent(other))]);
    scene.press("model");
    scene.press("to-cursor");
    scene.press("model");
    scene.spoken_click("Update via terminal…");
    assert_eq!(launches.take(), [desk::Launch::Upgrade("cursor".into())]);
    assert_eq!(scene.field(), "draft");
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn the_standalone_picker_offers_installation_before_the_first_agent(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![]);
    scene.adapter(false);
    scene.hear(vec![
        discovered("claude", false),
        discovered("codex", false),
        Word::News(News::Agent(available_to_install("cursor"))),
    ]);
    scene.write("draft");
    assert!(scene.sees("model label: Install an agent"));
    scene.press("model");
    assert!(scene.sees("line-1"));
    scene.keys("escape");
    scene.hear(vec![discovered("codex", true)]);
    assert!(!scene.sees("model label: Install an agent"));
    assert_eq!(scene.field(), "draft");
}
