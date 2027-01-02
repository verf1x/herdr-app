import { test } from "node:test";
import assert from "node:assert/strict";
import { analyze } from "./desktop-coverage.mjs";

const row = (id, tests) => `| ${id} | action | code | checked there | ${tests} | \`done\` |`;
const baseline = (...ids) => ids.map((id) => ({ id, result: "not-run" }));
const log = (text, path = "run.log") => ({ path, text });

test("uses Test here, matches exact names, and never reports scenario acceptance", () => {
  const source = [
    row("TH-1", "`desk/tests/window/a.rs` `exact`, `missing`"),
    row("TH-2", "`desk/tests/window/a.rs` `other`"),
    row("TH-3", "`desk/tests/window/a.rs` `exact`"),
  ].join("\n");
  const report = analyze(baseline("TH-1", "TH-2", "TH-3"), source, [
    log("test a::exact ... ok\ntest a::other_suffix ... ok\n"),
  ]);
  assert.deepEqual(report.rows.map(({ status, result }) => [status, result]), [
    ["partial", "not-run"],
    ["missing", "not-run"],
    ["matched", "not-run"],
  ]);
});

test("rejects ambiguous leaves and retains actual failure and ignore records", () => {
  const source = [
    row("TH-1", "`desk/tests/window/a.rs` `same`"),
    row("TH-2", "`desk/tests/window/a.rs::a::same`"),
    row("TH-3", "`desk/tests/window/a.rs` `ignored_case` and `scripts/phone/case.js`"),
    row("TH-4", "–"),
  ].join("\n");
  const report = analyze(baseline("TH-1", "TH-2", "TH-3", "TH-4"), source, [
    log("test a::same ... ok\ntest b::same ... ok\ntest ignored_case ... ignored, sandbox\n"),
    log("test a::same ... FAILED\n", "retry.log"),
  ]);
  assert.deepEqual(report.rows.map(({ status }) => status), [
    "missing", "failed", "ignored", "missing",
  ]);
  assert.equal(report.rows[0].checks[0].status, "ambiguous");
  assert.deepEqual(report.rows[1].checks[0].observations.map(({ status }) => status), [
    "ok", "FAILED",
  ]);
  assert.equal(report.rows[2].unsupported, true);
});

test("preserves non-Rust checks as gaps and rejects a missing source row", () => {
  const source = row("TH-1", "`desk/tests/window/a.rs` `exact` and checked by mouse");
  assert.equal(analyze(baseline("TH-1"), source, [
    log("test a::exact ... ok\n"),
  ]).rows[0].status, "partial");
  assert.throws(() => analyze(baseline("TH-2"), source, []), /TH-2/);
});

test("identical Rust names in distinguishable Cargo binaries stay ambiguous", () => {
  const report = analyze(baseline("TH-1"), row("TH-1", "`desk/src/lib.rs` `same`"), [
    log([
      "     Running unittests src/lib.rs (target/debug/deps/desk-f0f1536fb90865bb)",
      "test tests::same ... ok",
      "     Running unittests src/lib.rs (target/debug/deps/talk-2172b04ea3b343f7)",
      "test tests::same ... ok",
    ].join("\n")),
  ]);
  assert.equal(report.rows[0].checks[0].status, "ambiguous");
});
