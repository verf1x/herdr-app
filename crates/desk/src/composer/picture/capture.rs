//! Only the explicit picker button may call this module. Never substitute
//! the active window or the whole display if the picker is unavailable.

#[cfg(any(target_os = "linux", target_os = "macos"))]
use super::data::Picture;
#[cfg(target_os = "macos")]
use std::path::Path;

#[cfg(target_os = "macos")]
const SELECT: &[&str] = &["-i", "-w", "-o", "-x", "-t", "png"];

#[cfg(target_os = "macos")]
pub(super) fn choose(folder: &Path) -> std::io::Result<Option<Picture>> {
    in_private_folder(folder, |file| {
        let status = std::process::Command::new("/usr/sbin/screencapture")
            .args(SELECT)
            .arg(file)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()?;
        Ok(status.success())
    })
}

#[cfg(target_os = "macos")]
fn in_private_folder(
    folder: &Path,
    pick: impl FnOnce(&Path) -> std::io::Result<bool>,
) -> std::io::Result<Option<Picture>> {
    use std::{fs, os::unix::fs::DirBuilderExt as _};
    fs::create_dir_all(folder)?;
    let dir = folder.join(uuid::Uuid::new_v4().to_string());
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let file = dir.join("window.png");
    let result = pick(&file).and_then(|ok| {
        if ok && file.exists() {
            Picture::read(&file).map(Some)
        } else {
            Ok(None)
        }
    });
    let _ = fs::remove_file(file);
    let _ = fs::remove_dir(dir);
    result
}

#[cfg(target_os = "linux")]
fn portal_file(uri: &str) -> Option<std::path::PathBuf> {
    let file = url::Url::parse(uri).ok()?;
    if file.scheme() != "file"
        || file.host_str().is_some()
        || file.query().is_some()
        || file.fragment().is_some()
    {
        return None;
    }
    file.to_file_path().ok()
}

#[cfg(target_os = "linux")]
pub(super) async fn choose() -> Option<Option<Picture>> {
    use ashpd::desktop::{
        ResponseError,
        screenshot::{AvailableTargets, ScreenshotOptions, ScreenshotProxy},
    };
    let portal = ScreenshotProxy::new().await.ok()?;
    // Target selection is not part of v1 or v2. An interactive hint alone
    // can still return a full-screen snapshot with those backends.
    let target = AvailableTargets::Window;
    if portal.version() < 3 || !portal.available_targets().await.ok()?.contains(target) {
        return None;
    }
    let options = ScreenshotOptions::default()
        .set_modal(true)
        .set_interactive(true)
        .set_target(target);
    match portal
        .screenshot(None, options)
        .await
        .and_then(|request| request.response())
    {
        Ok(shot) => {
            let file = portal_file(shot.uri().as_str())?;
            // This path belongs to the portal. Save a private copy only
            // after the person accepts our preview.
            Some(Some(Picture::read(&file).ok()?))
        }
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Some(None),
        Err(_) => None,
    }
}

#[cfg(windows)]
pub(super) fn choose(window: &gpui::Window) -> Option<impl Future<Output = Option<bool>> + use<>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::{
        Foundation::{IPropertyValue, Uri},
        System::{LaunchUriStatus, Launcher, LauncherOptions},
        Win32::{Foundation::HWND, UI::Shell::IInitializeWithWindow},
        core::{Interface as _, h},
    };
    let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    let options = LauncherOptions::new().ok()?;
    options
        .SetTargetApplicationPackageFamilyName(h!("Microsoft.ScreenSketch_8wekyb3d8bbwe"))
        .ok()?;
    let init = options.cast::<IInitializeWithWindow>().ok()?;
    // SAFETY: GPUI owns the live HWND for the duration of this synchronous
    // call on the window thread. Only the WinRT operation crosses await.
    unsafe { init.Initialize(HWND(raw.hwnd.get() as _)).ok()? };
    let uri=Uri::CreateUri(h!("ms-screenclip://capture/image?window&api-version=1.2&enabledModes=WindowSnip&user-agent=HerdrNative")).ok()?;
    let picking = Launcher::LaunchUriForResultsAsync(&uri, &options).ok()?;
    Some(async move {
        let done = picking.await.ok()?;
        if done.Status().ok()? != LaunchUriStatus::Success {
            return None;
        }
        let result = done.Result().ok()?;
        // A portable Win32 build has no package identity with which to
        // redeem a storage token. The next step is a deliberate Paste.
        match result
            .Lookup(h!("code"))
            .ok()?
            .cast::<IPropertyValue>()
            .ok()?
            .GetInt32()
            .ok()?
        {
            200 => Some(true),
            499 => Some(false),
            _ => None,
        }
    })
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn the_picker_is_window_only_and_cleans_up_on_success_cancel_and_error() {
    use std::{fs, os::unix::fs::PermissionsExt as _};
    assert_eq!(SELECT, ["-i", "-w", "-o", "-x", "-t", "png"]);
    let dir = tempfile::tempdir().unwrap();
    let result = in_private_folder(dir.path(), |file| {
        let mode = fs::metadata(file.parent().unwrap())?.permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        image::RgbaImage::new(77, 31).save(file).unwrap();
        Ok(true)
    })
    .unwrap()
    .unwrap();
    assert_eq!(result.size, (77, 31));
    assert!(
        in_private_folder(dir.path(), |file| {
            fs::write(file, b"partial")?;
            Ok(false)
        })
        .unwrap()
        .is_none()
    );
    assert!(
        in_private_folder(dir.path(), |file| {
            fs::write(file, b"bad")?;
            Ok(true)
        })
        .is_err()
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn the_portal_only_hands_over_a_local_file() {
    assert_eq!(
        portal_file("file:///tmp/site%20preview.png"),
        Some("/tmp/site preview.png".into())
    );
    for uri in [
        "http://shop/p.png",
        "file://remote/p.png",
        "data:,abc",
        "file:///tmp/view?x",
    ] {
        assert_eq!(portal_file(uri), None)
    }
}
