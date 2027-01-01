import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const cli = fileURLToPath(new URL("./desktop-parity.mjs", import.meta.url));
const additions = fileURLToPath(new URL("../docs/desktop/parity-scenarios.json", import.meta.url));

function check(path = additions) {
  return spawnSync(process.execPath, [cli, "check", path], { encoding: "utf8" });
}

function checkMutation(context, mutate) {
  const directory = mkdtempSync(join(tmpdir(), "desktop-parity-"));
  context.after(() => rmSync(directory, { recursive: true }));
  const file = join(directory, "scenarios.json");
  const rows = JSON.parse(readFileSync(additions, "utf8").replace(/^\uFEFF/, ""));
  mutate(rows);
  writeFileSync(file, JSON.stringify(rows));
  return check(file);
}

test("проверка принимает 1562 исходных ID в 32 разделах и 29 сценариев #4", () => {
  const result = check();
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /1562.*32.*29/);
});

test("повтор ID отклоняется", (context) => {
  const result = checkMutation(context, (rows) => { rows.push(rows[0]); });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Повтор.*DESK-1/);
});

test("пропуск сценария из #4 отклоняется", (context) => {
  const result = checkMutation(context, (rows) => { rows.pop(); });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Пропущен.*DESK-29/);
});

test("подмена результата проверки отклоняется", (context) => {
  const result = checkMutation(context, (rows) => { rows[0].result = "passed"; });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /проверка ещё не проводилась/);
});

test("ссылка на несуществующую исходную строку отклоняется", (context) => {
  const result = checkMutation(context, (rows) => { rows[0].related = ["TH-999"]; });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /неверная связь/);
});

test("подмена источника решения отклоняется", (context) => {
  const result = checkMutation(context, (rows) => { rows[0].source = "https://example.com"; });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /нужна ссылка на согласование/);
});
