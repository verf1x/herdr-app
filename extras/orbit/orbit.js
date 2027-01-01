import { activeModel, modelName, speedsOf, suits } from "./choice.js";

export function project({ catalog = {}, set = {}, actual }) {
  const { now = {}, orbit = {} } = catalog;
  const models = (catalog.models ?? []).filter(m => m.id !== "default");
  const id = set.model ?? actual ?? now.model;
  const known = activeModel({ model: id }, models);
  const effort = set.effort ?? now.effort;
  const requested = set.speed ?? now.speed;
  const speeds = speedsOf(known);
  const speed = speeds.find(s => s.id === requested) ?? speeds[0];
  const ids = models.map(m => m.id);
  const available = orbit.order?.filter(key => ids.includes(key));
  const order = available?.length ? available : ids;
  const index = order.indexOf(orbit.anchors?.[known?.id] ?? known?.id);
  function at(delta) {
    const start = index < 0 && delta <= 0 ? 0 : index;
    return (start + delta + order.length) % order.length;
  }
  function select(key) {
    const model = models.find(m => m.id === key);
    if (model && model !== known) return suits(model, { effort, speed: requested });
  }
  return {
    models, known, name: modelName(id, models), effort, speed, speeds, select,
    step: delta => select(order[at(delta)]),
    planets: (order.length > 1 ? [-1, 0, 1] : order.length ? [0] : [])
      .map(delta => orbit.planets?.[order[at(delta)]] ?? at(delta) % 4),
  };
}

export function controller(host) {
  let versions = false;
  let spin = false;
  const read = () => project(host.read());
  function run(action, cx, id) {
    const view = read();
    let patch;
    switch (action) {
      case "escape":
        if (!versions) {
          host.close(cx);
          return;
        }
        versions = false;
        break;
      case "versions": versions = true; break;
      case "spin": spin = !spin; break;
      case "left": patch = view.step(-1); break;
      case "right": patch = view.step(1); break;
      case "model": patch = view.select(id); break;
      case "effort":
        if (view.known?.efforts?.includes(id)) patch = { effort: id };
        break;
      case "speed":
        if (view.speeds.some(s => s.id === id)) patch = { speed: id };
        break;
    }
    if (patch) host.choose(cx, patch);
    host.focus();
    cx.notify();
  }
  function key(key, cx) {
    if (key !== "escape" && (versions || !["left", "right"].includes(key))) return false;
    run(key, cx);
    return true;
  }
  return { key, run, snapshot: () => ({ ...read(), versions, spin }) };
}

// Overlay props describe the initial selection. Keep consecutive clicks in sync
// while Kit applies each patch to the session.
export function kitHost(props, run, closeOverlay, focus) {
  const changes = {};
  return {
    read() {
      const p = props();
      return { ...p, set: { ...p.set, ...changes } };
    },
    choose(_cx, patch) {
      run("kit.do", { picker: props().overlay, patch });
      Object.assign(changes, patch);
    },
    focus,
    close: () => closeOverlay(props().overlay),
  };
}
