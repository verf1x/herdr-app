//! Only the disposable WSL distribution imported by the hosted Windows job.
//! The guest has BusyBox but no JSON library. Its Claude stand-in carries
//! stream-json lines through a private mailbox to the parser in this test.
//! Both pipes to the real Windows agent host go through wsl.exe.
use super::*;
use anyhow::bail;
use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use client::place::wire;
use client::wsl::Paths;
use serde_json::{Value, json};
use talk::{Act, Body};

const QUESTION: &str = "Check the shop";
const ANSWER: &str = "Чай из WSL";
const DISK: &str = "Чек & $HOME.txt";
const PICTURE: &str = "Фото с чаем.png";

#[path = "../../../../tests/native_clipboard/transfer.rs"]
mod transfer;

struct Guest<'a> {
    trial: &'a Trial,
    name: String,
    root: String,
}

impl Guest<'_> {
    fn script(&self, script: &str, args: &[&str]) -> Result<()> {
        let system = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .context("Missing Windows system directory")?;
        let mut command = self.trial.program(system.join("System32/wsl.exe"));
        command
            .env("WSLENV", "")
            .env("WSL_UTF8", "1")
            .args([
                "--distribution",
                &self.name,
                "--cd",
                "/",
                "--exec",
                "/bin/sh",
                "-eu",
                "-s",
                "--",
                &self.name,
                &self.root,
            ])
            .args(args)
            .stdin(Stdio::piped());
        let mut child = jobs::spawn(&mut command)?;
        let input = format!("{}\n{}\n", GUARD, script).replace("\r\n", "\n");
        child
            .stdin
            .take()
            .context("Missing script pipe")?
            .write_all(input.as_bytes())?;
        let status = until("the private WSL command", || {
            child.try_wait().ok().flatten()
        })?;
        ensure!(
            status.success(),
            "The private Alpine command failed ({status})"
        );
        Ok(())
    }

    fn install(&self, folder: &str, files: &[String]) -> Result<()> {
        let mut args = vec![folder];
        args.extend(files.iter().map(String::as_str));
        self.script(INSTALL, &args)
            .context("Cannot prepare the private Claude fixture and its DrvFS directory")?;
        let status = self
            .trial
            .program(ENGINE)
            .args(["wsl", &self.name])
            .status()?;
        ensure!(
            status.success(),
            "The engine could not select the test WSL distribution"
        );
        Ok(())
    }

    fn remove(&self) -> Result<()> {
        self.script(REMOVE, &[])
    }
}

const GUARD: &str = r#"
[ "$WSL_DISTRO_NAME" = "$1" ] && [ "$HOME" = /root ] && [ -f /etc/alpine-release ] || exit 1
case "$2" in /tmp/hn-test-*) ;; *) exit 1 ;; esac
umask 077
dir=$2
link=$HOME/.local/bin/claude
"#;

const INSTALL: &str = r#"
mkdir "$dir"
printf '%s' "$1" > "$dir/owner"
disk=$(wslpath -a -u "$3") || { echo 'wslpath could not map the test drive' >&2; exit 1; }
[ -d "$disk" ] || { echo 'DrvFS does not expose the Windows test directory' >&2; exit 1; }
printf '%s' "$disk" > "$dir/disk"
shift 3
for file do
    path=$(wslpath -a -u "$file") || exit 1
    [ -s "$path" ] || { echo 'Missing a drive attachment in the guest' >&2; exit 1; }
    printf '%s\n' "$path" >> "$dir/attachments"
done
cp "$dir/attachments" "$disk/linux-files"
printf linux > "$dir/Заказ 1.txt"
printf linux > "$dir/Заказ 2.txt"
[ ! -L "$HOME/.local" ] && [ ! -L "$HOME/.local/bin" ] || exit 1
mkdir -p "$HOME/.local/bin"
[ ! -e "$link" ] && [ ! -L "$link" ] || { echo 'Expected an empty Alpine agent directory' >&2; exit 1; }
cat > "$dir/claude" <<'GUEST'
#!/bin/sh
set -eu
[ "${1-}" != --version ] || { echo '2.1.0'; exit 0; }
launcher=$0
if [ -L "$launcher" ]; then launcher=$(readlink "$launcher"); fi
dir=$(dirname "$launcher")
disk=$(cat "$dir/disk")
fail() { printf '%s' "$1" > "$disk/failure"; exit 1; }
[ "$PWD" = "$disk" ] || fail 'Wrong Linux working directory'
[ "$WSL_DISTRO_NAME" = "$(cat "$dir/owner")" ] || fail 'Unexpected WSL distribution'
[ -z "${OPENAI_API_KEY-}${ANTHROPIC_API_KEY-}${GITHUB_TOKEN-}" ] || fail 'Unexpected token forwarding'
[ "$(cat "$dir/Заказ 1.txt")$(cat "$dir/Заказ 2.txt")" = linuxlinux ] || fail 'Cannot read the Linux attachments'
kit --help </dev/null >/dev/null 2>&1 || fail 'WSL interop could not run the private kit.exe from the agent'
n=0
while IFS= read -r line; do
    n=$((n + 1))
    printf '%s\n' "$line" > "$disk/writing"
    mv "$disk/writing" "$disk/request-$n"
    i=0
    until [ -f "$disk/response-$n" ]; do
        i=$((i + 1))
        [ "$i" -lt 500 ] || fail 'No reply from the test JSON parser'
        sleep 0.05
    done
    if [ -f "$disk/check-$n" ]; then
        cmp "$dir/attachments" "$disk/check-$n" >/dev/null || fail 'The message paths changed'
        i=0
        while IFS= read -r file; do
            cat "$file" > "$disk/seen-$i" || fail 'Linux could not read a Windows attachment'
            i=$((i + 1))
        done < "$dir/attachments"
    fi
    cat "$disk/response-$n"
done
GUEST
chmod 700 "$dir/claude"
ln -s "$dir/claude" "$link"
"#;

const INTEROP: &str = r#"
kit=$(wslpath -a -u "$3")
[ -x "$kit" ] && [ -x "$kit.exe" ] || { echo 'The private kit and kit.exe must be executable on DrvFS' >&2; exit 1; }
"$kit" --help </dev/null >/dev/null || { echo 'WSL interop disabled or unavailable. Alpine could not execute the private Windows kit.exe.' >&2; exit 1; }
"#;

const REMOVE: &str = r#"
[ -f "$dir/owner" ] && [ "$(cat "$dir/owner")" = "$1" ] || exit 0
if [ -L "$link" ] && [ "$(readlink "$link")" = "$dir/claude" ]; then rm "$link"; fi
rm -rf "$dir"
"#;

struct Attachments {
    files: Vec<String>,
    linux: Vec<String>,
    windows: Vec<Vec<u8>>,
}

// Everything in this fixture is tiny. Inspect only the files we created,
// never a link or an arbitrary path listed in a transfer file.
fn small(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let file = client::private::open_import(path)?;
    let mut buffer = vec![];
    file.take(65_537).read_to_end(&mut buffer)?;
    ensure!(buffer.len() <= 65_536, "Oversized clipboard fixture");
    Ok(buffer)
}

fn clipboard(dir: &Path, name: &str) -> Result<Vec<PathBuf>> {
    let (source, paths): (String, [PathBuf; 2]) =
        serde_json::from_slice(&small(&dir.join(transfer::LIST))?)?;
    ensure!(
        source == name && paths == transfer::originals(dir),
        "The clipboard transfer is not for this disposable distribution"
    );
    let mut paths = paths.to_vec();
    paths.push(dir.join(transfer::BITMAP));
    Ok(paths)
}

impl Attachments {
    fn new(guest: &Guest<'_>, folder: &str) -> Result<Self> {
        let work = &guest.trial.work;
        let transfer = transfer::directory()?;
        let local = if let Some(dir) = &transfer {
            clipboard(dir, &guest.name)?
        } else {
            let note = work.join(DISK);
            let image = work.join(PICTURE);
            fs::write(&note, b"drive")?;
            image::RgbImage::new(8, 6).save(&image)?;
            vec![note, image]
        };
        let windows = local.iter().map(|p| small(p)).collect::<Result<Vec<_>>>()?;
        if transfer.is_some() {
            ensure!(windows[0] == b"shop", "The CF_HDROP file changed");
            for png in &windows[1..] {
                let pixels =
                    image::load_from_memory_with_format(png, image::ImageFormat::Png)?.into_rgb8();
                ensure!(
                    pixels.dimensions() == (4, 3) && pixels.pixels().all(|p| p.0 == [17, 193, 81]),
                    "Unexpected Windows clipboard pixels"
                );
            }
        }
        let mut files = local.iter().map(|p| wire(p)).collect::<Vec<_>>();
        guest.install(folder, &files)?;
        // Compare Native's parsing of /etc/wsl.conf to wslpath on the same drive.
        let mut linux: Vec<_> = fs::read_to_string(work.join("linux-files"))?
            .lines()
            .map(String::from)
            .collect();
        ensure!(linux.len() == windows.len());
        let paths = Paths::new(&guest.name, "");
        for (index, server) in ["wsl.localhost", "wsl$"].iter().enumerate() {
            let path = format!("{}/Заказ {}.txt", guest.root, index + 1);
            let unc = format!("//{server}/{}{path}", guest.name);
            ensure!(paths.from_windows(&unc).as_deref() == Some(path.as_str()));
            // Some Server images expose only the older wsl$ share.
            if let Ok(data) = fs::read(&unc) {
                ensure!(data == b"linux", "Unexpected UNC attachment");
                files.push(unc);
                linux.push(path);
            } else {
                eprintln!("The runner did not expose the {server} UNC share");
            }
        }
        ensure!(
            files.len() > windows.len(),
            "Neither wsl.localhost nor wsl$ exposed the selected Linux files"
        );
        Ok(Self {
            files,
            linux,
            windows,
        })
    }

    fn validate(&self, request: &Value) -> Result<()> {
        ensure!(request["message"]["role"] == "user");
        let content = request["message"]["content"]
            .as_array()
            .context("Missing message blocks")?;
        let lines = content
            .iter()
            .filter_map(|block| block["text"].as_str())
            .next_back()
            .context("Missing message text")?;
        let mut expected = vec![String::from(QUESTION), String::new()];
        for (i, path) in self.linux.iter().enumerate() {
            let kind = if (1..self.windows.len()).contains(&i) {
                "Image"
            } else {
                "File"
            };
            expected.push(format!("[{kind}: {path}]"));
        }
        ensure!(
            lines == expected.join("\n"),
            "The agent received incorrect attachment paths"
        );
        let mut pictures = content.iter().filter(|block| block["type"] == "image");
        for expected in &self.windows[1..] {
            let picture = &pictures
                .next()
                .context("No image reached the Linux agent")?["source"];
            ensure!(picture["type"] == "base64" && picture["media_type"] == "image/png");
            let data = picture["data"].as_str().context("Missing PNG data")?;
            ensure!(
                BASE64_STANDARD.decode(data)? == *expected,
                "Image content changed"
            );
        }
        ensure!(pictures.next().is_none(), "Unexpected additional image");
        Ok(())
    }

    fn response(&self, request: &Value) -> Result<Vec<Value>> {
        self.validate(request)?;
        let id = request["uuid"].as_str().context("Missing user id")?;
        let session = request["session_id"]
            .as_str()
            .context("Missing user session")?;
        Ok(vec![
            json!({"type":"command_lifecycle","command_uuid":id,"state":"started"}),
            json!({"type":"system","subtype":"init","session_id":session,"model":"shop","permissionMode":"default"}),
            json!({"type":"assistant","message":{"id":"m1","content":[
                {"type":"tool_use","id":"r","name":"Read","input":{"file_path":self.linux[self.windows.len()]}}
            ]}}),
            json!({"type":"user","message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":"r","content":"linux"}
            ]}}),
            json!({"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":ANSWER}]}}),
            json!({"type":"result","uuid":uuid::Uuid::new_v4().to_string(),"session_id":session,
                   "is_error":false,"terminal_reason":"completed"}),
            json!({"type":"system","subtype":"session_state_changed","state":"idle"}),
        ])
    }

    fn exchange(&self, work: &Path) -> Result<()> {
        let mut hello = false;
        for n in 1..=8 {
            let message = work.join(format!("request-{n}"));
            let bytes = until("the WSL agent's next JSON line", || {
                if let Ok(why) = fs::read_to_string(work.join("failure")) {
                    return Some(Err(anyhow::anyhow!("Linux fixture failed: {why}")));
                }
                fs::read(&message).ok().map(Ok)
            })??;
            let request: Value = serde_json::from_slice(&bytes)?;
            let turn = request["type"] == "user";
            let replies = if turn {
                ensure!(hello, "No Claude initialization before the first turn");
                self.response(&request)?
            } else {
                ensure!(
                    request["type"] == "control_request",
                    "Expected a Claude request"
                );
                let id = request["request_id"]
                    .as_str()
                    .context("Missing request id")?;
                hello |= request["request"]["subtype"] == "initialize";
                vec![
                    json!({"type":"control_response","response":{"request_id":id,"subtype":"success",
                        "response":{"models":[{"value":"shop","displayName":"Shop"}],"commands":[]}
                    }}),
                ]
            };
            if turn {
                // The exact paths in the parsed user message have just been
                // checked against wslpath. Ask the agent to read them in Linux.
                let mut check = fs::File::create_new(work.join(format!("check-{n}")))?;
                for path in &self.linux[..self.windows.len()] {
                    writeln!(check, "{path}")?;
                }
            }
            let mut answer = tempfile::NamedTempFile::new_in(work)?;
            for line in replies {
                writeln!(answer, "{line}")?;
            }
            answer.persist_noclobber(work.join(format!("response-{n}")))?;
            if turn {
                return Ok(());
            }
        }
        bail!("The Linux agent never received a user message")
    }
}

fn conversation(guest: &Guest<'_>) -> Result<()> {
    let trial = guest.trial;
    let folder = wire(&trial.work.canonicalize()?);
    let attachments = Attachments::new(guest, &folder)?;
    let (mut owner, mut window) = trial.launch()?;
    guest
        .script(INTEROP, &[&wire(&trial.state.join("bin/kit"))])
        .context("WSL must be able to run the Windows trial's private command")?;
    window.ask(Request::New {
        chat: "c1".into(),
        agent: "claude".into(),
        folder,
        settings: Settings::default(),
    })?;
    window.ask(Request::Send {
        chat: "c1".into(),
        message: Message {
            id: "one".into(),
            text: QUESTION.into(),
            files: attachments.files.clone(),
            ..Default::default()
        },
        now: true,
    })?;
    attachments.exchange(&trial.work)?;
    window.till("the completed WSL turn", |news| match news {
        News::Rows { rows, .. }
            if rows
                .iter()
                .any(|r| r.chat == "c1" && r.ended == talk::Ended::Done) =>
        {
            Some(())
        }
        _ => None,
    })?;
    for (i, expected) in attachments.windows.iter().enumerate() {
        ensure!(
            small(&trial.work.join(format!("seen-{i}")))? == *expected,
            "The Linux agent read different bytes at attachment {i}"
        );
    }
    window.ask(Request::Watch { chat: "c1".into() })?;
    let items = window.till(
        "the Windows view of the Linux conversation",
        |news| match news {
            News::Chat { chat, items, .. } if chat == "c1" => Some(items.clone()),
            _ => None,
        },
    )?;
    let unc = Paths::new(&guest.name, "")
        .windows(&attachments.linux[attachments.windows.len()])
        .context("Missing reverse path")?;
    ensure!(items.iter().any(|i| matches!(&i.body,Body::Step(step) if matches!(&step.act, Act::Read{path} if path == &unc))),
        "The Linux read step did not return a Windows UNC path");
    ensure!(
        items
            .iter()
            .any(|i| matches!(&i.body,Body::Text{text} if text == ANSWER))
    );
    ensure!(
        items.iter().any(
            |i| matches!(&i.body,Body::User(said) if said.text == QUESTION
        && said.files.len() == attachments.files.len() && said.files.starts_with(&attachments.files[..attachments.windows.len()]))
        ),
        "The Windows conversation lost an attachment"
    );
    trial.read(ANSWER)?;
    drop(window);
    ensure!(trial.program(ENGINE).arg("stop").status()?.success());
    ensure!(until("WSL engine shutdown", || owner.try_wait().ok().flatten())?.success());
    owner.kill()?;
    Ok(())
}

#[test]
#[ignore = "uses only the GitHub-hosted CI job's disposable Alpine WSL distribution"]
fn a_selected_linux_agent_handles_files_images_and_replies() -> Result<()> {
    let name = transfer::distribution()?;
    let trial = Trial::new()?;
    let guest = Guest {
        trial: &trial,
        name,
        root: format!("/tmp/hn-{}", trial.session),
    };
    let result = conversation(&guest);
    let removed = guest.remove();
    result?;
    removed
}
