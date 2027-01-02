//! Exercise the real desktop accessibility bridge on the main OS thread.
//! Only the process's own hidden window participates. No screen reader,
//! clipboard, system keyboard input or access to other apps is required.
#[cfg(target_os = "macos")]
#[path = "system_access/mac.rs"]
mod platform;

#[cfg(windows)]
#[path = "system_access/win.rs"]
mod platform;

#[cfg(any(windows, target_os = "macos"))]
#[path = "system_access/probe.rs"]
mod probe;

fn main() -> anyhow::Result<()> {
    #[cfg(any(windows, target_os = "macos"))]
    if std::env::var("HERDR_NATIVE_AX_TEST").as_deref() == Ok("1") {
        #[cfg(windows)]
        anyhow::ensure!(
            std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
                && std::env::var("RUNNER_OS").as_deref() == Ok("Windows")
                && std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted"),
            "UI Automation runs on a disposable hosted desktop only"
        );
        return probe::run();
    }
    Ok(())
}
