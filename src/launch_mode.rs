//! Choose the window before initializing GPUI, loading mods or starting the engine.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Route {
    Kit,
    Classic,
    Maintenance,
    Command,
}

pub(crate) fn route(args: &[String], classic: impl FnOnce() -> bool) -> Route {
    match args {
        [] if classic() => Route::Classic,
        [] => Route::Kit,
        [flag] if flag == "--classic" => Route::Classic,
        [flag] if flag == "--native" => Route::Kit,
        [flag, ..] if flag == "--native" => Route::Maintenance,
        _ => Route::Command,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_bare_launch_uses_the_saved_interface() {
        assert_eq!(route(&[], || false), Route::Kit);
        assert_eq!(route(&[], || true), Route::Classic);
        for (flag, expected) in [("--classic", Route::Classic), ("--native", Route::Kit)] {
            assert_eq!(
                route(&[flag.into()], || panic!("read preference")),
                expected
            );
        }
    }

    #[test]
    fn commands_and_invalid_arguments_never_open_a_window() {
        for args in [
            vec!["check", "mod"],
            vec!["--skill"],
            vec!["status"],
            vec!["--classic", "extra"],
            vec!["--unknown"],
            vec!["--help"],
            vec!["shot"],
        ] {
            let args = args.into_iter().map(String::from).collect::<Vec<_>>();
            assert_eq!(route(&args, || panic!("read preference")), Route::Command);
        }
        let check = ["--native".into(), "--check".into(), "1".into()];
        assert_eq!(
            route(&check, || panic!("read preference")),
            Route::Maintenance
        );
    }
}
