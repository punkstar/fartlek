// One scene that runs through the whole page. Where you are on the page says what it shows, and how
// fast you scroll says how fast it runs. When you stop, it comes to rest (SITE-16).
import { AmbientLight, Color, DirectionalLight, Mesh, PCFShadowMap, PerspectiveCamera, PlaneGeometry, Scene, ShadowMaterial, Vector3, WebGLRenderer } from "three";
import { clamp, colours, mix, part, smooth } from "./kit.js";
import { faster, slower } from "./pace.js";
import { Track } from "./track.js";
import { Machines } from "./machines.js";
import { Walls } from "./walls.js";
import { Rooms } from "./rooms.js";
import { Setup } from "./setup.js";
import { Hills } from "./hills.js";

const root = document.documentElement;
const stage = document.querySelector(".stage");
const canvas = stage.querySelector("canvas");
const words = stage.querySelector(".marks");
const calm = matchMedia("(prefers-reduced-motion: reduce)");

// Where the camera stands: how far round, how high, what it looks at, and how much has to fit.
const shots = {
  track: { turn: [0.5, 0.36], tilt: 0.62, at: [1.6, 0.2, 0.6], fit: 6.3 },
  machines: { turn: [0.5, -0.25], tilt: 0.42, at: [-0.5, 1.55, 0], fit: 4.5 },
  walls: { turn: [0.55, 0.15], tilt: 0.5, at: [0, 1.35, 0], fit: 5.4 },
  rooms: { turn: [0.16, -0.12], tilt: 0.88, at: [0, 0.3, 0.1], fit: 5.4 },
  token: { turn: [-0.12, 0.28], tilt: 0.62, at: [0, 0.9, -1.1], fit: 6.0 },
  setup: { turn: [-0.55, 0.3], tilt: 0.6, at: [0.5, 0.7, 0.1], fit: 4.5 },
  hills: { turn: [0.62, 0.3], tilt: 0.55, at: [-0.2, 0.9, 0], fit: 7.1 },
  end: { turn: [0.9, 1.25], tilt: 0.45, at: [2.2, 0.2, 1.2], fit: 6.8 },
};

function begin() {
  const renderer = new WebGLRenderer({ canvas, antialias: true, powerPreference: "high-performance" });
  renderer.shadowMap.enabled = true;
  renderer.shadowMap.type = PCFShadowMap;
  const scene = new Scene();
  scene.background = new Color();
  const camera = new PerspectiveCamera(24, 1, 1, 120);
  const sun = new DirectionalLight(0xffffff, 2.1);
  sun.position.set(-7, 14, 8);
  sun.castShadow = true;
  sun.shadow.mapSize.set(2048, 2048);
  sun.shadow.radius = 5;
  sun.shadow.normalBias = 0.03;
  Object.assign(sun.shadow.camera, { left: -13, right: 13, top: 13, bottom: -13, near: 1, far: 40 });
  const ambient = new AmbientLight(0xffffff, 1.75);
  const ground = new Mesh(new PlaneGeometry(160, 160), new ShadowMaterial({ color: colours.light.spruce, opacity: 0.28 }));
  ground.rotation.x = -Math.PI / 2;
  ground.position.y = -0.15;
  ground.receiveShadow = true;
  scene.add(sun, ambient, ground);

  const track = new Track();
  const made = { track, machines: new Machines(), walls: new Walls(), rooms: new Rooms(), setup: new Setup(), hills: new Hills() };
  made.token = made.rooms;
  made.end = track;
  const groups = [...new Set(Object.values(made))];
  scene.add(...groups);
  for (const group of groups) for (const mark of group.marks) {
    mark.element = document.createElement("span");
    mark.element.textContent = mark.text;
    mark.element.className = `mark ${mark.kind}`;
    words.append(mark.element);
  }

  const chapters = [...document.querySelectorAll("[data-scene]")].map((element) => ({
    element, name: element.dataset.scene, steps: [...element.querySelectorAll(".steps li")],
  }));

  let width, height, wide, top;
  const measure = () => {
    width = stage.clientWidth;
    height = stage.clientHeight;
    wide = getComputedStyle(stage).getPropertyValue("--wide").trim() === "1";
    renderer.setPixelRatio(Math.min(devicePixelRatio, 2));
    renderer.setSize(width, height, false);
    camera.aspect = width / height;
    // On a wide screen the words are on the left, so the scene stands to the right of the middle.
    if (wide) camera.setViewOffset(width, height, -width * 0.21, 0, width, height);
    else camera.clearViewOffset();
    camera.updateProjectionMatrix();
    top = scrollY;
    for (const chapter of chapters) {
      const box = chapter.element.getBoundingClientRect();
      chapter.from = box.top + top;
      chapter.to = box.bottom + top;
      chapter.marks = chapter.steps.map((step) => {
        const at = step.getBoundingClientRect();
        return (at.top + at.bottom) / 2 + top;
      });
    }
  };

  let time = 7;
  let pace = 1;
  let shown = null;
  const eye = new Vector3();
  const look = new Vector3();
  const spot = new Vector3();

  // No tree stands behind words: 1 where there is room, and 0 behind the header and the text.
  const clear = (x, y, z, tall, group) => {
    spot.set(x, y + tall, z).applyMatrix4(group.matrixWorld).project(camera);
    const sx = (spot.x * 0.5 + 0.5) * width;
    const sy = (0.5 - spot.y * 0.5) * height;
    return smooth(part(sy, wide ? 76 : 84, wide ? 104 : 104) * (wide ? part(sx, width * 0.45, width * 0.49) : 1));
  };

  function draw() {
    // The line across the screen at which a chapter is being read. On a phone it is the lower edge
    // of the scene, so the scene takes the colour of the words just as they arrive below it.
    const view = innerHeight;
    const line = scrollY + (wide ? view * 0.5 : height);
    let now = chapters.findIndex(({ to }) => line < to);
    if (now < 0) now = chapters.length - 1;
    const chapter = chapters[now];
    // For less motion the camera stands still, and each chapter is one picture.
    const still = calm.matches;
    const p = still ? 0.62 : clamp((line - chapter.from) / (chapter.to - chapter.from));
    // One chapter gives way to the next while the edge between them goes by.
    const reach = view * (wide ? 0.2 : 0.13);
    const before = now > 0 && !still ? part(line - chapter.from, 0, reach) : 1;
    const after = now < chapters.length - 1 && !still ? part(chapter.to - line, 0, reach) : 1;
    const here = smooth(Math.min(before, after));
    const other = before < 1 ? chapters[now - 1] : after < 1 ? chapters[now + 1] : null;
    const half = 0.5 + 0.5 * Math.min(before, after);

    const ground = (name) => colours[name].ground;
    scene.background.copy(ground(chapter.element.dataset.theme));
    if (other) scene.background.lerp(ground(other.element.dataset.theme), 1 - smooth(wide ? half : 0.5 + part(half, 0.5, 0.62) / 2));
    const night = chapter.element.dataset.theme === "dark";
    ambient.intensity = night ? 1.5 : 1.75;

    const group = made[chapter.name];
    const same = other && made[other.name] === group;
    const size = same ? 1 : Math.max(0.001, here);
    for (const each of groups) each.visible = each === group;
    group.scale.setScalar(size);
    group.position.y = same ? 0 : (1 - size) * -1.5;

    track.ending = chapter.name === "end";
    let beat = p;
    if (chapter.name === "token") beat = 1 + p;
    if (chapter.name === "setup") {
      beat = 0;
      const read = wide ? line : scrollY + mix(height, view, 0.32);
      chapter.marks.forEach((mark, i) => {
        const from = i ? (chapter.marks[i - 1] + mark) / 2 : mark - 200;
        const to = i < chapter.marks.length - 1 ? (mark + chapter.marks[i + 1]) / 2 : mark + 200;
        if (read >= from) beat = i + clamp((read - from) / (to - from));
      });
    }

    // The camera goes round slowly as the page goes by.
    const pose = (name, x) => {
      const { turn, tilt, at, fit } = shots[name];
      return [mix(turn[0], turn[1], x), tilt, ...at, fit];
    };
    let shot = pose(chapter.name, p);
    if (same) {
      const there = pose(other.name, before < 1 ? 1 : 0);
      shot = shot.map((value, i) => mix(there[i], value, smooth(half)));
    }
    // On a small phone the header needs its room too, so the track stands lower.
    if (chapter.name === "track" && !wide) {
      const small = part(-height, -360, -290);
      shot[3] += small * 0.8;
      shot[5] *= 1 + small * 0.15;
    }
    const [turn, tilt, x, y, z, fit] = shot;
    const room = wide ? (width * 0.56) / height : width / height;
    const far = fit / Math.tan((camera.fov * Math.PI) / 360) / Math.min(1.12, room) + (same ? 0 : (1 - here) * 9);
    look.set(x, y, z);
    eye.set(Math.sin(turn) * Math.cos(tilt), Math.sin(tilt), Math.cos(turn) * Math.cos(tilt)).multiplyScalar(far).add(look);
    camera.position.copy(eye);
    camera.lookAt(look);
    camera.updateMatrixWorld();
    group.updateMatrixWorld();
    group.update(time, beat, clear);
    renderer.render(scene, camera);

    if (shown !== chapter.element.dataset.theme) {
      shown = chapter.element.dataset.theme;
      words.dataset.theme = shown;
    }
    for (const each of groups) for (const mark of each.marks) {
      const seen = each === group ? mark.when() * (same ? 1 : part(here, 0.7, 1)) : 0;
      mark.element.style.opacity = seen;
      if (!seen) continue;
      spot.set(...mark.at()).applyMatrix4(group.matrixWorld).project(camera);
      const w = (mark.width ??= mark.element.offsetWidth);
      const sx = clamp((spot.x * 0.5 + 0.5) * width, w / 2 + 8, width - w / 2 - 8);
      mark.element.style.transform = `translate(${sx - w / 2}px, ${(0.5 - spot.y * 0.5) * height - 14}px)`;
    }
  }

  let running = false;
  let last = 0;
  let lastScroll = scrollY;
  let stageSeen = true;
  const frame = (at) => {
    const dt = Math.min(0.05, (at - last) / 1000);
    last = at;
    const moved = Math.abs(scrollY - lastScroll);
    lastScroll = scrollY;
    // Scrolling fast makes it run fast. It is at rest within five seconds.
    if (moved && !calm.matches) pace = faster(pace, moved);
    pace = slower(pace, dt);
    time += dt * Math.min(pace, 1) ** 0.8 * Math.max(1, pace);
    draw();
    running = stageSeen && pace > 0 && !calm.matches;
    if (running) requestAnimationFrame(frame);
  };
  const wake = () => {
    if (calm.matches) return requestAnimationFrame(draw);
    if (running || !stageSeen) return;
    running = true;
    last = performance.now();
    requestAnimationFrame(frame);
  };
  const again = () => {
    for (const group of groups) for (const mark of group.marks) mark.width = undefined;
    measure();
    draw();
  };
  addEventListener("scroll", () => {
    pace = Math.max(pace, 0.02);
    wake();
  }, { passive: true });
  addEventListener("pointermove", ({ pointerType }) => {
    if (pointerType === "mouse") { pace = Math.max(pace, 1); wake(); }
  }, { passive: true });
  new ResizeObserver(again).observe(document.body);
  new ResizeObserver(again).observe(stage);
  new IntersectionObserver(([{ isIntersecting }]) => {
    stageSeen = isIntersecting;
    if (stageSeen) wake();
  }).observe(stage);
  document.fonts.ready.then(again);
  // A phone may take the picture away while another app is in front.
  canvas.addEventListener("webglcontextrestored", () => requestAnimationFrame(draw));

  root.classList.add("alive");
  measure();
  draw();
  wake();
  // For the pictures that stand in for the scene, and for looking at one moment of it
  root.scene = { at(t) { time = t; pace = 0; draw(); } };
}

// Without WebGL, the pictures in the page stay.
try {
  begin();
} catch (error) {
  root.classList.remove("alive");
  console.warn("The scene is not shown:", error.message);
}
