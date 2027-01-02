import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const revision = "dacf1bc53c9047129b4af040428d4029a33ef4cb";
const reference = `${revision}:docs/native/parity.md`;
const name = "[A-Za-z_][A-Za-z0-9_]*(?:::[A-Za-z_][A-Za-z0-9_]*)*";
const rustReference = new RegExp(`^([\\w./-]+\\.rs)(?:::(${name}))?$`);
const rustName = new RegExp(`^${name}$`);
const resultLine = new RegExp(`^test (${name}) \\.\\.\\. (ok|FAILED|ignored)(?:, .+)?$`);

function sourceRows(markdown) {
  const rows = new Map();
  for (const [index, line] of markdown.split(/\r?\n/).entries()) {
    const cells = /^\| ([A-Z]{2}-\d+) \| (.+) \|$/.exec(line);
    if (!cells) continue;
    const [, id, body] = cells;
    const columns = body.split(" | ");
    if (columns.length !== 5 || rows.has(id)) {
      throw new Error(`${id}: неоднозначная строка источника`);
    }
    rows.set(id, { testHere: columns[3], line: index + 1 });
  }
  return rows;
}

function sourceChecks(testHere, feedPath) {
  if (testHere === "–") return { checks: [], unsupported: false };
  const checks = new Map();
  let path;
  let previousPath;
  let foundName = false;
  let unsupported = false;
  let feed = /^feed:\s*/.test(testHere);
  const tokens = testHere.replace(/^feed:\s*/, "").split(/(`[^`]+`)/);
  for (let index = 0; index < tokens.length; index++) {
    const token = tokens[index];
    if (!token.startsWith("`")) {
      if (!/^(?:[\s,;.]|\band\b)*$/.test(token)) {
        unsupported = true;
        path = undefined;
        feed = false;
      }
      continue;
    }
    const value = token.slice(1, -1);
    const trailingPath = rustName.test(value) && /^\s+in\s+$/.test(tokens[index + 1] ?? "")
      ? rustReference.exec(tokens[index + 2]?.slice(1, -1) ?? "") : null;
    if (trailingPath && !trailingPath[2]) {
      if (previousPath && !foundName) unsupported = true;
      const location = trailingPath[1];
      checks.set(`${location}:${value}`, { path: location, test: value });
      index += 2;
      continue;
    }
    const reference = rustReference.exec(value);
    if (reference) {
      feed = false;
      if (previousPath && !foundName) unsupported = true;
      [, path] = reference;
      previousPath = path;
      foundName = false;
    }
    const test = reference ? reference[2] : value;
    if (feed && rustName.test(test) && !test.includes("::")) {
      const location = feedPath(test);
      if (location) checks.set(`${location}:${test}`, { path: location, test });
      else unsupported = true;
      continue;
    }
    if (path && test && rustName.test(test)) {
      checks.set(`${path}:${test}`, { path, test });
      foundName = true;
    } else if (!reference) {
      unsupported = true;
      path = undefined;
    }
  }
  return { checks: [...checks.values()], unsupported: unsupported || Boolean(previousPath && !foundName) };
}

const leaf = (test) => test.split("::").at(-1);

// A bare "ok" can be arbitrary test output. Only infer split successes in
// a single serial run whose unique headers exactly account for its total.
function splitResults(lines) {
  const starts = lines.flatMap((line, i) => /^\s*running \d+ tests?\b/.test(line) ? [i] : []);
  if (starts.length !== 1) return;
  const [start] = starts;
  if (lines.slice(0, start).some(line => /^\s*(?:test\s|ok$|FAILED$|ignored$)/.test(line))) return;
  const count = /^running (\d+) tests?$/.exec(lines[start])?.[1];
  if (!count) return;
  const header = new RegExp(`^test (${name}) \\.\\.\\.(?: .*)?$`);
  const summary = /^test result: ok\. (\d+) passed; 0 failed; 0 ignored; 0 measured; \d+ filtered out; finished in \d+(?:\.\d+)?s$/;
  const seen = new Set();
  const split = new Map();
  let pending;
  for (let i = start + 1; i < lines.length; i++) {
    const line = lines[i];
    const total = summary.exec(line);
    if (total) {
      if (pending || seen.size !== Number(count) || total[1] !== count) return;
      if (lines.slice(i + 1).some(l => l.trim())) return;
      return split;
    }
    if (!line.trim()) continue;
    if (line === "ok" && pending) {
      split.set(pending.index, pending.test);
      pending = undefined;
      continue;
    }
    if (pending) {
      if (/^\s*(?:test\s|running\s|Running\s|ok\b|FAILED\b|ignored\b|failures:|error:)/.test(line)) return;
      continue;
    }
    const match = header.exec(line);
    if (!match || seen.has(match[1])) return;
    seen.add(match[1]);
    const inline = resultLine.exec(line);
    if (!inline) pending = { index: i, test: match[1] };
    else if (inline[2] !== "ok") return;
  }
}

function indexLogs(logs) {
  const tests = new Map();
  for (const { path, text } of logs) {
    let suite;
    const lines = text.replace(/\u001b\[[0-9;]*m/g, "").split(/\r?\n/);
    const split = splitResults(lines);
    for (const [index, line] of lines.entries()) {
      // Cargo prints the binary path in parentheses. Drop its build hash.
      const running = /^\s*Running (.+) \(([^)]+)\)$/.exec(line);
      if (running) {
        const binary = running[2].split(/[\\/]/).at(-1).replace(/-[a-f0-9]{16}(?:\.exe)?$/, "");
        suite = `${running[1].replaceAll("\\", "/")} (${binary})`;
      }
      const result = resultLine.exec(line.trim());
      const inferred = split?.get(index);
      if (!result && !inferred) continue;
      const [, test, status] = result ?? [null, inferred, "ok"];
      const observations = tests.get(test) ?? [];
      observations.push({ test, status, path, line: index + 1, ...(suite && { suite }) });
      tests.set(test, observations);
    }
  }
  return tests;
}

function matchCheck(check, tests, leaves, origins) {
  const expectedSuite = check.path.startsWith("feed/src/") ? "unittests src/lib.rs (feed)"
    : /^feed\/tests\/window(?:\/.*)?\.rs$/.test(check.path) ? "tests/window.rs (window)"
    : undefined;
  const qualified = check.test.includes("::");
  const candidates = qualified ? [check.test] : leaves.get(check.test) ?? [];
  const names = expectedSuite
    ? candidates.filter((name) => tests.get(name)?.some(({ suite }) => suite === expectedSuite))
    : candidates;
  if (names.length > 1 || (!qualified && origins.get(check.test)?.size > 1)) {
    return { ...check, status: "ambiguous", names };
  }
  const observations = (tests.get(names[0]) ?? []).filter(
    ({ suite }) => !expectedSuite || suite === expectedSuite,
  );
  if (new Set(observations.map(({ suite }) => suite).filter(Boolean)).size > 1) {
    return { ...check, status: "ambiguous", names };
  }
  const results = new Set(observations.map(({ status }) => status));
  const status = results.has("FAILED") ? "failed"
    : results.has("ok") ? "matched"
    : results.has("ignored") ? "ignored"
    : "missing";
  return { ...check, status, observations };
}

const agents = ["claude", "codex"];
const wholeTestFile = /^engine\/tests\/whole\/(?:[\w-]+\/)*[\w-]+\.rs$/;

function pairedDeclarations(rust) {
  const cases = new Set();
  // The pinned source formats these top-level invocations with four spaces
  // before test declarations and an unindented closing brace.
  for (const block of rust.matchAll(/^with_each! \{\r?\n([\s\S]*?)^\}/gm)) {
    for (const [, test] of block[1].matchAll(/^ {4}([A-Za-z_]\w*)\(\w+,\s*\w+,.*\) ?\{\r?$/gm)) {
      cases.add(test);
    }
  }
  return cases;
}

function matchPair(check, tests, origins) {
  const qualified = check.test.includes("::");
  const names = new Set();
  for (const test of tests.keys()) {
    const suffix = agents.find((agent) => test.endsWith(`::${agent}`));
    if (!suffix) continue;
    const parent = test.slice(0, -suffix.length - 2);
    if ((qualified ? parent : leaf(parent)) === check.test) names.add(parent);
  }
  if (names.size > 1 || (!qualified && origins.get(check.test)?.size > 1)) {
    return [{ ...check, status: "ambiguous", names: [...names] }];
  }
  const [parent = check.test] = names;
  const variants = agents.map((agent) => matchCheck({
    ...check,
    test: `${parent}::${agent}`,
    declared: check.test,
  }, tests, new Map(), origins));
  const suites = variants.flatMap(({ observations }) =>
    observations?.map(({ suite }) => suite).filter(Boolean) ?? []);
  if (variants.some(({ status }) => status === "ambiguous") || new Set(suites).size > 1) {
    return [{ ...check, status: "ambiguous", names: variants.map(({ test }) => test) }];
  }
  return variants;
}

function group(checks, unsupported) {
  if (checks.some(({ status }) => status === "failed")) return "failed";
  const matched = checks.filter(({ status }) => status === "matched").length;
  if (matched) return matched === checks.length && !unsupported ? "matched" : "partial";
  if (checks.some(({ status }) => status === "ignored")) return "ignored";
  return "missing";
}

export function analyze(baseline, markdown, logs, readRust = () => "", feedCandidates = () => []) {
  const source = sourceRows(markdown);
  const tests = indexLogs(logs);
  const leaves = new Map();
  for (const test of tests.keys()) {
    const key = leaf(test);
    const names = leaves.get(key) ?? [];
    names.push(test);
    leaves.set(key, names);
  }

  const origins = new Map();
  const resolvedFeed = new Map();
  function feedPath(test) {
    if (!resolvedFeed.has(test)) {
      const declaration = `(?:async\\s+)?fn\\s+${test}\\s*\\(`;
      const attributed = new RegExp(
        `^([ \t]*)#\\[(?:gpui::)?test\\][ \t]*\\r?\\n\\1${declaration}`, "m",
      );
      let total = 0;
      let location;
      for (const path of feedCandidates(test)) {
        if (!/^feed\/(?:[\w-]+\/)*[\w-]+\.rs$/.test(path)) continue;
        const rust = readRust(path);
        total += [...rust.matchAll(new RegExp(`\\b${declaration}`, "g"))].length;
        if (attributed.test(rust)) location = path;
      }
      resolvedFeed.set(test, total === 1 ? location : undefined);
    }
    return resolvedFeed.get(test);
  }
  const inputs = baseline.map(({ id, result }) => {
    const row = source.get(id);
    if (!row) throw new Error(`${id}: нет строки в источнике Native`);
    const parsed = sourceChecks(row.testHere, feedPath);
    for (const { path, test } of parsed.checks) {
      const key = leaf(test);
      const paths = origins.get(key) ?? new Set();
      // The pinned Native table spells app sources relative to both the
      // repository and crates/. Keep the original spelling in each check.
      paths.add(path.replace(/^\.\.\/(?=src\/native(?:\.rs$|\/))/, ""));
      origins.set(key, paths);
    }
    return { id, result, ...row, ...parsed };
  });

  const pairs = new Map();
  function isPaired(check) {
    if (!wholeTestFile.test(check.path)) return false;
    if (!pairs.has(check.path)) pairs.set(check.path, pairedDeclarations(readRust(check.path)));
    return pairs.get(check.path).has(leaf(check.test));
  }

  const summary = { matched: 0, partial: 0, missing: 0, failed: 0, ignored: 0 };
  const rows = inputs.map((row) => {
    const checks = row.checks.flatMap((check) => isPaired(check)
      ? matchPair(check, tests, origins)
      : [matchCheck(check, tests, leaves, origins)]);
    const status = group(checks, row.unsupported);
    summary[status]++;
    return { ...row, checks, status };
  });
  return { reference, logs: logs.map(({ path }) => path), summary, rows };
}

function read(file) {
  const bytes = readFileSync(file);
  const utf16 = bytes[0] === 0xff && bytes[1] === 0xfe;
  return bytes.toString(utf16 ? "utf16le" : "utf8").replace(/^\uFEFF/, "");
}

function main([repo, ...paths]) {
  if (!repo || !paths.length) {
    throw new Error("Укажите путь к клону Herdr Native и хотя бы один журнал Rust.");
  }
  const markdown = execFileSync("git", ["-C", repo, "show", reference], {
    encoding: "utf8",
    maxBuffer: 8 * 1024 * 1024,
  });
  const baseline = read(new URL("../docs/desktop/parity-baseline.jsonl", import.meta.url))
    .trimEnd()
    .split(/\r?\n/)
    .map((line) => JSON.parse(line));
  const logs = paths.map((path) => ({ path, text: read(path) }));
  const report = analyze(baseline, markdown, logs, (path) => {
    try {
      return execFileSync("git", ["-C", repo, "show", `${revision}:crates/${path}`], {
        encoding: "utf8",
        stdio: ["ignore", "pipe", "ignore"],
      });
    } catch (error) {
      if (error.status !== 128) throw error;
      return "";
    }
  }, (test) => {
    try {
      const matches = execFileSync("git", [
        "-C", repo, "grep", "-l", "-z", "-F", "-w", test,
        revision, "--", "crates/feed",
      ], { encoding: "utf8" });
      return matches.split("\0").filter(Boolean).map((path) => path.slice(`${revision}:crates/`.length));
    } catch (error) {
      if (error.status !== 1) throw error;
      return [];
    }
  });
  const folder = new URL("../.evidence/", import.meta.url);
  mkdirSync(folder, { recursive: true });
  const output = new URL("desktop-coverage.json", folder);
  writeFileSync(output, JSON.stringify(report, null, 2) + "\n");
  console.log(JSON.stringify(report.summary));
  console.log(fileURLToPath(output));
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
