use client::Home;
use std::process::Command;

#[test]
fn desktop_profile_isolated_from_native_installation() {
    if let Some(expected) = std::env::var_os("HERDR_TEST_EXPECTED_HOME") {
        let home = Home::find().unwrap();
        assert_eq!(home.path(), std::fs::canonicalize(expected).unwrap());
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    let app = scratch.path().join("app");
    let state = scratch.path().join("state");
    for (profile, expected) in [
        (Some(&app), app.join("desktop")),
        (None, state.join("herdr-app").join("desktop")),
    ] {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.env_remove("HERDR_NATIVE_HOME").env_remove("HERDR_APP_HOME")
            .env("XDG_STATE_HOME", &state)
            .env("HERDR_TEST_EXPECTED_HOME", expected);
        if let Some(profile) = profile {
            child.env("HERDR_APP_HOME", profile);
        }
        assert!(child.status().unwrap().success());
        assert!(!state.join("herdr-native").exists());
    }
}
