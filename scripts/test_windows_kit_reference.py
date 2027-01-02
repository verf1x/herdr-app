"""Offline checks for the JS Kit profile. Never start the window or engine."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import windows_smoke as smoke
import windows_kit_reference as kit


class Reference(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = root = Path(tmp.name).resolve()
        local = root / "local"
        local.mkdir()
        self.env = smoke.environment(root, local, root, "classic", {"SystemRoot": str(root)})
        self.source = root / "source"
        self.source.mkdir()
        self.engine = root / "herdr-kitd.exe"
        self.engine.write_bytes(b"fixture")
        (self.source / "platform.js").write_text("nativeWindows = false")
        (self.source / "locale.js").write_text('"en"')
        (self.source / "main.js").write_text("import { checking, props, run, theme }\n  draw(cx) {\n    const t = theme();\n    const side = SIDES[this.name];")
        (self.source / "engine.js").write_text('export const BIN = 1; this.call("sub", { topic }).then(d => { if (this.heard(topic, d) !== false) cx.notify(); }')

    def test_only_the_test_copy_is_instrumented_and_neighbor_stays_intact(self):
        with smoke.guard_neighbor(self.root, self.env), patch.object(kit, "MOD_SHA256", kit.digest(self.source)):
            kit.prepare(self.env, self.source, self.engine)
            profile = Path(self.env["HERDR_APP_HOME"])
            shared = json.loads((profile / "shared.json").read_bytes())
            self.assertEqual(shared["layout"], "kit")
            self.assertNotIn(kit.MARK, shared)
            layout = json.loads((profile / "layouts/kit.json").read_bytes())
            self.assertEqual(kit.node(layout, "center")["active"], "chat")
            self.assertEqual(kit.node(layout, "chat-view")["content"], {"mod":"kit","props":{"view":"chat"}})
            self.assertEqual(len(kit.node(layout, "side-view")["children"]), 13)
            mod = profile / "mods/kit"
            self.assertIn("nativeWindows = true", (mod / "platform.js").read_text())
            self.assertIn(kit.MARK, (mod / "main.js").read_text())
            self.assertIn("this.catalogSocket = ws", (mod / "engine.js").read_text())
            self.assertIn("this.part.engine.catalogSocket === this.part.engine.ws", (mod / "main.js").read_text())
            self.assertNotIn(kit.MARK, (self.source / "main.js").read_text())
            self.assertIn("home()", (mod / "engine.js").read_text())
            self.assertEqual((Path(self.env["HOME"]) / ".local/bin/herdr-kitd.exe").read_bytes(), b"fixture")

    def test_rejects_unpinned_mod(self):
        with self.assertRaisesRegex(RuntimeError, "123d489"):
            kit.prepare(self.env, self.source, self.engine)

    def test_layout_and_daemon_alone_do_not_prove_rendering(self):
        with patch.object(kit, "MOD_SHA256", kit.digest(self.source)):
            kit.prepare(self.env, self.source, self.engine)
        shared = Path(self.env["HERDR_APP_HOME"]) / "shared.json"
        state = Path(self.env["HERDR_KIT_STATE"])
        (state / "daemon.json").write_text('{"pid":1,"host":2}')
        self.assertFalse(kit.rendered(self.env))
        shared.write_text(json.dumps({kit.MARK:"wrong"}))
        self.assertFalse(kit.rendered(self.env))
        shared.write_text(json.dumps({kit.MARK:self.env["HC_SESSION"]}))
        self.assertFalse(kit.rendered(self.env))
        def report(at):
            shared.write_text(json.dumps({kit.MARK: {"session": self.env["HC_SESSION"], "at": at}}))
        report(100)
        self.assertTrue(kit.rendered(self.env))
        self.assertFalse(kit.rendered(self.env, previous=100))
        report(200)
        self.assertTrue(kit.rendered(self.env, previous=100))
