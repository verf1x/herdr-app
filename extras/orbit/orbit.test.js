import test from "node:test";
import assert from "node:assert/strict";
import { project, controller, kitHost } from "./orbit.js";

const models = [{ id: "default" }, { id: "a" }, { id: "old" },
  { id: "b", efforts: ["low"], speeds: [{ id: "fast", name: "Fast" }] },
  { id: "c", efforts: ["high"] }];
const catalog = { models, orbit: { order: ["c", "a", "b"], anchors: { old: "a" } },
  now: { model: "c", effort: "high", speed: "fast" } };

test("versions anchor both directions and reset only incompatible choices", () => {
  const view = project({ catalog, actual: "old" });
  assert.equal(view.models.length, 4);
  assert.deepEqual(view.step(1), { model: "b", effort: null });
  assert.deepEqual(view.step(-1), { model: "c", speed: "default" });
});

test("missing slots use catalog order and unknown models start at either end", () => {
  const view = project({ catalog: { models }, set: { model: "unknown" } });
  assert.deepEqual(view.step(-1), { model: "c" });
  assert.deepEqual(view.step(1), { model: "a" });
  assert.equal(project({}).step(1), undefined);
  assert.equal(project({ catalog, set: { model: "b" } }).speed.id, "fast");
});

test("host owns selection and Escape backs out of versions first", () => {
  const calls = [];
  let set = { model: "a" };
  const picker = controller({
    read: () => ({ catalog, set }), choose: (_, patch) => calls.push(patch),
    close: () => calls.push("closed"), focus() {},
  });
  const cx = { notify() {} };
  picker.key("right", cx);
  picker.key("right", cx);
  set = { model: "b" };
  picker.run("versions", cx);
  assert.equal(picker.key("left", cx), false);
  picker.key("escape", cx);
  picker.key("right", cx);
  picker.key("escape", cx);
  assert.deepEqual(calls, [{ model: "b", effort: null }, { model: "b", effort: null },
    { model: "c", speed: "default" }, "closed"]);
});

test("only advertised settings reach host and a version can be chosen directly", () => {
  const calls = [];
  const picker = controller({
    read: () => ({ catalog, set: { model: "b" } }),
    choose: (_, patch) => calls.push(patch), focus() {},
  });
  const cx = { notify() {} };
  picker.run("effort", cx, "high");
  picker.run("effort", cx, "low");
  picker.run("speed", cx, "priority");
  picker.run("speed", cx, "default");
  picker.run("model", cx, "old");
  assert.deepEqual(calls, [{ effort: "low" }, { speed: "default" }, { model: "old", speed: "default" }]);
});

test("Kit receives incremental patches and the next step sees the previous selection", () => {
  const initial = { overlay: "menu", catalog, actual: "old", set: { effort: "high" } };
  const events = [];
  const picker = controller(kitHost(() => initial,
    (name, args) => events.push([name, args]), id => events.push(id), () => {}));
  const cx = { notify() { events.push(picker.snapshot().known.id); } };
  picker.key("right", cx);
  picker.key("right", cx);
  picker.key("escape", cx);
  assert.deepEqual(events, [
    ["kit.do", { picker: "menu", patch: { model: "b", effort: null } }], "b",
    ["kit.do", { picker: "menu", patch: { model: "c", speed: "default" } }], "c",
    "menu",
  ]);
  assert.deepEqual(initial.set, { effort: "high" });
});
