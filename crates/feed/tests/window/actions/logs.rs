use super::*;

fn opened(cx: &mut TestAppContext, command: &str, output: &str) -> Scene {
    let mut task = step(run(command), StepState::Done);
    task.out = output.to_owned();
    let mut scene = working(cx, vec![said("u", "run"), item("cmd", Body::Step(task))]);
    scene.cx.update(|_, cx| {
        scene
            .feed
            .update(cx, |feed, cx| assert!(feed.show_step("cmd", cx)));
    });
    scene.rest();
    scene
}

/// Run explicitly on a quiet machine. Compare the median of seven hot frames.
#[gpui::test]
#[ignore = "timing probe, run with --ignored --nocapture --test-threads=1"]
fn measure_long_log(cx: &mut TestAppContext) {
    for lines in [5_000, 50_000] {
        let output = (0..lines)
            .map(|i| format!("shop log {i}\n"))
            .collect::<String>();
        let mut scene = opened(cx, "shop test", &output);
        assert!(scene.sees("log-output"));
        if scene.sees("expand-output") {
            scene.click("expand-output");
            assert!(scene.sees("block-output-0") && scene.sees("collapse-output"));
        }
        let mut times = [0; 7];
        for time in &mut times {
            scene.cx.run_until_parked();
            *time = scene.cx.update(|window, cx| {
                let begin = std::time::Instant::now();
                scene.feed.update(cx, |_, cx| cx.notify());
                window.draw(cx).clear(cx);
                begin.elapsed().as_micros()
            });
        }
        times.sort();
        eprintln!(
            "{lines} lines ({} bytes), median {} us, {times:?}",
            output.len(),
            times[3]
        );
    }
}

fn scroll(scene: &mut Scene, pane: &'static str, amount: f32) {
    let position = scene.cx.debug_bounds(pane).unwrap().center();
    scene.cx.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(amount))),
        ..Default::default()
    });
    scene.rest();
}

fn select(scene: &mut Scene, block: &'static str, height: f32) -> String {
    let area = scene.cx.debug_bounds(block).unwrap();
    let left = gpui::MouseButton::Left;
    let none = Modifiers::default();
    let from = area.origin + point(px(1.), px(8.));
    let to = area.origin + point(px(280.), px(height));
    scene.cx.simulate_mouse_down(from, left, none);
    scene.cx.simulate_mouse_move(to, left, none);
    scene.cx.simulate_mouse_up(to, left, none);
    scene.rest();
    scene.cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-c"
    } else {
        "ctrl-c"
    });
    scene.copied()
}

#[gpui::test]
fn a_long_log_shows_both_ends_then_scrolls_the_full_literal_text(cx: &mut TestAppContext) {
    let output = format!("**start**\n{}last line\n", "a line\n".repeat(5_001));
    let mut scene = opened(cx, "shop test", &output);
    assert!(scene.sees("expand-output") && !scene.sees("block-output-0"));
    let height = f32::from(scene.cx.debug_bounds("step-output").unwrap().size.height);
    let ends = select(&mut scene, "step-output", height - 8.);
    assert!(
        ends.starts_with("**start**") && ends.contains('…') && ends.contains("last line"),
        "{ends:?}"
    );
    scene.click("expand-output");
    assert!(scene.sees("block-output-0") && !scene.sees("block-output-30"));
    assert_eq!(select(&mut scene, "block-output-0", 8.), "**start**");
    let third = 8. + 2. * (feed::look::code_size() + 6.);
    assert_eq!(
        select(&mut scene, "block-output-0", third),
        "**start**\na line\na line"
    );
    scroll(&mut scene, "log-output", -3_000.);
    assert!(!scene.sees("block-output-0"));
    scroll(&mut scene, "log-output", -1_000_000.);
    assert!(scene.sees("block-output-91"));
    scene.click("copy-output-cmd");
    assert!(scene.copied() == output);
    scene.click("collapse-output");
    assert!(scene.sees("expand-output") && !scene.sees("block-output-0"));
    scene.click("expand-output");
    assert!(scene.sees("block-output-91"));
}

#[gpui::test]
fn a_giant_line_and_a_giant_command_open_and_copy_independently(cx: &mut TestAppContext) {
    let command = format!("echo {}  ", "☀雪🛒".repeat(100_000));
    let output = format!("first {} last  ", "🛒雪☀".repeat(100_000));
    let mut scene = opened(cx, &command, &output);
    assert!(scene.sees("expand-command") && scene.sees("expand-output"));
    scene.click("expand-command");
    scene.click("expand-output");
    assert!(scene.sees("block-command-0") && scene.sees("block-output-0"));
    scroll(&mut scene, "log-output", -2_000.);
    assert!(scene.sees("block-command-0") && !scene.sees("block-output-0"));
    scene.click("copy-output-cmd");
    assert!(scene.copied() == output);
    scene.click("copy-command-cmd");
    assert!(scene.copied() == command);
}

#[gpui::test]
fn the_same_log_keeps_its_anchor_and_copies_new_bytes_after_a_replacement(cx: &mut TestAppContext) {
    let step_with = |text: &str| {
        let mut task = step(run("shop test"), StepState::Runs);
        task.out = text.to_owned();
        item("cmd", Body::Step(task))
    };
    let output = "test start\n".repeat(5_100);
    let mut scene = working(
        cx,
        vec![
            said("u", "run"),
            step_with(&output),
            text("more", &"other paragraphs\n\n".repeat(120)),
        ],
    );
    scene.cx.update(|_, cx| {
        scene
            .feed
            .update(cx, |feed, cx| assert!(feed.show_step("cmd", cx)));
    });
    scene.rest();
    let top = |s: &Scene| {
        s.feed
            .read_with(&s.cx, |f, _| f.list().logical_scroll_top())
    };
    let anchor = top(&scene);
    scene.click("expand-output");
    scroll(&mut scene, "log-output", -1_000.);
    assert_eq!(top(&scene), anchor);
    let visible = (0..20)
        .map(|i| format!("block-output-{i}"))
        .find(|id| scene.sees(id))
        .unwrap();
    let key: &'static str = visible.leak();
    let before = scene.cx.debug_bounds(key).unwrap().top();
    let more = format!("{output}{}", "last step\n".repeat(800));
    scene.tell(step_with(&more));
    assert_eq!(scene.cx.debug_bounds(key).unwrap().top(), before);
    assert_eq!(top(&scene), anchor);
    let replacement = more.replace("test start", "other test");
    scene.tell(step_with(&replacement));
    scene.click("copy-output-cmd");
    assert!(scene.copied() == replacement);
    scroll(&mut scene, "log-output", 1_000_000.);
    assert_eq!(select(&mut scene, "block-output-0", 8.), "other test");
    scene.tell(step_with("final\n"));
    assert!(scene.sees("step-output") && !scene.sees("expand-output"));
    assert_eq!(top(&scene), anchor);
}

#[gpui::test]
fn a_selection_between_virtual_blocks_keeps_the_literal_line_break(cx: &mut TestAppContext) {
    for ending in ["ab\n", "a\n\n", "a\r\n"] {
        let first = format!("{}{ending}", "雪".repeat(127));
        let output = format!("{first}next\n{}", "text\n".repeat(5_000));
        let mut scene = opened(cx, "shop test", &output);
        scene.click("expand-output");
        let first_top = scene.cx.debug_bounds("block-output-0").unwrap().top();
        let next = scene.cx.debug_bounds("block-output-1").unwrap().top();
        let copied = select(
            &mut scene,
            "block-output-0",
            f32::from(next - first_top) + 8.,
        );
        assert_eq!(copied, format!("{first}next"));
    }
}

#[gpui::test]
fn a_virtual_boundary_does_not_insert_a_line_into_utf8(cx: &mut TestAppContext) {
    // The nominal byte boundary is inside the last three-byte character.
    let first = format!("a{}", "雪".repeat(128));
    let output = format!("{first}next\n{}", "text\n".repeat(5_000));
    let mut scene = opened(cx, "shop test", &output);
    scene.click("expand-output");
    let top = scene.cx.debug_bounds("block-output-0").unwrap().top();
    let next = scene.cx.debug_bounds("block-output-1").unwrap().top();
    let copied = select(&mut scene, "block-output-0", f32::from(next - top) + 8.);
    assert_eq!(copied, format!("{first}next"));
}

#[gpui::test]
fn searching_opens_the_inner_list_at_the_matching_part(cx: &mut TestAppContext) {
    let output = format!(
        "{}Found in the middle\n{}",
        "start\n".repeat(6_400),
        "end\n".repeat(6_400)
    );
    let mut scene = opened(cx, "shop test", &output);
    scene.cx.update(|_, cx| {
        scene.feed.update(cx, |feed, cx| {
            feed.seek(Phrase::new("found in the middle"), cx);
            assert!(feed.show(1, cx));
        })
    });
    scene.rest();
    assert!(scene.sees("block-output-100") && !scene.sees("block-output-0"));
    assert_eq!(
        select(&mut scene, "block-output-100", 8.),
        "Found in the middle"
    );
    scene.click("collapse-output");
    assert!(scene.sees("expand-output"));
    scene
        .cx
        .update(|_, cx| scene.feed.update(cx, |feed, cx| assert!(feed.show(1, cx))));
    scene.rest();
    assert!(scene.sees("block-output-100"));
}
