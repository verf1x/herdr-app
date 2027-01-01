//! Match the real WSL invocation to the one built by the Linux window.
#[path = "../../src/menu/links/windows/explorer.rs"]
mod explorer;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [path, option, sent, status] = args.as_slice() else {
        panic!("Expected a Windows path, the two arguments sent to Explorer and its exit code");
    };
    let command = explorer::selection(path);
    assert_eq!(command.get_program(), "explorer.exe");
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        [option.as_str(), sent.as_str()]
    );
    assert!(
        explorer::dispatched(status.parse().ok()),
        "Explorer exited with {status}"
    );
}
