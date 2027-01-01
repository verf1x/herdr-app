//! Windows and WSL. Fixed PowerShell programs read names as data, and the
//! clipboard receives either a file-drop list or the bytes of a single image.
use super::platform::{self, Handler, Target};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(target_os = "linux")]
mod explorer;
#[cfg(all(test, target_os = "linux"))]
mod wsl;

fn powershell(script: &str, data: &[u8]) -> io::Result<Vec<u8>> {
    let mut child = client::background(&mut Command::new("powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let result = child
        .stdin
        .take()
        .ok_or(io::ErrorKind::BrokenPipe)?
        .write_all(data);
    let output = child.wait_with_output()?;
    result?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(io::Error::other(output.status.to_string()))
    }
}

pub fn local(path: &Path) -> io::Result<PathBuf> {
    if let Some(name) = path.to_str()
        && (cfg!(windows) || feed::places::windows_path(name))
    {
        return Ok(name.replace('/', r"\").into());
    }
    if cfg!(windows) {
        return Ok(path.to_path_buf());
    }
    #[cfg(target_os = "linux")]
    if path.is_absolute() {
        return crate::pasted::wsl::host_path(Command::new("wslpath").arg("-w").arg(path))
            .map(PathBuf::from);
    }
    Err(io::ErrorKind::InvalidInput.into())
}

pub fn browsers() -> io::Result<Vec<Handler>> {
    let data = powershell(
        r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$id = (Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice' -ErrorAction SilentlyContinue).ProgId
$rows = foreach ($hive in 'HKCU:', 'HKLM:') {
  foreach ($reg in Get-ChildItem "$hive\Software\Clients\StartMenuInternet" -ErrorAction SilentlyContinue) {
    $cmd = $reg.OpenSubKey('shell\open\command')
    if (-not $cmd) { continue }
    $line = [Environment]::ExpandEnvironmentVariables($cmd.GetValue(''))
    if ($line -notmatch '^\s*"?(.+?\.exe)"?(?:\s|$)') { continue }
    $path = $Matches[1]
    if (-not [IO.Path]::IsPathRooted($path) -or -not [IO.File]::Exists($path)) { continue }
    $assoc = $reg.OpenSubKey('Capabilities\URLAssociations')
    [pscustomobject]@{ name=[string]$reg.GetValue(''); path=$path; first=[bool]($id -and $assoc -and $assoc.GetValue('https') -eq $id) }
  }
}
ConvertTo-Json -Compress -InputObject @($rows)
"#,
        &[],
    )?;
    #[derive(serde::Deserialize)]
    struct App {
        name: String,
        path: PathBuf,
        first: bool,
    }
    let items: Vec<App> = serde_json::from_slice(&data)?;
    Ok(items
        .into_iter()
        .map(|a| Handler {
            name: a.name,
            path: a.path,
            default: a.first,
        })
        .collect())
}

pub fn choose(file: &Path) -> io::Result<()> {
    platform::checked(
        Command::new("rundll32.exe")
            .arg("shell32.dll,OpenAs_RunDLL")
            .arg(local(file)?),
    )
}

#[cfg(target_os = "linux")]
pub fn reveal(file: &Path) -> io::Result<()> {
    // A link may already have a Windows name. Check both names in this
    // distribution, including its configured mount root and drive case.
    let source = file
        .to_str()
        .and_then(crate::pasted::wsl::here)
        .ok_or(io::ErrorKind::InvalidInput)?;
    let source = Path::new(source.as_ref());
    if !source.is_absolute() || (!source.is_file() && !source.is_dir()) {
        return Err(io::ErrorKind::NotFound.into());
    }
    let host = local(file)?;
    let path = host.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    let mapped = crate::pasted::wsl::here(path).ok_or(io::ErrorKind::InvalidInput)?;
    if Path::new(mapped.as_ref()) != source {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let status = platform::status(&mut explorer::selection(path))?;
    if explorer::dispatched(status.code()) {
        Ok(())
    } else {
        Err(io::Error::other(status.to_string()))
    }
}

pub fn open(target: &Target, app: Option<&Path>) -> io::Result<()> {
    if let Some(app) = app {
        let data = serde_json::to_vec(&(app, target.address()))?;
        powershell(
            r#"
$ErrorActionPreference = 'Stop'
[Console]::InputEncoding = [System.Text.UTF8Encoding]::new($false)
$a = ConvertFrom-Json -InputObject ([Console]::In.ReadToEnd())
Start-Process -FilePath $a[0] -ArgumentList ('"' + $a[1].Replace('"','%22') + '"')
"#,
            &data,
        )?;
        Ok(())
    } else if let Some(file) = target.path() {
        platform::checked(Command::new("explorer.exe").arg(file))
    } else {
        platform::checked(
            Command::new("rundll32.exe")
                .arg("url.dll,FileProtocolHandler")
                .arg(target.address()),
        )
    }
}

pub fn copy_file(path: &Path) -> io::Result<()> {
    powershell(
        r#"
$ErrorActionPreference = 'Stop'
[Console]::InputEncoding = [System.Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName System.Windows.Forms
$files = [System.Collections.Specialized.StringCollection]::new()
[void]$files.Add([Console]::In.ReadToEnd())
[Windows.Forms.Clipboard]::SetFileDropList($files)
"#,
        local(path)?.to_string_lossy().as_bytes(),
    )?;
    Ok(())
}

pub fn copy_pixels(png: &[u8]) -> io::Result<()> {
    powershell(
        r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms,System.Drawing
$stream = [System.IO.MemoryStream]::new()
[Console]::OpenStandardInput().CopyTo($stream)
$stream.Position = 0
$image = [System.Drawing.Image]::FromStream($stream)
try { [Windows.Forms.Clipboard]::SetImage($image) } finally { $image.Dispose(); $stream.Dispose() }
"#,
        png,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_shell_receives_native_separators_and_keeps_unicode_and_spaces() {
        for (path, expected) in [
            ("C:/Shop tools/Чай.txt", r"C:\Shop tools\Чай.txt"),
            (
                "//server/share/site/tea, milk.png",
                r"\\server\share\site\tea, milk.png",
            ),
            (
                r"\\wsl.localhost\Shop\home\cart",
                r"\\wsl.localhost\Shop\home\cart",
            ),
        ] {
            assert_eq!(local(Path::new(path)).unwrap(), Path::new(expected));
        }
    }
}
