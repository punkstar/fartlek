// A Mac job: an app is hammered into shape, and then it is tested on a phone, a tablet and a desktop.
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";
import { block, Chapter, colours, Crowd, drum, matt, mix, part, smooth } from "./kit.js";
import { settle } from "./play.js";

const top = 0.57;
const anvil = { x: -1.6, z: 0.6, high: 0.42 };
const blows = [0.2, 0.28, 0.36];
const devices = [
  { text: "iPhone", x: 0.05, w: 1.08, h: 2.15, foot: 0, icon: [0, 0.24], tick: [0, -0.22] },
  { text: "iPad", x: 1.55, w: 1.6, h: 2.15, foot: 0, icon: [0, 0.24], tick: [0, -0.22] },
  { text: "Mac app", x: 3.5, w: 2.0, h: 1.4, foot: 0.6, icon: [-0.24, 0], tick: [0.22, 0] },
].map((device, i) => ({ ...device, z: -0.65, sent: 0.42 + i * 0.09 }));
const rows = 3;

export class Xcode extends Chapter {
  constructor() {
    super();
    const { light, dark } = colours;
    const ink = matt(light.spruce);
    const pink = matt(light.pink);
    const passed = matt(dark["state-idle"]);
    this.add(block(8.4, 0.7, 4.0, matt(light.birch), 0.6, top - 0.35, 0, 0.26));
    this.add(block(1.5, anvil.high, 1.3, ink, anvil.x, top + anvil.high / 2, anvil.z, 0.08));
    this.app = block(1, 1, 1, pink, 0, 0, 0, 0.16);
    this.add(this.app);

    // It turns about the end of its handle.
    this.hammer = new Chapter();
    const handle = drum(0.075, 1.5, matt(light.edge), 0.75, 0, 0, 20);
    handle.rotation.z = Math.PI / 2;
    this.hammer.add(handle, block(0.42, 0.78, 0.42, matt(light.quiet), 1.5, 0, 0, 0.07));
    this.hammer.position.set(anvil.x - 1.5, 0, anvil.z);
    this.add(this.hammer);

    this.screens = devices.map(({ x, z, w, h, foot, tick: [tx, ty] }) => {
      const stand = new Chapter();
      const glass = matt(dark.ground);
      stand.add(block(w, h, 0.14, ink, 0, foot + h / 2, 0, 0.06), block(w - 0.14, h - 0.14, 0.04, glass, 0, foot + h / 2, 0.065, 0.015));
      if (foot) stand.add(block(0.3, foot + 0.1, 0.1, ink, 0, foot / 2, -0.02, 0.02), block(0.9, 0.07, 0.5, ink, 0, 0.035, 0, 0.03));
      const tick = new Chapter();
      const short = block(0.13, 0.34, 0.08, passed, -0.17, -0.07, 0, 0.03);
      const long = block(0.13, 0.66, 0.08, passed, 0.1, 0.05, 0, 0.03);
      short.rotation.z = 0.785;
      long.rotation.z = -0.64;
      tick.add(short, long);
      tick.position.set(w * tx, foot + h * (0.5 + ty), 0.15);
      stand.add(tick);
      stand.position.set(x, top, z);
      this.add(stand);
      return { stand, tick, glass };
    });
    this.night = dark.ground;
    this.day = light.raised;
    this.icons = new Crowd(new RoundedBoxGeometry(0.5, 0.5, 0.1, 3, 0.05), pink, devices.length);
    this.tests = new Crowd(new RoundedBoxGeometry(1, 0.08, 0.04, 2, 0.015), matt(0xffffff), devices.length * rows, false);
    this.add(this.icons, this.tests);
    this.good = dark["state-idle"];

    this.mark("xcodebuild", [anvil.x, top, 1.85], { kind: "name" });
    devices.forEach(({ text, x }) => this.mark(text, [x, top, 0.35], { kind: "title" }));
  }

  update(time, p) {
    // Each blow makes it flatter and wider, until it has the shape of an app.
    let shaped = 0;
    let swing = 0;
    blows.forEach((at) => {
      shaped += part(p, at, at + 0.012) / blows.length;
      const lift = part(p, at - 0.07, at - 0.025);
      const fall = part(p, at - 0.025, at);
      const rest = at === blows.at(-1) ? part(p, at + 0.02, at + 0.09) : 0;
      if (p >= at - 0.07 && p <= at) swing = smooth(lift) * (1 - fall * fall);
      if (rest) swing = smooth(rest) * 1.15;
    });
    const fall = settle(part(p, 0, 0.13));
    const tall = mix(0.62, 0.2, shaped) * (1 - fall.give);
    const wide = mix(0.55, 0.95, shaped);
    const floor = top + anvil.high;
    this.app.scale.set(wide, tall, wide);
    this.app.position.set(anvil.x, floor + tall / 2 + fall.height * 1.7, anvil.z);
    this.hammer.position.y = floor + tall + 0.39;
    this.hammer.rotation.z = p < blows[0] - 0.07 ? 0.95 : mix(0, 0.95, Math.max(swing, p < blows[0] - 0.025 ? 1 : 0));

    devices.forEach(({ x, z, w, h, foot, sent, icon: [ix, iy], tick: [tx, ty] }, i) => {
      const { stand, tick, glass } = this.screens[i];
      const here = part(p, 0.02 + i * 0.05, 0.16 + i * 0.05);
      const { height, give } = settle(here);
      const grown = smooth(part(here, 0, 0.3));
      stand.visible = here > 0;
      stand.position.y = top + height * 1.2;
      stand.scale.set(Math.max(0.001, grown), Math.max(0.001, grown * (1 - give)), Math.max(0.001, grown));

      // A copy of the app goes to each, and stands up on its screen.
      const way = smooth(part(p, sent, sent + 0.13));
      const size = part(p, sent, sent + 0.02) * mix(1.3, 1.1, way);
      this.icons.put(i, mix(anvil.x, x + w * ix, way), mix(floor + 0.2, top + foot + h * (0.5 + iy), way) + Math.sin(way * Math.PI) * 1.1,
        mix(anvil.z, z + 0.13, way), size, size, size, 0, mix(-Math.PI / 2, 0, way));
      glass.color.copy(this.night).lerp(this.day, part(p, sent + 0.13, sent + 0.16));

      // Its tests pass one after the other, and then there is a tick.
      const began = sent + 0.16;
      const all = part(p, began + 0.19, began + 0.24);
      for (let row = 0; row < rows; row++) {
        const done = part(p, began + row * 0.06, began + 0.05 + row * 0.06);
        const full = w * (tx ? 0.42 : 0.68);
        const length = full * done;
        const n = i * rows + row;
        this.tests.put(n, x + w * tx - (full - length) / 2, top + foot + h * (0.5 + ty) + 0.18 - row * 0.18, z + 0.11, length * (all < 1 ? 1 : 0), done > 0 && all < 1 ? 1 : 0, 1);
        this.tests.paint(n, this.good);
      }
      const big = all ? 1 + Math.sin(all * Math.PI) * 0.25 : 0;
      tick.visible = all > 0;
      tick.scale.setScalar(Math.max(0.001, smooth(all) * big * 1.1));
    });
  }
}
