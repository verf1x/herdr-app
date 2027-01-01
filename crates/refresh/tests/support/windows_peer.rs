//! Windows executable used as the offline test's gh, curl, launcher and package programs.
use std::{env, fs, path::Path};

fn main() {
    let path = env::current_exe().unwrap();
    let dir = path.parent().unwrap();
    let args: Vec<_> = env::args().skip(1).collect();
    match path.file_stem().unwrap().to_str().unwrap() {
        "curl" => {
            let at = args.iter().position(|a| a == "--output").unwrap();
            let url = &args[at + 2];
            let from = if url.starts_with("https://api.github.com/") {
                "metadata"
            } else if url.ends_with("-launcher.exe") {
                "gh.exe"
            } else {
                assert!(url.starts_with("https://github.com/") && url.ends_with(".zip"));
                "package.zip"
            };
            fs::copy(dir.join(from), &args[at + 1]).unwrap();
        }
        "gh" if args[0] == "api" => {
            let endpoint = env::var("DESKTOP_TEST_RELEASE").unwrap();
            assert_eq!(
                args,
                [
                    "api",
                    "--hostname",
                    "github.com",
                    &format!("repos/verf1x/herdr-app/releases/{endpoint}"),
                ]
            );
            println!("{}", fs::read_to_string(dir.join("bootstrap")).unwrap());
        }
        "gh" => {
            assert_eq!(args[0], "attestation");
            assert_eq!(args[1], "verify");
            assert!(Path::new(&args[2]).is_file());
            assert!(args.contains(&"--deny-self-hosted-runners".to_owned()));
            assert!(args.contains(&"--signer-workflow".to_owned()));
            assert!(args.contains(&"--source-ref".to_owned()));
            assert!(!dir.join("reject").exists());
        }
        name if name.ends_with("-launcher") => {
            assert_eq!(args[0], "install");
            fs::write(
                env::var_os("NATIVE_TEST_BOOTSTRAP").unwrap(),
                args.join("\n"),
            )
            .unwrap();
        }
        _ => {
            assert!(args.iter().any(|a| a == "--check"));
            assert!(env::var_os("HERDR_APP_HOME").is_some());
            assert!(env::var_os("HERDR_NATIVE_HOME").is_some());
            assert!(env::var_os("HC_SESSION").is_some());
        }
    }
}
