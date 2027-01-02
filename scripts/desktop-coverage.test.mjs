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

test("with_each requires both exact variants from the same unambiguous module", () => {
  const source = row("TH-1", "`engine/tests/whole/later/sample.rs` `agent_case`");
  const rust = () => [
    "with_each! {",
    "    agent_case(rig, view, USUAL) {",
    "        assert!(true);",
    "    }",
    "}",
  ].join("\n");
  const analyzePair = (lines) => analyze(baseline("TH-1"), source, [log(lines.join("\n"))], rust).rows[0];
  const claude = "test sample::agent_case::claude ... ok";
  const codex = "test sample::agent_case::codex ... ok";

  assert.equal(analyzePair([claude, codex]).status, "matched");
  assert.equal(analyzePair([claude]).status, "partial");
  assert.equal(analyzePair([claude.replace("ok", "ignored"), codex]).status, "partial");
  assert.equal(analyzePair([claude.replace("ok", "ignored")]).status, "ignored");
  assert.equal(analyzePair([claude, codex.replace("ok", "FAILED")]).status, "failed");
  assert.equal(analyzePair([claude, codex.replace("sample::", "different::")]).checks[0].status, "ambiguous");
  assert.equal(analyzePair([claude, codex, claude.replace("sample::", "different::")]).checks[0].status, "ambiguous");
});

test("similar Rust names without a with_each declaration are left unresolved", () => {
  const source = [
    row("TH-1", "`engine/tests/whole/later/sample.rs` `agent_case`"),
    row("TH-2", "`desk/tests/window/sample.rs` `agent_case`"),
  ].join("\n");
  const report = analyze(baseline("TH-1", "TH-2"), source, [
    log("test agent_case::claude ... ok\ntest agent_case::codex ... ok"),
  ], () => "fn agent_case() {}");
  assert.deepEqual(report.rows.map(({ status }) => status), ["missing", "missing"]);
});

test("compact kit declarations require exact paired results inside with_each", () => {
  const source = row("KI-32", "`engine/tests/whole/kit.rs` `kit_from_its_own_host`");
  const declaration = "    kit_from_its_own_host(rig,view,USUAL){";
  const rust = ["with_each! {", declaration, "    }", "}"].join("\r\n");
  const claude = "test kit::kit_from_its_own_host::claude ... ok";
  const codex = "test kit::kit_from_its_own_host::codex ... ok";
  const check = (code, ...results) =>
    analyze(baseline("KI-32"), source, [log(results.join("\n"))], () => code).rows[0];

  assert.equal(check(rust, claude, codex).status, "matched");
  assert.equal(check(rust, claude, codex.replace("codex", "codex_extra")).status, "partial");
  assert.equal(check(rust, claude, codex.replace("ok", "FAILED")).status, "failed");
  assert.equal(check(declaration, claude, codex).status, "missing");
  assert.equal(check(rust.replace("){", ");"), claude, codex).status, "missing");
  assert.equal(check(rust.replace("    kit_", "        kit_"), claude, codex).status, "missing");
});
