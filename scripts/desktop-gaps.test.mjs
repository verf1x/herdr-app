import { test } from "node:test";
import assert from "node:assert/strict";
import { gaps, summary } from "./desktop-gaps.mjs";

const check = (path, status = "missing") => ({ path, status, test: "probe" });
const row = (id, checks, status = "missing", testHere = "") =>
  ({ id, checks, status, testHere, result: "not-run" });

test("only outstanding checks determine scope, with explicit boundaries", () => {
  const input = { rows: [
    row("A", [check("desk/tests/window/phone.rs"), check("desk/tests/window.rs", "matched")], "partial"),
    row("B", [check("../vendor/gpui-pre-macos/src/pasteboard.rs")]),
    row("C", [check("engine/tests/windows/wsl.rs")]),
    row("D", [check("../src/native.rs", "ignored")], "ignored"),
    row("E", [check("desk/tests/window/smartphone.rs")]),
    row("F", [check("client/src/job.rs")]),
    row("G", [check("web/tests/page.rs", "matched")], "matched"),
  ] };
  const original = structuredClone(input);
  const report = gaps(input);
  assert.deepEqual(input, original);
  assert.deepEqual(report.rows.map(r => r.scope),
    ["mobile", "platform-specific", "platform-specific", "desktop", "desktop", "ambiguous"]);
  assert.deepEqual(report.status, { failed: 0, ignored: 1, missing: 4, partial: 1 });
  assert.equal(report.rows.every(r => r.result === "not-run"), true);
  assert.match(summary(report), /6/);
});

test("unparsed text needs an explicit path or manual instruction", () => {
  const report = gaps({ rows: [
    row("A", [], "missing", "–"),
    row("B", [], "missing", "manual check"),
    row("C", [], "missing", "`scripts/phone/companion.py` `browse`"),
    row("D", [], "missing", "`scripts/test-native-window --speed`"),
    row("E", [check("desk/tests/window.rs"), check("engine/src/phone/tests.rs")]),
    row("F", [check("desk/tests/main.rs", "matched")], "partial", "`desk/tests/main.rs` `probe` and unknown"),
    row("G", [check("desk/tests/window.rs", "ambiguous")]),
    row("H", [], "missing", "`manual_test`"),
  ] });
  assert.deepEqual(report.rows.map(r => r.scope),
    ["ambiguous", "manual", "mobile", "desktop", "ambiguous", "ambiguous", "ambiguous", "ambiguous"]);
});

test("priorities put failures first and count distinct rows per path", () => {
  const rows = [
    row("A", [check("web/tests/page.rs"), check("web/tests/page.rs")]),
    row("B", [check("web/tests/page.rs")]),
    row("C", [check("engine/tests/windows.rs", "failed")], "failed"),
    row("D", [check("desk/tests/window.rs", "matched"), check("web/tests/page.rs", "ignored")], "partial"),
  ];
  const report = gaps({ rows });
  assert.equal(report.priorities[0].status, "failed");
  assert.deepEqual(report.priorities.find(p => p.status === "missing").ids, ["A", "B"]);
  assert.ok(report.priorities.some(p => p.status === "ignored"));
  assert.throws(() => gaps({ rows: [...rows, rows[0]] }));
  assert.throws(() => gaps({ rows: [row("X", [], "unknown")] }));
});

test("OS-only probes keep their coverage status and do not classify neighbouring tests", () => {
  const pipe = "web/src/chromium/pipe.rs";
  const paths = [
    "web/tests/page.rs", "web/src/chromium/pipe/desktop.rs", "web/tests/support/pipe_peer.rs",
    "client/tests/support/console.rs", "desk/tests/support/wsl_explorer.rs",
    "desk/tests/system_access.rs", "desk/tests/system_access/probe.rs", "desk/tests/system_access/win.rs",
    "scripts/test-native-windows.ps1", "scripts/test-native-wsl",
  ];
  const rows = paths.map(path => row(path, [check(path)]));
  const windows = "a_new_windows_process_can_use_both_ends_of_the_browser_transport";
  rows.push(row("windows", [{ ...check(pipe), test: windows }]), row("common", [check(pipe)]));
  const report = gaps({ rows });
  assert.equal(report.scopes["platform-specific"], paths.length + 1);
  assert.equal(report.scopes.desktop, 1);
  assert.equal(report.status.missing, rows.length);
  assert.equal(report.rows.at(-1).scope, "desktop");
  assert.equal(report.priorities.find(p => p.path === pipe).scope, "ambiguous");
});

test("only the named macOS conversion and image checks depend on the platform", () => {
  const papers = "papers/src/tools.rs";
  const files = "desk/tests/window/files.rs";
  const convert = "what_macos_knows_is_made_into_what_the_window_does";
  const picture = "a_new_picture_supersedes_the_old_only_when_it_is_ready";
  const report = gaps({ rows: [
    row("FI-58", [{ ...check(papers), test: convert }], "partial"),
    row("FI-59", [{ ...check(files), test: picture }], "partial"),
    row("FI-77", [{ ...check(papers), test: convert }], "partial"),
    row("A", [check(papers)]),
    row("B", [check(files)]),
    row("C", [{ ...check(files), test: convert }]),
  ] });
  assert.deepEqual(report.rows.map(r => r.scope),
    ["platform-specific", "platform-specific", "platform-specific", "desktop", "desktop", "desktop"]);
  assert.equal(report.status.partial, 3);
});
