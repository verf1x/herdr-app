//! What the window, the engine and a provider see before and after restart.
use super::*;

fn send_attachments(cx: &mut TestAppContext, agent: &'static str) {
    let mut rig = Rig::new(&format!("send-files-{agent}"), USUAL);
    if agent == "kimi" {
        rig.install_acp(".kimi-code/bin", "kimi");
    }
    let mut observer = rig.view();
    observer.begin(&rig, agent);
    let image = rig.root.join("work/tea cup.png");
    let file = rig.root.join("work/order.txt");
    image::RgbImage::new(72, 40).save(&image).unwrap();
    std::fs::write(&file, "Shop").unwrap();
    let paths = vec![image.clone(), file.clone()];
    let attached = paths
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect::<Vec<_>>();
    let prompt = format!(
        "show tea\n\n[Image: {}]\n[File: {}]",
        image.display(),
        file.display()
    );
    let mut r = open(cx, &rig);
    r.scene.press("attach");
    r.scene.cx.simulate_path_prompt_response(|_| Some(paths));
    r.scene.cx.run_until_parked();
    assert!(r.scene.sees("file: order.txt") && r.scene.sees("picture: tea cup.png"));
    r.post("show tea");
    r.done(agent, &prompt);
    let input = std::fs::read(rig.root.join("agent/attachments.json")).unwrap();
    let input: serde_json::Value = serde_json::from_slice(&input).unwrap();
    let parts = input.as_array().unwrap();
    assert!(parts.iter().any(|b| b["text"] == prompt), "{input}");
    let pictures = parts
        .iter()
        .filter(|b| b["type"] == "localImage" || b["type"] == "image")
        .collect::<Vec<_>>();
    assert_eq!(pictures.len(), 1, "{input}");
    let picture = pictures[0];
    match agent {
        "codex" => assert_eq!(picture["path"], attached[0]),
        "claude" => {
            assert_eq!(picture["source"]["media_type"], "image/png");
            assert!(
                picture["source"]["data"]
                    .as_str()
                    .unwrap()
                    .starts_with("iVBORw0KGgo")
            );
        }
        _ => {
            assert_eq!(picture["mimeType"], "image/png");
            assert!(picture["data"].as_str().unwrap().starts_with("iVBORw0KGgo"));
        }
    }
    let check = |r: &mut Real| {
        r.scene.frame(280);
        r.scene.shell.read_with(&r.scene.cx, |s, cx| {
            let f = s.model.read(cx).here().unwrap().feed.read(cx);
            let users = (0..)
                .map_while(|i| f.rows().item(i))
                .filter_map(|i| match &i.body {
                    Body::User(u) => Some(u),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(users.len(), 1);
            assert_eq!(users[0].text, "show tea");
            assert_eq!(users[0].files, attached);
        });
        assert!(r.scene.sees("message-file-0"));
        r.scene.press("shot-0");
        assert!(r.scene.sees("picture"));
        r.scene.press("large-close");
        assert!(!r.scene.sees("picture"));
    };
    check(&mut r);
    drop(r);
    drop(observer);
    rig.crash();
    rig.again();
    let mut r = open(cx, &rig);
    r.done(agent, &prompt);
    check(&mut r);
}

#[gpui::test]
fn claude_receives_the_picture_and_the_two_paths(cx: &mut TestAppContext) {
    send_attachments(cx, "claude")
}

#[gpui::test]
fn codex_receives_the_picture_and_the_two_paths(cx: &mut TestAppContext) {
    send_attachments(cx, "codex")
}

#[gpui::test]
fn acp_receives_the_picture_and_the_two_paths(cx: &mut TestAppContext) {
    send_attachments(cx, "kimi")
}
