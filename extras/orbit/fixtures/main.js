import { View } from "gpui-kit";
import { theme } from "herdr";
import { createOrbit } from "./view.js";
export default class OrbitCheck extends View {
  init() {
    this.set = { model:"mars" };
    this.orbit = createOrbit({
      read: () => ({ catalog: {models: [{id:"mars",name:"Mars"},{id:"earth",name:"Earth"}]}, set:this.set }),
      choose: (cx, patch) => { Object.assign(this.set, patch); cx.notify(); },
      focus: () => {}, close: () => {}
    });
  }
  render() { return this.orbit.render(theme()); }
}
