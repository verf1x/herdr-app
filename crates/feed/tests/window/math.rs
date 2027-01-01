use super::*;

fn typeset(scene: &mut Scene, on: bool) {
    scene
        .feed
        .update(&mut scene.cx, |f, cx| f.render_math(on, cx));
    scene.rest();
}

#[gpui::test]
fn copying_an_inline_expression_keeps_its_delimiters_and_the_surrounding_words(
    cx: &mut TestAppContext,
) {
    let source = r"First $x^2$ then \(\frac{a}{b}\) and end.";
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![text("a", source)]);
    assert!(!scene.sees("inline-math"));
    typeset(&mut scene, true);
    assert!(scene.sees("inline-math"));
    let copied = scene.select((0, -8.), (0, 480.), 1);
    assert_eq!(copied, source);
    let menu = scene.copies_at(0);
    assert!(menu.iter().any(|entry| entry == source));
    typeset(&mut scene, false);
    assert!(!scene.sees("inline-math"));
}

#[gpui::test]
fn multiline_and_fenced_formulae_keep_the_source_for_copy(cx: &mut TestAppContext) {
    for source in [
        "$$\n\\frac{a_1}{\\sqrt{b}}\n$$",
        r"$$x_2^3$$",
        r"\[a^2+b^2=c^2\]",
        "\\[\n\\sum_{k=1}^n k\n\\]",
        "```math\n\\int_0^1 x^2 dx\n```",
    ] {
        let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![text("a", source)]);
        typeset(&mut scene, true);
        assert!(scene.sees("display-math"), "{source}");
        let layout = scene.cx.debug_bounds("display-math").unwrap();
        assert!(layout.size.width > px(10.) && layout.size.height > px(12.));
        assert!(
            scene.copies_at(0).iter().any(|entry| entry == source),
            "{source}"
        );
    }
}

#[gpui::test]
fn user_prompts_currency_commands_and_fences_are_not_formulae(cx: &mut TestAppContext) {
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![
            said("u", r"Use $x^2$ and \(\alpha\)"),
            text("p", r"Price $5 and $10. Then \$x^2\$ or `$x^2$`."),
            text("s", "```sh\necho $HOME $PWD $x^2$\n```"),
            text("m", r"$\badmacro{x}$"),
        ],
    );
    typeset(&mut scene, true);
    assert!(!scene.sees("inline-math") && !scene.sees("display-math"));
}
