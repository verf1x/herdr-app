//! Independent expectations for AG-3 through AG-16. The integration tests
//! exercise the wire and the terminal with the real profile table. Catch a
//! change in that table even when both consumers still agree with it.
use super::ROWS;

#[test]
fn the_fourteen_launch_login_and_resume_recipes_match_the_supported_agents() {
    let all = "ask edits plan full";
    let no_plan = "ask edits full";
    let no_ask = "edits plan full";
    let want = [
        (
            "opencode acp",
            "1.18.31",
            all,
            "auth login",
            "--session {}",
            "/compact",
        ),
        (
            "kimi acp",
            "2.5.0",
            all,
            "login",
            "--session {}",
            "/compact",
        ),
        (
            "dsh --profile acp",
            "",
            no_ask,
            "web",
            "tui --resume {}",
            "",
        ),
        ("qwen --acp", "0.16.0", all, "", "--resume {}", "/compress"),
        ("gemini --acp", "0.68.0", all, "", "", "/compress"),
        (
            "copilot --acp",
            "1.0.88",
            all,
            "login",
            "--resume={}",
            "/compact",
        ),
        (
            "cursor-agent --disable-auto-update acp",
            "",
            all,
            "login",
            "--resume {}",
            "/compact",
        ),
        (
            "grok agent stdio",
            "",
            no_plan,
            "login",
            "--resume {}",
            "/compact",
        ),
        (
            "goose acp",
            "1.42.0",
            no_plan,
            "configure",
            "session --resume --session-id {}",
            "/compact",
        ),
        (
            "kilo acp",
            "",
            all,
            "auth login",
            "--session {}",
            "/compact",
        ),
        ("omp acp", "17.0.5", no_ask, "", "--resume {}", "/compact"),
        (
            "droid exec --output-format acp",
            "0.236.0",
            no_plan,
            "",
            "--resume {}",
            "/compact",
        ),
        (
            "auggie --acp",
            "1.2.0",
            no_plan,
            "auth login",
            "--resume {}",
            "/compact",
        ),
        (
            "cline --acp",
            "3.0.66",
            no_plan,
            "auth",
            "--id {}",
            "/compact",
        ),
    ];
    assert_eq!(ROWS.len(), want.len());
    let args = |s: &'static str| s.split_ascii_whitespace().collect::<Vec<_>>();
    for (row, (command, version, access, login, resume, compact)) in ROWS.iter().zip(want) {
        let start = args(command);
        assert_eq!(row.bin, start[0]);
        assert_eq!(row.args, &start[1..], "{command}");
        assert_eq!(row.from, version, "{command}");
        let modes: Vec<_> = row.modes.iter().map(|m| m.id).collect();
        assert_eq!(modes, args(access), "{command}");
        assert_eq!(row.login, args(login), "{command}");
        assert_eq!(row.again, args(resume), "{command}");
        assert_eq!(row.compact, compact, "{command}");
    }
}

#[test]
fn cli_switches_keep_native_questions_and_access_in_charge() {
    let profile = |id: &str| ROWS.iter().find(|row| row.id == id).unwrap();
    for (id, name, value) in [
        ("opencode", "OPENCODE_ENABLE_QUESTION_TOOL", "false"),
        ("kimi", "KIMI_CODE_NO_AUTO_UPDATE", "1"),
        ("gemini", "NO_BROWSER", "true"),
        ("gemini", "GEMINI_CLI_TRUST_WORKSPACE", "true"),
        ("kilo", "KILO_PERMISSION", r#"{"question":"deny"}"#),
        ("omp", "PI_NO_PTY", "1"),
        ("droid", "DROID_DISABLE_AUTO_UPDATE", "true"),
        ("droid", "FACTORY_DROID_AUTO_UPDATE_ENABLED", "false"),
        ("cline", "CLINE_SESSION_BACKEND_MODE", "local"),
    ] {
        assert!(profile(id).env.contains(&(name, value)), "{name}");
    }
    for id in ["opencode", "kilo"] {
        for mode in profile(id).modes {
            assert_eq!(mode.rules, matches!(mode.id, "ask" | "edits"));
        }
    }
    let copilot = profile("copilot");
    for mode in copilot.modes {
        let value = if mode.id == "full" { "on" } else { "off" };
        assert_eq!(mode.set, Some(("allow_all", value)));
    }
    assert_eq!(
        copilot.unset,
        ["COPILOT_ALLOW_ALL", "COPILOT_ASSISTED_APPROVAL"]
    );
    let modes: Vec<_> = profile("dsh").modes.iter().map(|m| m.env).collect();
    assert_eq!(
        modes,
        ["workspace-write", "read-only", "danger-full-access"]
            .map(|v| Some(("DSH_PERMISSION_MODE", v)))
    );
}
