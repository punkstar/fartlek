// Root inside, and nowhere to go: everything that a job sends bounces, but for one way out.
import { DoubleSide, RingGeometry, SphereGeometry } from "three";
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";
import { between, block, chance, Chapter, colours, Crowd, drum, flat, matt } from "./kit.js";

const w = 2.1;
const h = 2.5;
const d = 2.1;
const probes = 130;
const beam = 46;

export class Walls extends Chapter {
  constructor() {
    super();
    const { dark } = colours;
    const glass = () => flat(dark.birch, { transparent: true, opacity: 0.07, side: DoubleSide, depthWrite: false });
    const wall = (x, y, z, a, b, c) => {
      const mesh = block(a, b, c, glass(), x, y, z, 0);
      mesh.castShadow = mesh.receiveShadow = false;
      this.add(mesh);
    };
    wall(-w, h / 2, 0, 0.06, h, d * 2);
    wall(w, h / 2, 0, 0.06, h, d * 2);
    wall(0, h / 2, -d, w * 2, h, 0.06);
    wall(0, h / 2, d, w * 2, h, 0.06);
    const bar = matt(dark.birch);
    for (const x of [-w, w]) for (const z of [-d, d]) this.add(block(0.12, h, 0.12, bar, x, h / 2, z, 0.03));
    for (const y of [0.03, h]) {
      for (const z of [-d, d]) this.add(block(w * 2 + 0.12, 0.12, 0.12, bar, 0, y, z, 0.03));
      for (const x of [-w, w]) this.add(block(0.12, 0.12, d * 2 + 0.12, bar, x, y, 0, 0.03));
    }
    this.add(block(w * 2, 0.08, d * 2, matt(dark.line), 0, -0.02, 0, 0.02));
    this.job = block(0.85, 0.55, 0.6, matt(dark.pink), 0, 0.5, 0, 0.13);
    this.add(this.job);

    this.probes = new Crowd(new SphereGeometry(0.06, 10, 8), flat(dark.pink), probes, false);
    this.rings = new Crowd(new RingGeometry(0.84, 1, 32), flat(dark.birch, { side: DoubleSide, transparent: true, opacity: 0.55 }), probes, false);
    this.beam = new Crowd(new RoundedBoxGeometry(0.1, 0.3, 0.1, 2, 0.04), flat(dark["state-idle"]), beam, false);
    this.add(this.probes, this.rings, this.beam);

    // What is out there: files, the Mac, the network, other machines
    const shade = matt(dark.edge);
    for (let i = 0; i < 4; i++) this.add(block(1.0, 0.16, 0.8, i % 2 ? shade : matt(dark.quiet), -4.3 + i * 0.05, 0.1 + i * 0.2, 0.2 - i * 0.04, 0.05));
    this.add(block(1.7, 0.5, 1.7, shade, 4.5, 0.26, 0.2, 0.18));
    this.add(block(1.3, 0.26, 0.8, shade, -0.9, 0.16, -4.4, 0.08));
    for (const x of [-1.35, -0.45]) this.add(drum(0.04, 0.9, shade, x, 0.6, -4.6, 8));
    for (let i = 0; i < 2; i++) this.add(block(0.95, 0.95, 0.95, shade, -0.1 + i * 1.3, 0.48, 4.4, 0.08));

    this.mark("✗ Your files", [-4.3, 1.45, 0.2], { kind: "title" });
    this.mark("✗ Your Mac", [4.5, 1.15, 0.2], { kind: "title" });
    this.mark("✗ Your network", [-0.9, 1.75, -4.6], { kind: "title" });
    this.mark("✗ Other runners", [0.5, -0.1, 5.3], { kind: "title" });
    this.mark("✓ The internet", [0, 5.0, 0], { kind: "title" });
  }

  update(time) {
    this.job.rotation.y = time * 1.3;
    this.job.position.y = 0.5 + Math.abs(Math.sin(time * 4)) * 0.18;
    const inside = { x: w - 0.12, y: h - 0.2, z: d - 0.12 };
    for (let i = 0; i < probes; i++) {
      const pace = 0.35 + chance(i) * 0.5;
      const ux = between(time * pace * (0.3 + chance(i + 1)) + chance(i + 2) * 2);
      const uy = between(time * pace * (0.15 + chance(i + 3) * 0.6) + chance(i + 4) * 2);
      const uz = between(time * pace * (0.3 + chance(i + 5)) + chance(i + 6) * 2);
      const x = (ux * 2 - 1) * inside.x;
      const y = 0.12 + uy * inside.y;
      const z = (uz * 2 - 1) * inside.z;
      this.probes.put(i, x, y, z);
      // A ring opens on the wall where one has just hit it.
      const nearX = 1 - Math.abs(ux * 2 - 1);
      const nearZ = 1 - Math.abs(uz * 2 - 1);
      const near = Math.min(nearX, nearZ);
      const hit = near < 0.16 ? 1 - near / 0.16 : 0;
      if (!hit) this.rings.put(i, 0, -9, 0, 0);
      else if (nearX < nearZ) this.rings.put(i, Math.sign(x) * w * 0.985, y, z, 0.1 + (1 - hit) * 0.34, undefined, undefined, Math.PI / 2);
      else this.rings.put(i, x, y, Math.sign(z) * d * 0.985, 0.1 + (1 - hit) * 0.34);
    }
    for (let i = 0; i < beam; i++) {
      const up = (time * 0.42 + i / beam + chance(i) * 0.02) % 1;
      const a = i * 2.4;
      const wide = 0.1 + Math.max(0, up - 0.35) * 0.9;
      this.beam.put(i, Math.cos(a) * wide, 0.9 + up * 7, Math.sin(a) * wide, 1 - up * 0.5);
    }
  }
}
