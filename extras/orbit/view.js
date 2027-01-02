import { div, image, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { controller } from "./orbit.js";
import { EFFORTS, modelName } from "./choice.js";

// image keeps the lighting gradient. Only svg supports native rotation,
// and GPUI paints that mask with the element's text colour.
const surface = ["#292b42", "#94d3b1", "#fff5a8", "#ebccff"];

function planet(n, size, spin) {
  const path = "mods/orbit/orbit-" + n;
  return div().relative().size(size).flex_none()
    .child(image(path + ".svg").size(size))
    .child(svg(path + "-surface.svg").absolute().top(0).left(0).size(size)
      .text_color(surface[n]).when(spin, el => el.spin(18000)));
}

export function createOrbit(host) {
  const { snapshot, run, key } = controller(host);
  let press;
  function render(t, expanded = false) {
    const { models, known, name, effort, speeds, speed, planets, versions, spin } = snapshot();
    const panel = v_flex().when(!expanded, el => el.w(332)).when(expanded, el => el.w_full().text_size(14)).gap(expanded ? 12 : 4).text_color(t.foreground);
    const row = () => h_flex().w_full().items_center().justify_center().flex_wrap().gap(3);
    const chip = (action, label, active = false, id = "") =>
      h_flex().id("orbit-" + action + "-" + id).h(30).px(8).rounded(8).items_center()
        .cursor_pointer().text_color(active ? t.foreground : t.muted)
        .when(active, el => el.bg(t.selected)).hover(s => s.bg(t.hover))
        .on_click((_, cx) => run(action, cx, id)).child(label);
    if (!models.length) return panel.child(div().p(10).child("Загружаем модели…"));
    if (versions) return panel.child(chip("escape", "‹ Orbit"))
      .children(models.map(m => chip("model", modelName(m.id, models), m === known, m.id)));

    const current = v_flex().id("orbit-current").flex_1().min_w(0).h(expanded ? 246 : 115).rounded(10)
      .items_center().justify_center().cursor_pointer().bg(t.surface).hover(s => s.bg(t.hover))
      .on_mouse_down("left", e => { press = e.position.x; })
      .on_mouse_up("left", (e, cx) => {
        if (press == null) return;
        const dx = e.position.x - press;
        press = null;
        run(Math.abs(dx) <= 18 ? "versions" : dx < 0 ? "right" : "left", cx);
      })
      .child(row().children(planets.map((n, i) => {
        const center = i === Math.floor(planets.length / 2);
        const size = center ? (expanded ? 174 : 76) : (expanded ? 62 : 29);
        return planet(n, size, spin).when(!center, el => el.opacity(0.55));
      })))
      .child(div().truncate().text_color(t.accent).child((name ?? "Модель") + " ▾"));
    return panel.when(expanded, el => el.child(h_flex().w_full().items_center().justify_between()
      .child(div().text_color(t.muted).child("Codex · Orbit")).child(chip("escape", "Закрыть ×"))))
      .child(row().child(chip("left", "‹")).child(current).child(chip("right", "›")))
      .child(row().children((known?.efforts ?? []).map(id =>
        chip("effort", EFFORTS[id] ?? id, effort === id, id))))
      .child(row().children(speeds.map((s, i) =>
        chip("speed", (i ? "★ " : "") + s.name, speed?.id === s.id, s.id)
          .when(i > 0, el => el.tooltip("Быстрые ответы расходуют больше лимита"))))
        .child(chip("spin", "∞", spin).tooltip("Вращать планеты")));
  }
  return { render, key };
}
