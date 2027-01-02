//! Check the catalog against the product sources in the same checkout.

use super::book;
use std::collections::BTreeSet;
use std::path::Path;

fn visit(path: &Path, names: &mut BTreeSet<String>) {
    if path.is_dir() {
        for entry in path.read_dir().unwrap() {
            visit(&entry.unwrap().path(), names);
        }
        return;
    }
    if path.extension().is_none_or(|e| e != "rs")
        || path.ends_with("lang/book.rs")
        || path.ends_with("lang/checks.rs")
        || path.ends_with("tests.rs")
        || path.components().any(|c| c.as_os_str() == "tests")
    {
        return;
    }
    let source = std::fs::read_to_string(path).unwrap();
    // Test fixtures may spell out expected text in any language.
    let product = source.split("#[cfg(test)]\nmod tests").next().unwrap();
    for prefix in ["tr::", "book::"] {
        for part in product.split(prefix).skip(1) {
            let name = part
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .next()
                .unwrap();
            if name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                && !name.chars().any(|c| c.is_ascii_lowercase())
            {
                names.insert(name.to_string());
            }
        }
    }

    let ui = product.contains("gpui");
    let mut test = false;
    for (n, line) in product.lines().enumerate() {
        // A standalone unit test can precede more production functions.
        if line == "#[test]" || line == "#[gpui::test]" {
            test = true;
        }
        if test {
            test = line != "}";
            continue;
        }
        // The font samples and the transliteration and collation alphabets
        // are input data, independent of the language of the controls.
        if path.ends_with("specimen.rs")
            || line.contains("абвгдеёжзийклмнопрстуфхцчшщъыьэюя")
            || line.contains("replace('ё', \"е\")")
        {
            continue;
        }
        assert!(
            !line.chars().any(|c| matches!(c, 'А'..='я' | 'ё' | 'Ё')),
            "localized text outside the catalog at {}:{}",
            path.display(),
            n + 1
        );
        if ui && let Some((_, child)) = line.split_once(".child(\"") {
            assert!(
                !child.starts_with(char::is_alphabetic)
                    || child.starts_with("herdr-native-engine "),
                "untranslated label at {}:{}",
                path.display(),
                n + 1
            );
        }
    }
}

#[test]
fn the_window_and_the_book_have_the_same_names_and_slots() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut names = BTreeSet::new();
    for dir in [
        "crates/desk/src",
        "crates/feed/src",
        "crates/phrases/src",
        "crates/engine/src",
        "crates/talk/src",
        "crates/agents/src",
        "crates/client/src",
        "crates/web/src",
        "crates/papers/src",
        "src/native",
        "src/native.rs",
    ] {
        visit(&root.join(dir), &mut names);
    }
    let mut all = BTreeSet::new();
    let mut check = |key: &str, text: &str, slots: usize| {
        all.insert(key.to_string());
        assert!(!text.is_empty(), "{key}");
        assert_eq!(text.matches("{}").count(), slots, "{key}");
        assert!(!text.replace("{}", "").contains(['{', '}']), "{key}");
    };
    for &(key, pair) in book::LABELS {
        check(key, pair.en, 0);
        check(key, pair.ru, 0);
    }
    for &(key, pair) in book::TEMPLATES {
        check(key, pair.en, 1);
        check(key, pair.ru, 1);
    }
    for &(key, forms) in book::COUNTS {
        for form in forms.en.into_iter().chain(forms.ru) {
            check(key, form, 1);
        }
    }
    all.extend(["ENGLISH", "RUSSIAN", "MONTHS"].map(str::to_owned));
    let unused: Vec<_> = all.difference(&names).collect();
    let missing: Vec<_> = names.difference(&all).collect();
    assert!(unused.is_empty(), "unused labels: {unused:?}");
    assert!(missing.is_empty(), "missing labels: {missing:?}");
}

#[test]
fn project_names_and_paths_are_values_even_when_they_contain_braces() {
    let value = "/shop/{0}/{} {name} $1";
    for locale in ["ru", "en"] {
        super::speak(locale);
        for &(_, phrase) in book::TEMPLATES {
            let pattern = phrase.get();
            let (before, after) = pattern.split_once("{}").unwrap();
            assert_eq!(
                book::Template(phrase).with(value),
                format!("{before}{value}{after}")
            );
        }
        assert!(book::PROJECT_REMOVED.with(value).starts_with(value));
        assert!(book::AGENT_LIMIT.with(value).contains(value));
    }
}

#[test]
fn only_a_russian_first_preference_selects_russian() {
    for tag in ["ru", "ru_RU.UTF-8", "RU-ru", " ru-Cyrl-RU ", "ru@calendar"] {
        super::speak(tag);
        assert!(super::is_russian(), "{tag}");
    }
    for tag in ["rust", "en-RU", "de", "C", "POSIX", ""] {
        super::speak(tag);
        assert!(!super::is_russian(), "{tag}");
    }
    super::speak("");
    assert!(!super::is_russian());
}

#[test]
fn projecting_for_a_phone_restores_the_callers_language() {
    super::speak("en");
    super::using(true, || {
        assert!(super::is_russian());
        super::using(false, || assert!(!super::is_russian()));
        assert!(super::is_russian());
    });
    assert!(!super::is_russian());
}
