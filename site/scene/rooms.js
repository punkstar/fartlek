// The Mac as a house with three rooms. First the job stays in its own, then a token goes round.
import { CatmullRomCurve3, SphereGeometry, TorusGeometry, Vector3 } from "three";
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";
import { between, block, chance, Chapter, clamp, colours, Crowd, drum, flat, matt, part, smooth, solid } from "./kit.js";

const jobs = 26;
const dots = 60;
const room = 3;
const deep = 3.4;
const up = 1.15;
const stops = [
  { at: [0, 2.55, -5.2], text: "GitHub" },
  { at: [-room - 0.1, 0.75, 0.9], text: "you" },
  { at: [room + 0.1, 1.5, 0.2], text: "root" },
  { at: [0, 0.75, 0.9], text: "ci" },
  { at: [0, 2.55, -5.2], text: "GitHub" },
];

export class Rooms extends Chapter {
  constructor() {
    super();
    const { light } = colours;
    const wall = matt(light.spruce);
    const floor = (x, colour) => this.add(block(room, 0.1, deep, matt(colour), x, 0, 0, 0));
    floor(-room - 0.15, light.birch);
    floor(0, light.raised);
    floor(room + 0.15, light.birch);
    const long = room * 3 + 0.75;
    for (const x of [-1.5, -0.5, 0.5, 1.5].map((i) => i * (room + 0.15))) this.add(block(0.22, up, deep + 0.3, wall, x, up / 2, 0, 0.04));
    this.add(block(long, up, 0.22, wall, 0, up / 2, -deep / 2 - 0.1, 0.04));
    this.add(block(long, 0.32, 0.22, wall, 0, 0.16, deep / 2 + 0.1, 0.04));

    // You: a desk with a screen, and your own key
    const you = -room - 0.15;
    const wood = matt(light.edge);
    this.add(block(1.7, 0.12, 0.7, wood, you, 0.62, -1.05, 0.03));
    for (const x of [-0.7, 0.7]) this.add(block(0.12, 0.6, 0.6, wood, you + x, 0.3, -1.05, 0.02));
    this.add(block(0.95, 0.62, 0.07, matt(light.quiet), you, 1.05, -1.2, 0.03));
    this.key = new Chapter();
    const pink = matt(light.pink);
    this.key.add(solid(new TorusGeometry(0.28, 0.1, 14, 32), pink, 0, 0.42, 0), block(0.15, 0.72, 0.15, pink, 0, -0.16, 0, 0.04),
      block(0.28, 0.12, 0.13, pink, 0.16, -0.42, 0, 0.03), block(0.22, 0.12, 0.13, pink, 0.13, -0.2, 0, 0.03));
    this.key.position.set(you + 0.85, 0.85, 0.55);
    this.add(this.key);

    // root: the daemon, a wheel that turns
    this.wheel = new Chapter();
    this.wheel.add(drum(0.62, 0.5, matt(light.quiet), 0, 0, 0));
    for (let i = 0; i < 8; i++) {
      const tooth = block(0.3, 0.5, 0.26, matt(light.quiet), Math.cos(i * 0.7854) * 0.7, 0, Math.sin(i * 0.7854) * 0.7, 0.04);
      tooth.rotation.y = -i * 0.7854;
      this.wheel.add(tooth);
    }
    this.wheel.add(drum(0.24, 0.56, matt(light.birch), 0, 0, 0));
    this.wheel.position.set(room + 0.15, 0.32, -0.15);
    this.add(this.wheel);

    this.jobs = new Crowd(new RoundedBoxGeometry(0.34, 0.22, 0.24, 3, 0.06), matt(light.pink), jobs);
    this.add(this.jobs);

    // GitHub stands outside
    this.hub = new Chapter();
    for (let i = 0; i < 4; i++) this.hub.add(drum(1.05, 0.36, matt(i % 2 ? light.edge : light.quiet), 0, 0.2 + i * 0.44, -5.2));
    this.add(this.hub);

    this.path = new CatmullRomCurve3(stops.slice(0, -1).flatMap(({ at }, i) => {
      const next = stops[i + 1].at;
      return [new Vector3(...at), new Vector3((at[0] + next[0]) / 2, Math.max(at[1], next[1]) + 1.25, (at[2] + next[2]) / 2)];
    }).concat(new Vector3(...stops.at(-1).at)), false, "catmullrom", 0.35);
    this.dots = new Crowd(new SphereGeometry(0.055, 10, 8), flat(light.spruce), dots, false);
    this.token = block(0.62, 0.62, 0.16, matt(light["state-busy"]), 0, 0, 0, 0.07);
    this.add(this.dots, this.token);

    this.mark("You", [you, 0.2, 2.45], { kind: "title" });
    this.mark("ci", [0, 0.2, 2.45], { kind: "title" });
    this.mark("root", [room + 0.15, 0.2, 2.45], { kind: "title" });
    this.mark("your token", () => [this.key.position.x - 1.25, 0.75, 0.75], { kind: "pink", when: () => this.second });
    this.mark("GitHub", [0, 3.1, -5.2], { kind: "title", when: () => this.second });
    this.mark("good for an hour", () => [this.token.position.x, this.token.position.y + 1.3, this.token.position.z], {
      kind: "busy", when: () => (this.round > 0.07 && this.round < 0.9 ? 1 : 0),
    });
  }

  // p goes from 0 to 1 for the rooms, and from 1 to 2 for the token.
  update(time, p) {
    this.second = smooth(part(p, 0.92, 1.12));
    this.round = part(p, 1.2, 1.84);
    this.key.rotation.y = time * 0.9;
    this.wheel.rotation.y = time * 0.7;
    this.hub.scale.setScalar(Math.max(0.001, this.second));
    this.hub.position.z = (1 - this.second) * -2;
    for (let i = 0; i < jobs; i++) {
      const ux = between(time * (0.25 + chance(i) * 0.4) + chance(i + 1) * 2);
      const uz = between(time * (0.2 + chance(i + 2) * 0.35) + chance(i + 3) * 2);
      const hop = Math.abs(Math.sin(time * 6 + i));
      this.jobs.put(i, (ux * 2 - 1) * 1.2, 0.17 + hop * 0.1, (uz * 2 - 1) * 1.4, 1, 1, 1, chance(i + 4) * 6 + time * 0.3);
    }
    const q = this.round;
    for (let i = 0; i < dots; i++) {
      const u = i / dots;
      const at = this.path.getPointAt(u);
      this.dots.put(i, at.x, at.y, at.z, this.second * (u <= q ? 1 : 0.0));
    }
    // It waits for a moment at each stop.
    const leg = Math.min(3.999, q * 4);
    const u = (Math.floor(leg) + smooth(clamp((leg % 1) * 1.25))) / 4;
    this.token.position.copy(this.path.getPoint(Math.min(1, u)));
    this.token.rotation.y = time * 1.8 + q * 9;
    this.token.scale.setScalar(Math.max(0.001, this.second * (1 - part(q, 0.97, 1))));
  }
}
