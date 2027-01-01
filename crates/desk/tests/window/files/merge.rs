//! Exercise actual pointer events, editor undo and the ordinary save path.
use super::*;
use talk::wire::MergeSides;

const FILE: &str = "src/cart.rs";
const SOURCE: &str = concat!(
    "let basket = [\n",
    "<<<<<<< HEAD\n    \"tea\",\n||||||| common\n    \"juice\",\n=======\n    \"coffee\",\n>>>>>>> site\n",
    "    \"water\",\n",
    "<<<<<<< HEAD\n    \"мёд\",\n=======\n    \"чай\",\n>>>>>>> site\n",
    "];\n"
);

fn begin(files: &mut Files) -> u64 {
    files.press("merge-open");
    assert!(!files.sees("merge-ours"));
    files
        .asked()
        .into_iter()
        .find_map(|r| match r {
            Request::Merge { folder, path, tag } if folder == files.root && path == FILE => {
                Some(tag)
            }
            _ => None,
        })
        .expect("one read of the unmerged index")
}

fn answer(files: &mut Files, tag: u64) {
    let sides = MergeSides {
        stages: "1".into(),
        marker_size: 7,
        ours: Some("tea\nмёд\n".into()),
        base: Some("juice\n".into()),
        theirs: Some("coffee\nчай\n".into()),
    };
    files.hear(vec![Word::News(News::Merge {
        tag,
        sides: Some(Box::new(sides)),
    })]);
}

fn conflicted(cx: &mut TestAppContext) -> Files {
    let mut files = Files::open(cx);
    files.write_out(FILE, SOURCE);
    files.cart();
    assert!(!files.sees("merge-open"));
    files.work(&[(FILE, How::Changed)]);
    assert!(!files.sees("merge-open"));
    files.work(&[(FILE, How::Conflict)]);
    assert!(files.sees("merge-open"));
    files
}

#[gpui::test]
fn asking_about_a_conflict_only_prepares_an_editable_question(cx: &mut TestAppContext) {
    let mut files = conflicted(cx);
    let tag = begin(&mut files);
    answer(&mut files, tag);
    files.press("merge-ask");
    let prompt = files.field();
    assert!(prompt.contains("\"src/cart.rs\"") && prompt.contains("Git"));
    files.write("!");
    let edited = files.field();
    assert_ne!(prompt, edited);
    files.press("merge-ask");
    assert_eq!(files.field(), edited);
    files.press("merge-ours");
    assert!(!files.sees("merge-ask"));
    assert!(files.sent().is_empty());
    assert_eq!(files.on_disk(FILE), SOURCE);
}

#[gpui::test]
fn the_index_is_a_reference_and_each_choice_is_an_undoable_draft_edit(cx: &mut TestAppContext) {
    let mut files = conflicted(cx);
    files.wide();
    files.press("paper-body");
    files.keys("cmd-up");
    files.write("// keep\n");
    let tag = begin(&mut files);
    answer(&mut files, tag);
    files.press("merge-compare");
    for id in [
        "merge-index",
        "merge-stage-0",
        "merge-stage-1",
        "merge-stage-2",
    ] {
        assert!(files.sees(id), "{id}");
    }
    files.press("merge-compare");
    assert!(!files.sees("merge-index"));
    files.press("merge-next");
    assert!(!files.sees("merge-base"));
    files.press("merge-prev");
    files.press("merge-base");
    assert!(!files.sees("merge-base") && !files.sees("merge-next"));
    files.keys("cmd-z");
    assert!(files.sees("merge-next") && files.sees("merge-base"));
    files.press("merge-theirs");
    files.press("merge-both");
    assert!(files.sees("merge-summary") && !files.sees("merge-ours"));
    assert_eq!(files.on_disk(FILE), SOURCE);
    files.press("paper-save");
    assert_eq!(
        files.on_disk(FILE),
        "// keep\nlet basket = [\n    \"coffee\",\n    \"water\",\n    \"мёд\",\n    \"чай\",\n];\n"
    );
    assert!(!files.sees("paper-save"));
    files.work(&[(FILE, How::Changed)]);
    assert!(!files.sees("merge-open") && !files.sees("merge-summary"));
    assert!(files.sent().is_empty());
}

#[gpui::test]
fn a_late_or_replaced_merge_cannot_touch_a_newer_editor(cx: &mut TestAppContext) {
    let mut files = conflicted(cx);
    let stale = begin(&mut files);
    files.press("merge-close");
    let newer = begin(&mut files);
    answer(&mut files, stale);
    assert!(!files.sees("merge-ours"));
    answer(&mut files, newer);
    files.press("merge-compare");
    files.press("merge-base-file");
    assert!(files.sees("merge-stage-1") && !files.sees("merge-stage-0"));
    files.press("merge-ours");
    files.write_out(FILE, "saved in another window\n");
    assert!(!files.sees("merge-ours") && files.sees("take-theirs"));
    files.press("take-theirs");
    assert_eq!(files.on_disk(FILE), "saved in another window\n");
    assert!(!files.sees("paper-save"));
}

#[gpui::test]
fn a_partial_conflict_stays_manual_even_if_a_second_block_looks_valid(cx: &mut TestAppContext) {
    let mut files = conflicted(cx);
    let text = format!("<<<<<<< HEAD\n{SOURCE}");
    files.write_out(FILE, &text);
    let tag = begin(&mut files);
    files.hear(vec![Word::News(News::Merge { tag, sides: None })]);
    assert!(files.sees("merge-retry") && !files.sees("merge-ours"));
    files.press("merge-close");
    let again = begin(&mut files);
    answer(&mut files, again);
    assert!(files.sees("merge-summary") && !files.sees("merge-ours"));
    assert_eq!(files.on_disk(FILE), text);
    assert!(!files.sees("paper-save"));
}

#[gpui::test]
fn the_choice_follows_the_caret_in_the_working_text(cx: &mut TestAppContext) {
    let mut files = conflicted(cx);
    let tag = begin(&mut files);
    answer(&mut files, tag);
    assert!(files.sees("merge-base"));
    files.press("paper-body");
    files.keys("cmd-down up up up");
    assert!(!files.sees("merge-base"));
    files.press("merge-ours");
    assert!(files.sees("merge-base") && !files.sees("merge-next"));
    files.press("paper-save");
    let (unchanged, _) = SOURCE.rsplit_once("<<<<<<< HEAD").unwrap();
    assert_eq!(
        files.on_disk(FILE),
        format!("{unchanged}    \"мёд\",\n];\n")
    );
}
