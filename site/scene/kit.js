// Small things that every chapter of the scene is built from.
import {
  BoxGeometry, Color, CylinderGeometry, Group, InstancedMesh, Matrix4, Mesh, MeshBasicMaterial,
  MeshLambertMaterial, Quaternion, ShapeGeometry, Shape, Vector3, Euler,
} from "three";
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";

// The brand's colours, from brand/tokens.css, so that the scene has none of its own (SITE-12).
const tokens = (theme) => {
  const probe = document.createElement("div");
  probe.dataset.theme = theme;
  probe.hidden = true;
  document.body.append(probe);
  const style = getComputedStyle(probe);
  const read = (name) => new Color(style.getPropertyValue(`--${name}`).trim());
  const found = {};
  for (const name of ["pink", "spruce", "birch", "ground", "raised", "line", "edge", "ink", "quiet",
    "state-idle", "state-busy", "state-blocked", "state-failed"]) found[name] = read(name);
  probe.remove();
  return found;
};
export const colours = { light: tokens("light"), dark: tokens("dark"), pink: tokens("pink") };

export const clamp = (x, low = 0, high = 1) => Math.min(high, Math.max(low, x));
export const part = (x, from, to) => clamp((x - from) / (to - from));
export const smooth = (x) => x * x * (3 - 2 * x);
export const mix = (a, b, x) => a + (b - a) * x;
export const land = (x) => (x >= 1 ? 1 : 1 - Math.cos(x * Math.PI * 2.5) * (1 - x) ** 2);
// The same "random" numbers on every visit.
export const chance = (n) => {
  const x = Math.sin(n * 127.1 + 311.7) * 43758.5453;
  return x - Math.floor(x);
};
// To and fro between 0 and 1, as a ball between two walls.
export const between = (x) => 1 - Math.abs((((x % 2) + 2) % 2) - 1);

export const matt = (colour, more) => new MeshLambertMaterial({ color: colour, ...more });
export const flat = (colour, more) => new MeshBasicMaterial({ color: colour, ...more });

export function solid(geometry, material, x = 0, y = 0, z = 0) {
  const mesh = new Mesh(geometry, material);
  mesh.position.set(x, y, z);
  mesh.castShadow = mesh.receiveShadow = true;
  return mesh;
}
export const block = (w, h, d, material, x, y, z, r = 0.06) =>
  solid(r ? new RoundedBoxGeometry(w, h, d, 3, r) : new BoxGeometry(w, h, d), material, x, y, z);
export const drum = (r, h, material, x, y, z, sides = 48) => solid(new CylinderGeometry(r, r, h, sides), material, x, y, z);

const matrix = new Matrix4();
const place = new Vector3();
const turn = new Quaternion();
const angle = new Euler();
const size = new Vector3();

// Many of one thing. put() is called for each of them in each frame.
export class Crowd extends InstancedMesh {
  constructor(geometry, material, count, shadow = true) {
    super(geometry, material, count);
    this.castShadow = shadow;
    this.receiveShadow = shadow;
    this.frustumCulled = false;
  }
  put(i, x, y, z, sx = 1, sy = sx, sz = sx, ry = 0, rx = 0, rz = 0) {
    matrix.compose(place.set(x, y, z), turn.setFromEuler(angle.set(rx, ry, rz, "YXZ")), size.set(sx, sy, sz));
    this.setMatrixAt(i, matrix);
    this.instanceMatrix.needsUpdate = true;
  }
  paint(i, colour) {
    this.setColorAt(i, colour);
    this.instanceColor.needsUpdate = true;
  }
}

// A flat strip on the ground along points, as wide as a lane.
export function strip(points, width, material, y) {
  const shape = new Shape();
  const sides = [1, -1].map((side) =>
    points.map(([x, z], i) => {
      const [ax, az] = points[Math.max(0, i - 1)];
      const [bx, bz] = points[Math.min(points.length - 1, i + 1)];
      const length = Math.hypot(bx - ax, bz - az);
      return [x + (side * (bz - az) * width) / 2 / length, z - (side * (bx - ax) * width) / 2 / length];
    }));
  const edge = [...sides[0], ...sides[1].reverse()];
  edge.forEach(([x, z], i) => (i ? shape.lineTo(x, -z) : shape.moveTo(x, -z)));
  const mesh = new Mesh(new ShapeGeometry(shape), material);
  mesh.rotation.x = -Math.PI / 2;
  mesh.position.y = y;
  mesh.receiveShadow = true;
  return mesh;
}

// What one chapter shows. marks are the words in the scene: a place, a word and when it is there.
export class Chapter extends Group {
  marks = [];
  mark(text, at, { when = () => 1, kind = "" } = {}) {
    this.marks.push({ text, at: typeof at === "function" ? at : () => at, when, kind });
  }
  update() {}
}
