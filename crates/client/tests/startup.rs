//! A child that has started but does not yet own the engine socket.
use anyhow::Result;
use client::{Home, start_engine};
use std::time::{Duration, Instant};

fn wait_for(mut condition: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !condition() {
        assert!(Instant::now() < end, "timed out waiting for the startup fixture");
        std::thread::sleep(Duration::from_millis(10));
    }
}

// start_engine passes "engine", which selects only this test in the child.
#[test]
fn engine_fixture() -> Result<()> {
    if std::env::args().nth(1).as_deref() != Some("engine") {
        return Ok(());
    }
    let Some(dir) = std::env::var_os("HERDR_NATIVE_HOME").map(std::path::PathBuf::from) else {
        return Ok(());
    };
    if !dir.join("startup-fixture").is_file() {
        return Ok(());
    }
    let lock = Home::at(dir)?.open_lock()?;
    lock.try_lock()?;
    let lock = Home::at(dir.clone())?.open_lock()?;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
            Err(error) => return Err(error.into()),
        }
    }
    std::fs::write(dir.join("started"), b"")?;
    wait_for(|| dir.join("release").is_file());
    Ok(())
}

#[test]
fn a_retry_does_not_spawn_before_the_first_child_takes_ownership() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = Home::at(dir.path().join("first"))?;
    let other = Home::at(dir.path().join("second"))?;
    let missing = dir.path().join("missing");
    assert!(start_engine(&missing, &home).is_err());
    std::fs::write(home.path().join("startup-fixture"), b"")?;
    start_engine(&std::env::current_exe()?, &home)?;
    wait_for(|| home.path().join("started").is_file());
    // A real spawn would fail. An already-starting profile must skip it.
    let retry = start_engine(&missing, &home);
    let unrelated = start_engine(&missing, &other);
    std::fs::write(home.path().join("release"), b"")?;
    wait_for(|| start_engine(&missing, &home).is_err());
    assert!(retry.is_ok(), "attempted a second spawn during startup");
    assert!(unrelated.is_err(), "another profile was blocked");
    Ok(())
}
