import { test } from "node:test";
import assert from "node:assert/strict";
import { analyze } from "./desktop-coverage.mjs";

const row = (id, tests) => `| ${id} | action | code | checked there | ${tests} | \`done\` |`;
const baseline = (...ids) => ids.map((id) => ({ id, result: "not-run" }));
const log = (text, path = "run.log") => ({ path, text });

test("resolves unique feed declarations without hiding failures or uncertainty", () => {
  const paths = (name) => ({
    first: ["feed/src/a.rs"],
    second: ["feed/src/b.rs"],
    duplicate: ["feed/src/a.rs", "feed/src/b.rs"],
    helper: ["feed/src/a.rs"],
  })[name] ?? [];
  const rust = (path) => path === "feed/src/a.rs"
    ? "    #[test]\n    fn first() {}\n    fn helper() {}\n    #[test]\n    fn duplicate() {}\n"
    : "    #[test]\n    fn second() {}\n    #[test]\n    fn\n    duplicate() {}\n";
  const report = analyze(baseline("CF-58", "CF-59"), [
    row("CF-58", "feed: `first`, `second` and `feed/tests/window.rs` `opens`"),
    row("CF-59", "feed: `duplicate`, `helper`, `missing` and `feed/tests/window.rs` `opens`"),
  ].join("\n"), [log("Running unittests src/lib.rs (/tmp/feed)\ntest a::first ... FAILED\ntest b::second ... ok\nRunning tests/window.rs (/tmp/window)\ntest opens ... ok\n")], rust, paths);
  assert.deepEqual(report.rows.map(({ status, result }) => [status, result]), [
    ["failed", "not-run"], ["partial", "not-run"],
  ]);
  assert.deepEqual(report.rows[0].checks.map(({ test }) => test), ["first", "second", "opens"]);
  assert.deepEqual(report.rows[1].checks.map(({ test }) => test), ["opens"]);
});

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

const release = [
  "running 2 tests",
  "test past::cost ... 256 MiB record",
  "peak 1.99 MB",
  "ok",
  "test weight::streams::slow ... 12 streams",
  "ok",
  "",
  "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 507 filtered out; finished in 26.76s",
].join("\n");
const costReport = (...texts) => analyze(baseline("TH-1", "TH-2"), [
  row("TH-1", "`engine/tests/whole/past.rs` `cost`"),
  row("TH-2", "`engine/tests/whole/weight/streams.rs` `slow`"),
].join("\n"), texts.map((text, i) => log(text, "release-" + i)));

test("serial nocapture evidence needs a full passing run and retains the test header line", () => {
  const report = costReport(release.replaceAll("\n", "\r\n"));
  assert.deepEqual(report.rows.map(r => [r.status, r.result]), [["matched", "not-run"], ["matched", "not-run"]]);
  assert.deepEqual(report.rows.map(r => r.checks[0].observations[0].line), [2, 5]);
  assert.equal(costReport(release, "test past::cost ... FAILED").rows[0].status, "failed");
});

test("partial, nested, overlapping and inconsistent nocapture evidence stays unresolved", () => {
  for (const sample of [
    release.slice(release.indexOf("\n")),
    release.split("\ntest result:")[0],
    "test outer::case ... nested output\n" + release,
    release.replace("26.76s", "...s"),
    release.replace("2 passed", "1 passed"),
    release.replace("0 ignored", "1 ignored"),
    release.replace("running 2", "running 3"),
    release.replace("peak 1.99 MB", "ok"),
    release.replace("peak 1.99 MB", "running 1 test"),
    release.replace("peak 1.99 MB", "     Running tests/other.rs (target/debug/other)"),
    release.replace("peak 1.99 MB", "test foreign::case ... ok"),
    release.replace("\nok\ntest", "\ntest"),
    release.replace("weight::streams::slow", "past::cost"),
    release.replace("\nok\n", "\nFAILED\n"),
    release.replace("\nok\n", "\nok\nforeign output\n"),
  ]) {
    assert.equal(costReport(sample).summary.missing, 2, sample);
  }
  assert.equal(costReport(...release.split("\nok\n")).summary.missing, 2);
});

test("combines Cargo paths across Windows and Linux without hiding a failure", () => {
  const report = analyze(baseline("TH-1"), row("TH-1", "`client/src/home.rs` `same`"), [
    log("Running unittests src/lib.rs (/tmp/client-f0f1536fb90865bb)\ntest home::same ... ok"),
    log("Running unittests src\\lib.rs (D:\\tmp\\client-2172b04ea3b343f7.exe)\r\ntest home::same ... FAILED", "win.log"),
  ]);
  assert.equal(report.rows[0].status, "failed");
  assert.equal(report.rows[0].checks[0].observations.length, 2);
});

test("recognizes root and crates-relative native references but not different source files", () => {
  const source = [
    row("TH-1", "`../src/native.rs` `panel`, `same`"),
    row("TH-2", "`src/native.rs` `panel`"),
    row("TH-3", "`desk/src/native.rs` `same`"),
  ].join("\n");
  const report = analyze(baseline("TH-1", "TH-2", "TH-3"), source, [
    log("test native::tests::panel ... ok\ntest native::tests::same ... ok"),
  ]);
  assert.deepEqual(report.rows.map(r => r.status), ["partial", "matched", "missing"]);
  assert.equal(report.rows[0].checks[0].path, "../src/native.rs");
  assert.equal(report.rows[2].checks[0].status, "ambiguous");
});

test("rejects a lone foreign binary or an unknown suite for feed names", () => {
  for (const header of ["Running unrelated.rs (/tmp/unrelated)", "", "Running unittests src/lib.rs (/tmp/other)"]) {
    const report = analyze(baseline("CF-58"), row("CF-58", "feed: `first` and `feed/tests/window.rs` `opens`"),
      [log(header + "\ntest a::first ... ok\ntest opens ... ok")],
      () => "#[test]\nfn first() {}", () => ["feed/src/a.rs"]);
    assert.deepEqual(report.rows[0].checks.map(c => c.status), ["missing", "missing"]);
  }
});

test("uses a trailing file reference for the named feed test", () => {
  const report = analyze(baseline("CF-19"), row("CF-19",
    "`feed/src/rows/tests.rs` `one_step_opens_directly_and_two_or_more_share_one_header` and " +
    "`feed/tests/window.rs` `every_step_of_an_expanded_group_is_reachable_by_wheel`, " +
    "`the_single_open_step_stays_open_when_other_calls_join_it_across_pages` in `feed/src/rows/tests.rs`, " +
    "`feed/tests/window/actions.rs` `a_run_split_across_pages_keeps_one_header_and_its_inset_on_return`"),
  [log("Running unittests src/lib.rs (/tmp/feed)\n" +
    "test rows::tests::one_step_opens_directly_and_two_or_more_share_one_header ... ok\n" +
    "test rows::tests::the_single_open_step_stays_open_when_other_calls_join_it_across_pages ... ok\n" +
    "Running tests/window.rs (/tmp/window)\n" +
    "test every_step_of_an_expanded_group_is_reachable_by_wheel ... ok\n" +
    "test actions::a_run_split_across_pages_keeps_one_header_and_its_inset_on_return ... ok")]);
  assert.equal(report.rows[0].status, "matched");
  assert.equal(report.rows[0].checks[2].path, "feed/src/rows/tests.rs");
});

test("does not count a feed window test from a different cargo binary", () => {
  const report = analyze(baseline("CF-19"), row("CF-19",
    "`feed/tests/window/actions.rs` `a_run_split_across_pages_keeps_one_header_and_its_inset_on_return`"),
  [log("Running tests/actions.rs (/tmp/actions)\n" +
    "test a_run_split_across_pages_keeps_one_header_and_its_inset_on_return ... ok")]);
  assert.equal(report.rows[0].checks[0].status, "missing");
});

test("uses the expected feed suite before checking for ambiguous names", () => {
  const report = analyze(baseline("CF-58"), row("CF-58", "feed: `first`"),
    [log("Running unittests src/lib.rs (/tmp/feed)\ntest a::first ... ok\n" +
      "Running unrelated.rs (/tmp/unrelated)\ntest b::first ... FAILED")],
    () => "#[test]\nfn first() {}", () => ["feed/src/a.rs"]);
  assert.equal(report.rows[0].status, "matched");
  assert.deepEqual(report.rows[0].checks[0].observations.map(o => o.test), ["a::first"]);
});
