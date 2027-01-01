use anyhow::{Result, bail};
use engine::Home;
use engine::engine::{Limits, run};

const HELP: &str = "Usage: herdr-native-engine <command>
  engine                   Start the local engine
  stop                     Save all chats and stop this engine and its agents
  kit [command]            Talk to threads and projects
  agent-update <home> <agent> <en|ru>    Review and confirm a local agent update
  desk                     Serve a remote Native window over SSH stdio
  protocol [command]       List, export or replay filtered protocol samples
  wsl NAME | --windows     Pick the agent machine for an empty Windows profile
  wsl --check NAME         Verify the Windows profile uses this distribution
  lang [auto|en|ru]        Read or change the language
  host <id>                Run an agent host for the engine
  worktree [base]          Make a checkout for a new terminal\n  terminal <home> <agent> <settings> [tree [base] | resume <chat> <session> <lease>]
  --version                Print the build and wire versions

Set HERDR_NATIVE_HOME to keep a separate journal, sockets and preferences.";

fn main() -> Result<()> {
    let mut args = std::env::args();
    let name = args.next().unwrap_or_default();
    engine::kit::dispatch(&name);
    if std::path::Path::new(&name)
        .file_name()
        .is_some_and(|n| n == "kit" || cfg!(windows) && n.eq_ignore_ascii_case("kit.exe"))
    {
        return engine::kit::run(args.collect());
    }
    if args.next().as_deref() == Some("kit") {
        return engine::kit::run(args.collect());
    }
    #[cfg(target_os = "macos")]
    if std::env::var_os(engine::THRIFT).is_none() {
        use std::os::unix::process::CommandExt;
        let mut again = std::process::Command::new(std::env::current_exe()?);
        // The same process goes on. Comes back only if that failed: go on as it is.
        let _ = again
            .args(std::env::args_os().skip(1))
            .env(engine::THRIFT, "1")
            .exec();
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] | ["--help" | "-h" | "help"] => {
            println!("{HELP}");
            Ok(())
        }
        ["--check", wire] if wire.parse::<u32>().ok() == Some(talk::wire::VERSION) => Ok(()),
        ["--version" | "-V"] => {
            println!(
                "herdr-native-engine {} (wire {})",
                env!("CARGO_PKG_VERSION"),
                talk::wire::VERSION
            );
            Ok(())
        }
        ["stop"] => engine::engine::stop(&Home::find()?),
        ["desk"] => engine::phone::serve_desktop(&Home::find()?),
        ["wsl", rest @ ..] => engine::wsl::run(rest),
        ["engine"] => {
            // The client already does this before exec. A direct start
            // from a chat should also be independent of that agent.
            #[cfg(unix)]
            unsafe {
                libc::setsid()
            };
            run(Home::find()?, Limits::from_env())
        }
        ["worktree", rest @ ..] if rest.len() <= 1 => {
            let folder = engine::terminal::worktree(rest.first().copied())?;
            println!("{}", serde_json::to_string(&folder)?);
            Ok(())
        }
        ["agent-update", home, id, language @ ("ru" | "en")] => {
            engine::upgrade::run(home, id, *language == "ru")
        }
        ["terminal", rest @ ..] => engine::terminal::run(rest),
        ["protocol", rest @ ..] => engine::protocol::cli(rest),
        ["lang", rest @ ..] => engine::language::run(rest),
        ["host", id] => engine::host::run(&Home::find()?, id),
        #[cfg(unix)]
        ["host", id, "--codex-channel"] => engine::host::channel(&Home::find()?, id),
        _ => bail!("{HELP}"),
    }
}
