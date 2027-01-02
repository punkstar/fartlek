// Runners over time: each row is a runner, each bar a moment, and its height how long the job took.
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";
import { block, chance, Chapter, colours, Crowd, flat, matt, part, smooth } from "./kit.js";

const rows = 11;
const columns = 34;
const dx = 0.36;
const dz = 0.56;
const row = 6;
const jobAt = (r, c) => {
  // Jobs take a few columns each, with quiet between them.
  const slot = Math.floor(c / 5);
  const length = 1 + Math.floor(chance(r * 31 + slot) * 5);
  const on = chance(r * 17 + slot * 3.7) < 0.62 && ((c % 5) + 5) % 5 < length;
  return on ? 0.5 + chance(r * 7 + slot * 1.3) * 2.3 : 0;
};

export class Hills extends Chapter {
  constructor() {
    super();
    const { dark } = colours;
    this.bars = new Crowd(new RoundedBoxGeometry(0.29, 1, 0.4, 2, 0.05), matt(0xffffff), rows * columns);
    this.add(this.bars);
    this.add(block(columns * dx + 0.5, 0.1, rows * dz + 0.4, matt(dark.raised), 0, -0.06, 0, 0.04));
    this.beacon = block(0.12, 1, 0.12, flat(dark["state-blocked"]), 0, 0, 0, 0);
    this.beacon.castShadow = false;
    this.add(this.beacon);
    this.paint = { idle: dark.line, busy: dark["state-busy"], blocked: dark["state-blocked"] };
    this.colour = dark.line.clone();
    const end = (columns / 2) * dx;
    this.mark("▲ mac-app is blocked", [end - 1.4, 3.9, (row - (rows - 1) / 2) * dz], { kind: "blocked", when: () => this.alarm });
    this.mark("◆ busy", [-end + 1.5, 3.2, -1.6], { kind: "busy", when: () => 1 - this.alarm });
    this.mark("now", [end, 0.1, (rows / 2) * dz + 0.5], { kind: "title" });
    this.mark("earlier", [-end + 1.3, 0.1, (rows / 2) * dz + 0.5], { kind: "title" });
  }

  update(time, p) {
    this.alarm = smooth(part(p, 0.4, 0.55));
    const shift = time * 1.6;
    const whole = Math.floor(shift);
    const rest = shift - whole;
    const since = Math.round(part(p, 0.38, 0.72) * 13);
    for (let r = 0; r < rows; r++) for (let c = 0; c < columns; c++) {
      const i = r * columns + c;
      const x = (c - columns / 2 + 1 - rest) * dx;
      const z = (r - (rows - 1) / 2) * dz;
      // The newest grow, and the oldest sink.
      const grow = smooth(Math.min(1, (c === columns - 1 ? rest : 1)) * Math.min(1, c ? 1 : 1 - rest));
      let height = jobAt(r, c + whole);
      let colour = height ? this.paint.busy : this.paint.idle;
      if (r === row && c >= columns - since) {
        height = 1.1;
        colour = this.paint.blocked;
      } else if (this.alarm) {
        colour = this.colour.copy(colour).lerp(this.paint.idle, this.alarm * 0.84);
      }
      const tall = (0.1 + height) * Math.max(0.02, grow);
      this.bars.put(i, x, tall / 2, z, 1, tall, 1);
      this.bars.paint(i, colour);
    }
    const z = (row - (rows - 1) / 2) * dz;
    const lift = this.alarm * 2.5;
    this.beacon.visible = lift > 0.01;
    this.beacon.position.set((columns / 2) * dx - 1.4, 1.1 + lift / 2, z);
    this.beacon.scale.y = Math.max(0.01, lift);
  }
}
