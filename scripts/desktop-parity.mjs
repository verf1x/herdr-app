import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const revision = "dacf1bc53c9047129b4af040428d4029a33ef4cb";
const sourcePath = "docs/native/parity.md";
const source = `https://github.com/KirillSachkov/herdr-native/blob/${revision}/${sourcePath}`;
const decision = "https://github.com/verf1x/herdr-app/issues/4#issuecomment-8285248694";
const baseline = new URL("../docs/desktop/parity-baseline.jsonl", import.meta.url);
const additions = new URL("../docs/desktop/parity-scenarios.json", import.meta.url);
const counts = {
  TH: 111, CF: 189, CO: 80, QU: 33, QP: 47, BG: 27, AG: 63, SW: 34,
  CH: 64, KI: 41, FI: 156, CG: 59, TE: 35, VI: 67, SE: 31, PR: 25,
  WT: 24, LI: 27, KE: 48, LO: 46, FO: 5, MO: 15, LA: 12, UP: 45,
  NO: 5, MB: 116, WI: 17, TB: 12, EN: 56, PC: 17, PE: 40, DG: 15,
};
const expectedIds = Object.entries(counts).flatMap(([area, count]) =>
  Array.from({ length: count }, (_, index) => `${area}-${index + 1}`));
const text = (value) => typeof value === "string" && value.trim().length > 0;
const read = (file) => readFileSync(file, "utf8").replace(/^\uFEFF/, "");
const pending = "not-run";

function importBaseline(repo) {
  if (!repo) throw new Error("Укажите путь к клону Herdr Native.");
  const original = execFileSync("git", ["-C", repo, "show", `${revision}:${sourcePath}`], {
    encoding: "utf8",
    maxBuffer: 8 * 1024 * 1024,
  });
  const rows = original.split(/\r?\n/).flatMap((line, index) => {
    const match = /^\| ([A-Z]{2}-\d+) \| (.+) \|$/.exec(line);
    if (!match || match[1].startsWith("NC-")) return [];
    const [id, cells] = match.slice(1);
    const columns = cells.split(" | ");
    if (columns.length !== 5) throw new Error(`${id}: неожиданные столбцы источника`);
    const [expected, kitCode, kitTest] = columns;
    const platform = id.startsWith("MB-") ? "mobile" : id.startsWith("WI-") ? "windows-wsl" : "desktop";
    return [{
      id, source: `${source}#L${index + 1}`, kitCode, kitTest,
      action: "Воспроизвести описанное поведение на тестовых данных.",
      expected, verification: "Сверить результат с описанием. Тест Kit, если указан, использовать как подсказку.",
      platform, result: pending,
    }];
  });
  validateBaseline(rows);
  return rows.map((row) => JSON.stringify(row)).join("\n") + "\n";
}

function validateBaseline(rows) {
  if (rows.length !== expectedIds.length) throw new Error("Неполная исходная матрица.");
  const ids = new Set(rows.map(({ id }) => id));
  if (ids.size !== rows.length || expectedIds.some((id) => !ids.has(id))) {
    throw new Error("Исходные ID изменились или повторяются.");
  }
  for (const row of rows) {
    if (!row.source.startsWith(source + "#L") || !/^\d+$/.test(row.source.slice(source.length + 2))) {
      throw new Error(`${row.id}: неверная ссылка на матрицу`);
    }
    if (!text(row.kitCode) || !text(row.kitTest)) throw new Error(`${row.id}: потерян источник Kit`);
    validateScenario(row);
  }
  return ids;
}

function validateScenario(row) {
  for (const field of ["source", "action", "expected", "verification"]) {
    if (!text(row[field])) throw new Error(`${row.id}: отсутствует ${field}`);
  }
  if (!["desktop", "windows-wsl", "mobile"].includes(row.platform)) {
    throw new Error(`${row.id}: неизвестная платформа`);
  }
  if (row.result !== pending) throw new Error(`${row.id}: фактическая проверка ещё не проводилась`);
}

function validateAdditions(rows, baselineIds) {
  const ids = new Set();
  for (const row of rows) {
    if (!/^DESK-[1-9]\d*$/.test(row.id) || ids.has(row.id)) throw new Error(`Повтор или неверный ID: ${row.id}`);
    ids.add(row.id);
    validateScenario(row);
    if (row.source !== decision) throw new Error(`${row.id}: нужна ссылка на согласование #4`);
    if (!["check", "exclusion", "deferred"].includes(row.scope)) {
      throw new Error(`${row.id}: неизвестный объём проверки`);
    }
    if (!Array.isArray(row.related) || new Set(row.related).size !== row.related.length ||
        row.related.some((id) => !baselineIds.has(id))) {
      throw new Error(`${row.id}: неверная связь с исходной строкой`);
    }
  }
  for (let number = 1; number <= 29; number++) {
    if (!ids.has(`DESK-${number}`)) throw new Error(`Пропущен сценарий #4: DESK-${number}`);
  }
}

const [command, argument] = process.argv.slice(2);
try {
  if (command === "import") {
    writeFileSync(baseline, importBaseline(argument));
  } else if (command === "check-source") {
    if (read(baseline).replace(/\r\n/g, "\n") !== importBaseline(argument)) {
      throw new Error("Сохранённая матрица расходится с закреплённым исходником.");
    }
    console.log("Исходная матрица воспроизводится из закреплённой ревизии.");
  } else if (command === "check") {
    const rows = read(baseline).trimEnd().split(/\r?\n/).map((line) => JSON.parse(line));
    const baselineIds = validateBaseline(rows);
    const scenarios = JSON.parse(read(argument ?? additions));
    validateAdditions(scenarios, baselineIds);
    console.log(`${rows.length} исходных ID, ${Object.keys(counts).length} раздела, ${scenarios.length} сценариев #4.`);
  } else {
    throw new Error("Команды: check [файл сценариев] | import <клон Herdr Native> | check-source <клон Herdr Native>");
  }
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
