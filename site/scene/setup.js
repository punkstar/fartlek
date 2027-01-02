// What each command makes: the scene is built while the steps go by.
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";
import { block, Chapter, clamp, colours, Crowd, drum, land, matt, mix, strip } from "./kit.js";

export class Setup extends Chapter {
  constructor() {
    super();
    const { light, dark } = colours;
    this.add(block(6.4, 0.7, 5.2, matt(light.birch), 0.6, 0.215, 0, 0.26));
    const piece = (...things) => {
      const group = new Chapter();
      group.add(...things);
      this.add(group);
      return group;
    };
    const top = 0.55;
    const quiet = matt(light.quiet);
    const teeth = Array.from({ length: 8 }, (_, i) => {
      const tooth = block(0.28, 0.42, 0.24, quiet, Math.cos(i * 0.7854) * 0.62, 0, Math.sin(i * 0.7854) * 0.62, 0.04);
      tooth.rotation.y = -i * 0.7854;
      return tooth;
    });
    this.wheel = new Chapter();
    this.wheel.add(drum(0.55, 0.42, quiet, 0, 0, 0), drum(0.2, 0.48, matt(light.birch), 0, 0, 0), ...teeth);
    this.wheel.position.set(2.55, top + 0.22, -1.25);
    const ink = matt(light.spruce);
    this.pieces = [
      piece(block(1.5, 0.85, 0.12, ink, 0.5, top + 0.55, -1.6, 0.06), block(0.5, 0.09, 0.14, matt(light.pink), 0.25, top + 0.68, -1.55, 0.02), block(0.9, 0.09, 0.14, matt(dark["state-idle"]), 0.45, top + 0.45, -1.55, 0.02)),
      piece(this.wheel),
      piece(block(3.6, 0.9, 0.18, ink, 1.4, top + 0.45, -0.35, 0.04), block(3.6, 0.28, 0.18, ink, 1.4, top + 0.14, 2.15, 0.04),
        block(0.18, 0.9, 2.6, ink, 3.2, top + 0.45, 0.9, 0.04), block(0.18, 0.28, 0.75, ink, -0.4, top + 0.14, 0.05, 0.04), block(0.18, 0.28, 0.75, ink, -0.4, top + 0.14, 1.8, 0.04)),
      piece(block(1.9, 0.5, 1.15, matt(light.edge), 1.8, top + 0.26, 0.9, 0.12)),
    ];
    this.lamp = new Crowd(new RoundedBoxGeometry(1.45, 0.12, 0.7, 3, 0.05), matt(0xffffff), 1, false);
    this.pieces[3].add(this.lamp);
    this.lane = new Chapter();
    const points = [[-4.9, 0.9], [-0.2, 0.9]];
    this.lane.add(strip(points, 0.8, ink, 0.0));
    this.ramp = this.lane.children[0];
    this.ramp.position.y = top + 0.03;
    this.add(this.lane);
    this.job = block(0.66, 0.36, 0.44, matt(light.pink), 0, 0, 0, 0.1);
    this.add(this.job);
    this.step = 0;

    const from = (s) => () => (this.step > s - 0.35 ? 1 : 0);
    this.mark("fartlek", [0.5, 2.0, -1.6], { kind: "name", when: from(1) });
    this.mark("daemon", [2.55, 1.75, -1.25], { kind: "name", when: from(2) });
    this.mark("ci", [0.2, 0.55, 2.7], { kind: "name", when: from(3) });
    this.mark("first ● idle", [1.8, 1.75, 0.9], { kind: "idle", when: () => (this.step > 3.65 && !this.busy ? 1 : 0) });
    this.mark("first ◆ busy", [1.8, 1.75, 0.9], { kind: "busy", when: () => (this.busy ? 1 : 0) });
  }

  // p is the step that is being read, from 0 to 5.
  update(time, p) {
    this.step = p;
    this.pieces.forEach((piece, i) => {
      const here = clamp((p - i - 0.25) / 0.6);
      piece.visible = here > 0;
      piece.position.y = (1 - land(here)) * 3.2;
      piece.scale.setScalar(0.4 + 0.6 * clamp(here * 2));
    });
    this.wheel.rotation.y = time * 0.9;
    const road = clamp((p - 4.1) / 0.35);
    this.lane.visible = road > 0;
    this.lane.scale.setScalar(Math.max(0.001, road));
    this.lane.position.x = (1 - road) * -3;
    const run = clamp((p - 4.45) / 0.4);
    this.busy = run >= 1;
    this.job.visible = run > 0 && run < 1;
    this.job.position.set(mix(-4.6, 1, run), 0.82 + Math.abs(Math.sin(run * 17)) * 0.16, 0.9);
    this.lamp.put(0, 1.8, 1.09, 0.9, 1);
    this.lamp.paint(0, colours.dark[this.busy ? "state-busy" : "state-idle"]);
  }
}
