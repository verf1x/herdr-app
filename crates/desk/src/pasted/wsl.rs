//! Windows file-drop names as seen by this Linux window.
use client::wsl::Paths;
use std::borrow::Cow;
use std::sync::LazyLock;

pub(crate) fn here(path: &str) -> Option<Cow<'_, str>> {
    static PATHS: LazyLock<Paths> = LazyLock::new(|| {
        let distribution = std::env::var("WSL_DISTRO_NAME").unwrap_or_default();
        let conf = std::fs::read_to_string("/etc/wsl.conf").unwrap_or_default();
        Paths::new(&distribution, &conf)
    });
    PATHS.linux(path)
}

#[cfg(target_os = "linux")]
pub(crate) fn host_path(command: &mut std::process::Command) -> std::io::Result<String> {
    let bytes = super::host::read(command, super::host::WAIT)
        .ok_or_else(|| std::io::Error::other("Windows did not return a path"))?;
    let value = std::str::from_utf8(&bytes)
        .map_err(std::io::Error::other)?
        .trim_start_matches('\u{feff}')
        .trim_end_matches(['\r', '\n']);
    if !feed::places::windows_path(value) || here(value).is_none() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    Ok(value.to_owned())
}

#[cfg(target_os = "linux")]
pub(crate) fn downloads() -> std::io::Result<std::path::PathBuf> {
    let directory = host_path(std::process::Command::new("powershell.exe").args([
        "-NoProfile",
        "-NonInteractive",
        "-STA",
        "-Command",
        r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$folder = (New-Object -ComObject Shell.Application).NameSpace('shell:Downloads')
if ($folder) { [Console]::Write($folder.Self.Path) }
else { [Console]::Write([IO.Path]::Combine($env:USERPROFILE, 'Downloads')) }
"#,
    ]))?;
    here(&directory)
        .map(|name| std::path::PathBuf::from(name.as_ref()))
        .ok_or(std::io::ErrorKind::InvalidInput.into())
}
