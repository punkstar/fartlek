// One Linux job, one machine: it is put together from the image, works, and flies apart.
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";
import { block, chance, Chapter, clamp, colours, Crowd, land, matt, mix, part, smooth } from "./kit.js";

const n = 8;
const pitch = 0.36;
const cells = [];
for (let x = 0; x < n; x++) for (let y = 0; y < n; y++) for (let z = 0; z < n; z++) {
  const edges = [x, y, z].filter((v) => v === 0 || v === n - 1).length;
  if (edges >= 2 || y === 0) cells.push([(x - (n - 1) / 2) * pitch, y * pitch + 0.2, (z - (n - 1) / 2) * pitch]);
}
const from = -3.1;
const to = 1.5;
const names = ["scan-3f9a1c2e", "scan-b07d54f1", "scan-91ce2a68"];
const work = 75;

export class Machines extends Chapter {
  constructor() {
    super();
    const { dark } = colours;
    const geometry = new RoundedBoxGeometry(0.31, 0.31, 0.31, 2, 0.05);
    this.image = new Crowd(geometry, matt(dark.edge), cells.length);
    this.cells = new Crowd(geometry, matt(dark.birch), cells.length);
    this.dust = new Crowd(geometry, matt(0xffffff), work);
    this.job = block(0.8, 0.5, 0.55, matt(dark.pink), 0, 0, 0, 0.12);
    this.add(this.image, this.cells, this.dust, this.job);
    this.add(block(3.5, 0.12, 3.5, matt(dark.raised), from, -0.08, 0, 0.05));
    this.add(block(3.5, 0.12, 3.5, matt(dark.raised), to, -0.08, 0, 0.05));
    cells.forEach(([x, y, z], i) => this.image.put(i, from + x * 0.72, y * 0.72 + 0.03, z * 0.72, 0.72));
    for (let i = 0; i < work; i++) this.dust.paint(i, chance(i) < 0.3 ? dark.pink : dark["state-busy"]);

    this.mark("Signed image", [from, 2.75, 0], { kind: "title" });
    names.forEach((name, lap) =>
      this.mark(name, [to, 3.55, 0], { kind: "name", when: () => (this.lap === lap && this.phase > 0.12 && this.phase < 0.84 ? 1 : 0) }));
    this.mark("◆ busy", [to, -0.1, 2.3], { kind: "busy", when: () => (this.phase > 0.44 && this.phase < 0.72 ? 1 : 0) });
    this.mark("gone", [to, 2.1, 0], { kind: "title", when: () => (this.phase > 0.84 ? 1 : 0) });
  }

  update(time, p) {
    const laps = clamp(part(p, 0.17, 0.9) * 2.52, 0, 2.52);
    this.lap = Math.min(2, Math.floor(laps));
    this.phase = laps - this.lap;
    const made = part(this.phase, 0, 0.34);
    const gone = part(this.phase, 0.72, 1);

    cells.forEach(([x, y, z], i) => {
      // Each block leaves a little later than the one below it.
      const order = (y / (n * pitch)) * 0.55 + chance(i) * 0.15;
      const go = smooth(part(made, order, order + 0.3));
      if (!go) return this.cells.put(i, 0, -9, 0, 0);
      const out = part(gone, chance(i + 9) * 0.35, 1);
      const fly = out * out;
      const a = chance(i + 3) * 6.28;
      const spin = fly * 6 * (chance(i) - 0.5);
      this.cells.put(
        i,
        mix(from + x * 0.72, to + x, go) + Math.cos(a) * fly * 2.6 + x * fly * 1.2,
        mix(y * 0.72, y, go) + Math.sin(go * Math.PI) * 1.5 + fly * (2.6 + chance(i + 5) * 3.4),
        z * mix(0.72, 1, go) + Math.sin(a) * fly * 2.6 + z * fly * 1.2,
        mix(0.72, 1, go) * (1 - smooth(part(out, 0.35, 1))),
        undefined, undefined, spin, spin, 0,
      );
    });

    const arrive = part(this.phase, 0.34, 0.45);
    const shrink = 1 - part(this.phase, 0.72, 0.78);
    this.job.visible = arrive > 0 && shrink > 0;
    this.job.position.set(to, mix(6.5, 0.72, arrive < 1 ? arrive * arrive : 1) + (arrive === 1 ? Math.abs(Math.sin(time * 5)) * 0.22 : 0), 0);
    this.job.rotation.y = time * 1.6;
    this.job.scale.setScalar(Math.max(0.001, shrink));

    // What the job leaves behind fills the disk, and goes with it.
    const filled = part(this.phase, 0.44, 0.72) * work;
    for (let i = 0; i < work; i++) {
      const here = land(clamp((filled - i) / 6));
      const layer = Math.floor(i / 25);
      const gx = (i % 5) - 2;
      const gz = (Math.floor(i / 5) % 5) - 2;
      const middle = Math.abs(gx) < 1 && Math.abs(gz) < 1;
      const fly = gone * gone;
      const a = chance(i + 40) * 6.28;
      if (!here || middle) { this.dust.put(i, 0, -9, 0, 0); continue; }
      this.dust.put(i, to + gx * 0.42 + Math.cos(a) * fly * 3.4, 0.5 + layer * 0.34 + fly * (1.5 + chance(i) * 4), gz * 0.42 + Math.sin(a) * fly * 3.4,
        0.95 * clamp(here, 0, 1.2) * (1 - smooth(part(gone, 0.3, 0.95))), undefined, undefined, fly * 5);
    }
  }
}
