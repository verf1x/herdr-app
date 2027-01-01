import { View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { props, run, theme, closeOverlay } from "herdr";
import { kitHost } from "./orbit.js";
import { createOrbit } from "./view.js";

export default class Orbit extends View {
  init(_props, cx) {
    this.handle = cx.focus_handle();
    this.handle.focus();
    this.orbit = createOrbit(kitHost(props, run, closeOverlay, () => this.handle.focus()));
  }

  render() {
    const t = theme();
    return v_flex().id("orbit").size_full().min_h(0).rounded(12).bg(t.popover)
      .track_focus(this.handle).on_key_down((e, cx) => {
        if (this.orbit.key(e.key, cx)) cx.stop_propagation();
      })
      .child(v_flex().id("orbit-scroll").flex_1().min_h(0).overflow_y_scrollbar()
        .p(16).child(this.orbit.render(t, true)));
  }
}
