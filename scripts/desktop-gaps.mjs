// node scripts/desktop-gaps.mjs [coverage.json] [--json]
// Report gaps in log evidence only. No classification implies acceptance.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

// These paths hide their OS requirements behind a harness or a parent module.
const platformOnly = new Set([
  "web/tests/page.rs", // WebKit runs only on macOS.
  "desk/tests/system_access.rs", // The accessibility probe runs on macOS and Windows.
  "desk/tests/system_access/probe.rs",
  "desk/tests/system_access/win.rs",
  "web/src/chromium/pipe/desktop.rs",
  "web/tests/support/pipe_peer.rs",
  "client/tests/support/console.rs",
  "desk/tests/support/wsl_explorer.rs",
  "scripts/test-native-windows.ps1",
  "scripts/test-native-wsl",
]);

function scopeOf(path, test) {
  if (platformOnly.has(path)) return "platform-specific";
  if (path === "papers/src/tools.rs" &&
      test === "what_macos_knows_is_made_into_what_the_window_does") return "platform-specific";
  if (path === "desk/tests/window/files.rs" &&
      test === "a_new_picture_supersedes_the_old_only_when_it_is_ready") return "platform-specific";
  if (path === "web/src/chromium/pipe.rs" &&
      test === "a_new_windows_process_can_use_both_ends_of_the_browser_transport") return "platform-specific";
  if (/(?:^|\/)(?:phone|mobile|ios|android)(?:\/|\.|$)|^scripts\/test-native-phone(?:-|$)/.test(path)) return "mobile";
  if (/(?:^|\/)(?:gpui-pre-)?(?:windows|wsl|linux|macos|mac|apple)(?:\/|\.|$)/.test(path)) return "platform-specific";
  if (/^(?:(?:\.\.\/)?(?:src\/native(?:\/|\.rs$)|tests\/native_clipboard\.rs$)|(?:desk|feed|web|papers)\/|bench\/window\/|scripts\/test-native-window$)/.test(path)) return "desktop";
  return "ambiguous";
}

function outstanding(row) {
  const sources = new Set(row.checks.map(c => c.path));
  const pending = row.checks.filter(c => c.status !== "matched").map(({ path, status, test }) => ({
    path, status, test, scope: status === "ambiguous" || !path ? "ambiguous" : scopeOf(path, test),
  }));
  if (row.unsupported || !row.checks.length) {
    // Non-Rust scripts may be the only named source. Never attribute prose
    // left over after a matched check to that check's file.
    const source = row.testHere ?? "";
    for (const [, path] of source.matchAll(/`([\w./-]+\/[\w./-]+)(?: --[^`]*)?`/g)) {
      if (sources.has(path)) continue;
      sources.add(path);
      pending.push({ path, status: "unparsed", scope: scopeOf(path) });
    }
    const prose = source.replace(/`[^`]*`/g, " ");
    if (/\b(?:manual(?:ly)?|by hand)\b/i.test(prose)) {
      pending.push({ status: "unparsed", scope: "manual" });
    }
  }
  if (!pending.length) pending.push({ status: "unparsed", scope: "ambiguous" });
  return pending;
}

const order = ["failed", "ignored", "missing", "ambiguous", "unparsed"];

export function gaps(input) {
  const status = { failed: 0, ignored: 0, missing: 0, partial: 0 };
  const scopes = { desktop: 0, mobile: 0, "platform-specific": 0, manual: 0, ambiguous: 0 };
  const rows = [];
  const buckets = new Map();
  const ids = new Set();
  for (const row of input.rows) {
    const { id, line, result } = row;
    if (!id || ids.has(id)) throw new Error(`Invalid or duplicate ID: ${id}`);
    ids.add(id);
    if (row.status === "matched") continue;
    if (!Object.hasOwn(status, row.status)) throw new Error(`Unknown status: ${row.status}`);
    const checks = outstanding(row);
    const scope = checks.every(c => c.scope === checks[0].scope) ? checks[0].scope : "ambiguous";
    rows.push({ id, line, result, status: row.status, scope, checks });
    status[row.status]++;
    scopes[scope]++;
    for (const check of checks) {
      if (!order.includes(check.status)) throw new Error(`Unknown check status: ${check.status}`);
      if (!check.path) continue;
      const key = check.status + ":" + check.path;
      const bucket = buckets.get(key) ?? { path: check.path, status: check.status, scope: check.scope, ids: [] };
      if (bucket.scope !== check.scope) bucket.scope = "ambiguous";
      if (bucket.ids.at(-1) !== id) bucket.ids.push(id);
      buckets.set(key, bucket);
    }
  }
  const priorities = [...buckets.values()].sort((a, b) =>
    order.indexOf(a.status) - order.indexOf(b.status) || b.ids.length - a.ids.length || a.path.localeCompare(b.path));
  return { reference: input.reference, status, scopes, priorities, rows };
}

export function summary({ status, scopes, rows, priorities }) {
  const labels = { failed: "ошибки", ignored: "пропуски", missing: "нет результата", ambiguous: "неоднозначно", unparsed: "нужна сверка" };
  return [
    `Строки с пробелами – ${rows.length}. Ошибки – ${status.failed}, пропущено – ${status.ignored}, нет результата – ${status.missing}, частичное покрытие – ${status.partial}.`,
    `Настольные – ${scopes.desktop}, мобильные – ${scopes.mobile}, зависят от ОС – ${scopes["platform-specific"]}, ручные – ${scopes.manual}, неоднозначно – ${scopes.ambiguous}.`,
    ...(priorities.length ? ["Первые пути для проверки по числу затронутых строк в каждой группе"] : []),
    ...order.flatMap(status => priorities.filter(p => p.status === status).slice(0, 2)).map(p => `- ${p.path} – ${labels[p.status]} (${p.ids.length})`),
    "Сводка по журналам не подтверждает прохождение сценариев.",
  ].join("\n");
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  const input = args.find(arg => arg !== "--json") ?? new URL("../.evidence/desktop-coverage.json", import.meta.url);
  const report = gaps(JSON.parse(readFileSync(input, "utf8")));
  console.log(args.includes("--json") ? JSON.stringify(report, null, 2) : summary(report));
}
