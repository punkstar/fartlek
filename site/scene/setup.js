// What each command makes, set down on the Mac one after the other. Nothing goes below its top.
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";
import { block, Chapter, colours, Crowd, drum, matt, mix, part, smooth, strip } from "./kit.js";
import { settle } from "./play.js";

const top = 0.57;
const from = { x: -2.3, z: 0.85 };
const door = -0.45;
const runner = { x: 1.95, z: 0.85 };

export class Setup extends Chapter {
  constructor() {
    super();
    const { light, dark } = colours;
    this.add(block(6.6, 0.7, 5.4, matt(light.birch), 0.5, top - 0.35, 0, 0.26));
    const ink = matt(light.spruce);
    const quiet = matt(light.quiet);
    // A piece stands at x, z, and what it is made of is measured from there and from the floor up.
    const piece = (x, z, ...things) => {
      const group = new Chapter();
      group.add(...things);
      group.position.set(x, top, z);
      this.add(group);
      return group;
    };

    this.wheel = new Chapter();
    this.wheel.add(drum(0.55, 0.42, quiet, 0, 0.21, 0), drum(0.2, 0.47, matt(light.birch), 0, 0.235, 0));
    for (let i = 0; i < 8; i++) {
      const tooth = block(0.28, 0.42, 0.24, quiet, Math.cos(i * 0.7854) * 0.62, 0.21, Math.sin(i * 0.7854) * 0.62, 0.04);
      tooth.rotation.y = -i * 0.7854;
      this.wheel.add(tooth);
    }
    this.lamp = new Crowd(new RoundedBoxGeometry(1.45, 0.12, 0.7, 3, 0.05), matt(0xffffff), 1, false);
    this.pieces = [
      piece(-1.7, -1.6, block(1.6, 0.92, 0.14, ink, 0, 0.46, 0, 0.05), block(0.5, 0.09, 0.04, matt(light.pink), -0.35, 0.62, 0.08, 0.01),
        block(0.95, 0.09, 0.04, matt(dark["state-idle"]), -0.12, 0.36, 0.08, 0.01)),
      piece(0.3, -1.6, this.wheel),
      // The room of the user ci, with a gap in the wall for the lane
      piece(1.55, 0.85, block(4.0, 0.5, 0.18, ink, 0, 0.25, -1.3, 0.04), block(4.0, 0.28, 0.18, ink, 0, 0.14, 1.3, 0.04), block(0.18, 0.5, 2.78, ink, 1.91, 0.25, 0, 0.04),
        block(0.18, 0.28, 0.8, ink, -1.91, 0.14, -0.9, 0.04), block(0.18, 0.28, 0.8, ink, -1.91, 0.14, 0.9, 0.04)),
      piece(runner.x, runner.z, block(1.9, 0.5, 1.15, matt(light.edge), 0, 0.25, 0, 0.12), this.lamp),
    ];
    this.lane = new Chapter();
    this.lane.add(strip([[0, 0], [door - from.x, 0]], 0.8, ink, 0));
    this.lane.position.set(from.x, top + 0.015, from.z);
    this.add(this.lane);
    this.job = block(0.62, 0.36, 0.44, matt(light.pink), 0, 0, 0, 0.1);
    this.add(this.job);
    this.step = 0;

    const made = (s) => () => part(this.step, s - 0.4, s - 0.25);
    this.mark("fartlek", [-1.7, 2.0, -1.6], { kind: "name", when: made(1) });
    this.mark("daemon", [0.3, 1.85, -1.75], { kind: "name", when: made(2) });
    this.mark("ci", [1.55, top, 2.75], { kind: "name", when: made(3) });
    const state = (busy) => () => (this.busy === busy ? part(this.step, 3.6, 3.75) : 0);
    this.mark("first ● idle", [runner.x + 0.45, 1.6, runner.z - 0.4], { kind: "idle", when: state(false) });
    this.mark("first ◆ busy", [runner.x + 0.45, 1.6, runner.z - 0.4], { kind: "busy", when: state(true) });
  }

  // p is the step that is being taken, from 0 to 5.
  update(time, p) {
    this.step = p;
    this.pieces.forEach((piece, i) => {
      const here = part(p, i + 0.1, i + 0.85);
      piece.visible = here > 0;
      // It comes down, gives a little as it touches the floor, and stands.
      const { height, give } = settle(here);
      const grown = smooth(part(here, 0, 0.3));
      piece.position.y = top + height * 1.4;
      piece.scale.set(grown * (1 + give * 0.25), Math.max(0.001, grown * (1 - give)), grown * (1 + give * 0.25));
    });
    this.wheel.rotation.y = time * 0.9;

    // The lane is rolled out to the door, and the first job runs in and up on the runner.
    const road = smooth(part(p, 3.95, 4.2));
    this.lane.visible = road > 0;
    this.lane.scale.x = Math.max(0.001, road);
    const drop = part(p, 4.1, 4.3);
    const run = part(p, 4.3, 4.62);
    const jump = part(p, 4.62, 4.8);
    this.busy = jump >= 1;
    this.job.visible = drop > 0 && !this.busy;
    const before = runner.x - 1.35;
    const hop = Math.abs(Math.sin(run * Math.PI * 3)) * 0.16;
    const ground = top + 0.2;
    this.job.position.set(
      jump ? mix(before, runner.x, jump) : mix(from.x + 0.4, before, run),
      jump ? mix(ground, top + 0.72, jump) + Math.sin(jump * Math.PI) * 0.45 : ground + (1 - drop * drop) * 1.1 + hop,
      runner.z,
    );
    this.job.scale.setScalar(Math.max(0.001, smooth(part(drop, 0, 0.3)) * (1 - 0.5 * part(jump, 0.7, 1))));
    this.lamp.put(0, 0, 0.53, 0, 1);
    this.lamp.paint(0, colours.dark[this.busy ? "state-busy" : "state-idle"]);
  }
}
