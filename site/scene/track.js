// The opening and the end: jobs run round the bend, through a forest, to the runners on the Mac.
import { ConeGeometry, CylinderGeometry } from "three";
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";
import { block, chance, Chapter, colours, Crowd, flat, matt, mix, strip } from "./kit.js";

const lanes = [
  { r: 1.7, speed: 2.5, gap: 9.5, name: "ios-app · macOS" },
  { r: 2.6, speed: 3.7, gap: 7.6, name: "web · Linux" },
  { r: 3.5, speed: 1.9, gap: 11.5, name: "scan · Linux" },
  { r: 4.4, speed: 3.0, gap: 8.7, name: "mac-app · macOS" },
];
const far = 34;
const door = 3.4;
const each = 7;
const puffs = 4;
const along = (r, s) => {
  // s runs from 0, far away, to the door of the Mac.
  if (s < far) return [far - s, -r, Math.PI];
  const turn = (s - far) / r;
  if (turn < Math.PI) return [-Math.sin(turn) * r, -Math.cos(turn) * r, Math.PI + turn];
  return [s - far - Math.PI * r, r, 0];
};
const lengthOf = (r) => far + Math.PI * r + door;

export class Track extends Chapter {
  constructor() {
    super();
    const { pink, dark } = colours;
    const lane = matt(pink.spruce);
    for (const { r } of lanes) {
      const points = [];
      for (let s = 0; s < far; s += 2) points.push(along(r, s));
      for (let i = 0; i <= 60; i++) points.push(along(r, far + (i / 60) * Math.PI * r));
      points.push([door + 0.3, r]);
      this.add(strip(points, 0.74, lane, 0.02));
    }
    this.add(block(0.16, 0.02, 3.6, flat(pink.birch), 2.5, 0.04, 3.05, 0));

    // The Mac, with a door for each lane and a lamp for each runner
    const body = matt(pink.birch);
    const mac = block(4.6, 1.25, 4.5, body, door + 2.3, 0.64, 3.05, 0.34);
    this.add(mac);
    this.lamps = new Crowd(new RoundedBoxGeometry(2.9, 0.16, 0.56, 3, 0.07), matt(0xffffff), 4);
    this.fills = new Crowd(new RoundedBoxGeometry(1, 0.18, 0.56, 3, 0.07), matt(0xffffff), 4, false);
    this.add(this.lamps, this.fills);
    for (const { r } of lanes) this.add(block(0.1, 0.62, 0.62, flat(pink.spruce), door + 0.0, 0.42, r, 0.03));
    this.states = [dark["state-idle"], dark["state-busy"]];

    // The jobs, each with its number on its chest, if you like: two bands on a bib
    this.jobs = new Crowd(new RoundedBoxGeometry(0.62, 0.34, 0.42, 3, 0.09), matt(0xffffff), lanes.length * each);
    this.tails = new Crowd(new RoundedBoxGeometry(0.3, 0.05, 0.16, 2, 0.02), matt(pink.pink), lanes.length * each * puffs, false);
    this.add(this.jobs, this.tails);
    for (let i = 0; i < lanes.length * each; i++) {
      this.jobs.paint(i, i % 3 === 1 ? pink.birch : pink.pink);
    }

    // The forest. Spruce, which is where the first fartleks were run.
    const trees = [];
    for (let i = 0; trees.length < 240 && i < 4000; i++) {
      const x = mix(-17, 28, chance(i));
      const z = mix(-27, 13, chance(i + 0.5));
      const onTrack = z > -5.6 && z < 6.6 && x > -5.8;
      const inTheWay = z > 1 && x > -3;
      if (onTrack || inTheWay || trees.some(([a, b]) => Math.hypot(a - x, b - z) < 0.95)) continue;
      trees.push([x, z, 0.65 + chance(i + 0.3) * 0.95]);
    }
    const infield = [[0.4, -0.35, 0.62], [1.35, 0.3, 0.45], [-0.5, 0.35, 0.5]];
    trees.push(...infield);
    this.trees = trees;
    this.crowns = new Crowd(new ConeGeometry(0.62, 1.15, 7), matt(0xffffff, { flatShading: true }), trees.length * 3);
    this.trunks = new Crowd(new CylinderGeometry(0.09, 0.11, 0.5, 6), matt(pink.spruce), trees.length);
    this.add(this.crowns, this.trunks);
    trees.forEach((_, i) => {
      const colour = pink.spruce.clone().lerp(colours.dark.line, chance(i * 3.3) * 0.9);
      for (let j = 0; j < 3; j++) this.crowns.paint(i * 3 + j, colour);
    });

    this.mark("Jobs from GitHub", [3.6, 0.2, -6.9], { kind: "title", when: () => (this.ending ? 0 : 1) });
    this.mark("Your Mac", [door + 2.3, 2.1, 0.5], { kind: "title" });
    lanes.forEach(({ name, r }) => this.mark(name, [door + 2.3, 1.62, r], { kind: "name lane", when: () => (this.ending ? 0 : 1) }));
  }

  update(time, p, clear) {
    lanes.forEach(({ r, speed, gap }, l) => {
      const length = lengthOf(r);
      const round = gap * each;
      let last = Infinity;
      for (let j = 0; j < each; j++) {
        const i = l * each + j;
        // Begun so that the track is full from the first moment
        const s = (((time * speed + j * gap + l * 3.1) % round) + round) % round;
        if (s >= length) last = Math.min(last, s - length);
        if (s > length + 0.5) {
          this.jobs.put(i, 0, -5, 0, 0);
          for (let k = 0; k < puffs; k++) this.tails.put(i * puffs + k, 0, -5, 0, 0);
          continue;
        }
        const [x, z, heading] = along(r, s);
        const step = s * 2.6;
        const hop = Math.abs(Math.sin(step));
        this.jobs.put(i, x, 0.24 + hop * 0.16, z, 1, 1, 1, -heading, 0, -0.1 + Math.sin(step * 2) * 0.05);
        // The faster it goes, the longer the trail behind it
        for (let k = 0; k < puffs; k++) {
          const [tx, tz, th] = along(r, Math.max(0, s - 0.55 - k * (0.1 + speed * 0.1)));
          this.tails.put(i * puffs + k, tx, 0.06, tz, 1 - k * 0.2, 1, 1 - k * 0.22, -th);
        }
      }
      const work = (gap / speed) * 0.78;
      const since = (last === Infinity ? 99 : last) / speed;
      const busy = since < work;
      this.lamps.put(l, door + 2.3, 1.31, r);
      this.lamps.paint(l, busy ? colours.dark.line : this.states[0]);
      const done = busy ? Math.max(0.06, since / work) : 0;
      this.fills.put(l, door + 0.85 + done * 1.45, 1.32, r, done ? 2.9 * done : 0, done ? 1 : 0, done ? 1 : 0);
      this.fills.paint(l, this.states[1]);
    });
    this.trees.forEach(([x, z, tall], i) => {
      const h = tall * clear(x, 0, z, tall * 2.3, this);
      this.trunks.put(i, x, 0.2 * h, z, h);
      const sway = Math.sin(time * 1.1 + x * 0.5 + z * 0.3) * 0.035;
      for (let j = 0; j < 3; j++) {
        const up = (0.75 + j * 0.52) * h;
        this.crowns.put(i * 3 + j, x + sway * up * 1.4, up, z, h * (1 - j * 0.24), h * (1 - j * 0.12), h * (1 - j * 0.24), i, 0, -sway);
      }
    });
  }
}
