// Each section of the page has a scene of its own. It plays once when somebody gets to it, and then
// stands still (SITE-16). The page scrolls as any page does: nothing here listens to the scrolling.
//
// A browser allows only a few WebGL canvases, so there is one, out of sight, and each section has a
// copy of its picture. The copy is part of the page and moves with it.
import { AmbientLight, DirectionalLight, Mesh, PCFShadowMap, PerspectiveCamera, PlaneGeometry, Scene, ShadowMaterial, Vector3, WebGLRenderer } from "three";
import { clamp, colours, mix, part, smooth } from "./kit.js";
import { length, passed, progress } from "./play.js";
import { Track } from "./track.js";
import { Xcode } from "./xcode.js";
import { Machines } from "./machines.js";
import { Walls } from "./walls.js";
import { Rooms } from "./rooms.js";
import { Setup } from "./setup.js";
import { Hills } from "./hills.js";

const root = document.documentElement;
const calm = matchMedia("(prefers-reduced-motion: reduce)");
const wideScreen = matchMedia("(min-width: 70rem)");

// Where the camera stands: how far round, how high, what it looks at, and how much has to fit. And
// which part of its story the scene tells, from the first number to the second.
const shots = {
  track: { turn: [0.58, 0.44], tilt: 0.62, at: [1.6, 0.2, 0.6], fit: 6.3, story: [0, 1] },
  xcode: { turn: [-0.34, -0.06], tilt: 0.5, at: [0.75, 1.1, 0], fit: 4.95, story: [0, 1] },
  machines: { turn: [0.4, 0.05], tilt: 0.42, at: [-0.5, 1.55, 0], fit: 4.5, story: [0.315, 0.64] },
  walls: { turn: [0.55, 0.25], tilt: 0.5, at: [0, 1.35, 0], fit: 5.8, story: [0, 1] },
  rooms: { turn: [0.16, -0.08], tilt: 0.88, at: [0, 0.3, 0.1], fit: 5.4, story: [0, 0.8] },
  token: { turn: [-0.08, 0.2], tilt: 0.62, at: [0, 0.9, -1.1], fit: 6.0, story: [1.14, 1.86] },
  setup: { turn: [-0.3, 0.12], tilt: 0.72, at: [0.5, 0.7, 0], fit: 4.5, story: [0.2, 5] },
  hills: { turn: [0.58, 0.36], tilt: 0.55, at: [-0.2, 0.9, 0], fit: 7.1, story: [0.3, 0.8] },
  end: { turn: [0.95, 1.15], tilt: 0.45, at: [2.2, 0.2, 1.2], fit: 6.8, story: [0, 1] },
};

function begin() {
  const canvas = document.createElement("canvas");
  const renderer = new WebGLRenderer({ canvas, antialias: true, powerPreference: "high-performance" });
  renderer.shadowMap.enabled = true;
  renderer.shadowMap.type = PCFShadowMap;
  renderer.setScissorTest(true);
  const scene = new Scene();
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

  const made = { track: new Track(), xcode: new Xcode(), machines: new Machines(), walls: new Walls(), rooms: new Rooms(), setup: new Setup(), hills: new Hills() };
  const groups = Object.values(made);
  made.token = made.rooms;
  made.end = made.track;
  scene.add(...groups);

  const sections = [...document.querySelectorAll("[data-scene]")].map((element, i) => {
    const { scene: name, theme } = element.dataset;
    const box = document.createElement("div");
    box.className = "scene";
    box.setAttribute("aria-hidden", "true");
    const picture = document.createElement("canvas");
    const middle = document.createElement("i");
    box.append(picture, middle);
    const group = made[name];
    const marks = group.marks.map((mark) => {
      const label = document.createElement("span");
      label.textContent = mark.text;
      label.className = `mark ${mark.kind}`;
      box.append(label);
      return { ...mark, label };
    });
    element.prepend(box);
    return { name, theme, box, picture, middle, group, marks, first: i === 0, right: element.classList.contains("right"), clock: 0, near: false, playing: false };
  });

  const eye = new Vector3();
  const look = new Vector3();
  const spot = new Vector3();
  let largest = [0, 0];

  function draw(section) {
    const { name, theme, box, picture, group, marks, first, right } = section;
    const width = box.clientWidth;
    const height = box.clientHeight;
    if (!section.near || !width) return;
    const wide = wideScreen.matches;
    const ratio = Math.min(devicePixelRatio, 2);
    if (width > largest[0] || height > largest[1] || ratio !== renderer.getPixelRatio()) {
      largest = [Math.max(width, largest[0]), Math.max(height, largest[1])];
      renderer.setPixelRatio(ratio);
      renderer.setSize(...largest, false);
    }
    renderer.setViewport(0, 0, width, height);
    renderer.setScissor(0, 0, width, height);

    // On a wide screen the words are on one side, so the scene stands towards the other.
    camera.aspect = width / height;
    if (wide) camera.setViewOffset(width, height, width * (right ? 0.21 : -0.21), 0, width, height);
    else camera.clearViewOffset();
    camera.updateProjectionMatrix();

    // For less motion it is the picture at the end.
    const clock = calm.matches ? length : section.clock;
    const p = progress(clock);
    const { turn, tilt, at, story } = shots[name];
    const { fit } = shots[name];
    look.set(...at);
    const round = mix(turn[0], turn[1], p);
    const room = wide ? (width * 0.56) / height : width / height;
    const far = fit / Math.tan((camera.fov * Math.PI) / 360) / Math.min(1.12, room);
    eye.set(Math.sin(round) * Math.cos(tilt), Math.sin(tilt), Math.cos(round) * Math.cos(tilt)).multiplyScalar(far).add(look);
    camera.position.copy(eye);
    camera.lookAt(look);
    camera.updateMatrixWorld();

    // No tree stands behind words: 1 where there is room, and 0 behind the header and the text.
    const clear = (x, y, z, tall) => {
      spot.set(x, y + tall, z).applyMatrix4(group.matrixWorld).project(camera);
      const sx = (spot.x * 0.5 + 0.5) * width;
      const sy = (0.5 - spot.y * 0.5) * height;
      const size = smooth((first ? part(sy, wide ? 80 : 50, wide ? 104 : 90) : 1) * (wide ? part(sx, width * 0.45, width * 0.49) : 1));
      // A tree that would be tiny is only a speck.
      return size < 0.5 ? 0 : size;
    };

    scene.background = colours[theme].ground;
    ambient.intensity = theme === "dark" ? 1.5 : 1.75;
    for (const each of groups) each.visible = each === group;
    made.track.ending = name === "end";
    group.updateMatrixWorld();
    group.update(7 + passed(clock), mix(story[0], story[1], p), clear);
    renderer.render(scene, camera);

    const [w, h] = [Math.round(width * ratio), Math.round(height * ratio)];
    if (picture.width !== w || picture.height !== h) Object.assign(picture, { width: w, height: h });
    picture.getContext("2d", { alpha: false }).drawImage(canvas, 0, canvas.height - h, w, h, 0, 0, w, h);

    for (const mark of marks) {
      const seen = mark.when();
      mark.label.style.opacity = seen;
      if (!seen) continue;
      spot.set(...mark.at()).applyMatrix4(group.matrixWorld).project(camera);
      const wideness = (mark.width ??= mark.label.offsetWidth);
      const sx = clamp((spot.x * 0.5 + 0.5) * width, wideness / 2 + 8, width - wideness / 2 - 8);
      mark.label.style.transform = `translate(${sx - wideness / 2}px, ${(0.5 - spot.y * 0.5) * height - 14}px)`;
    }
  }

  let running = false;
  let last = 0;
  const frame = (now) => {
    const went = Math.min(0.25, (now - last) / 1000);
    last = now;
    for (const section of sections) {
      if (!section.playing) continue;
      section.clock = Math.min(length, section.clock + went);
      draw(section);
      section.playing = section.clock < length;
    }
    running = sections.some(({ playing }) => playing);
    if (running) requestAnimationFrame(frame);
  };
  const play = (section) => {
    if (calm.matches || section.clock > 0) return;
    section.playing = true;
    if (running) return;
    running = true;
    last = performance.now();
    requestAnimationFrame(frame);
  };

  const find = (target) => sections.find(({ box, middle }) => box === target || middle === target);
  // A little before it can be seen, its first picture is there. Far away, it keeps no picture, which
  // would take memory, and it is ready to play again.
  const nearby = new IntersectionObserver((entries) => {
    for (const { target, isIntersecting } of entries) {
      const section = find(target);
      section.near = isIntersecting;
      if (isIntersecting) draw(section);
      else Object.assign(section, { clock: 0, playing: false }), (section.picture.width = 0);
    }
  }, { rootMargin: "50% 0px" });
  // It plays once its middle is well inside the window.
  const arrived = new IntersectionObserver((entries) => {
    for (const { target, isIntersecting } of entries) if (isIntersecting) play(find(target));
  }, { rootMargin: "-10% 0px -20%" });

  const again = () => {
    for (const section of sections) {
      for (const mark of section.marks) mark.width = undefined;
      draw(section);
    }
  };
  root.classList.add("alive");
  const sizes = new ResizeObserver((entries) => {
    for (const { target } of entries) draw(find(target));
  });
  for (const { box, middle } of sections) {
    nearby.observe(box);
    arrived.observe(middle);
    sizes.observe(box);
  }
  document.fonts.ready.then(again);
  calm.addEventListener("change", again);
  // A phone may take the picture away while another app is in front.
  canvas.addEventListener("webglcontextrestored", () => requestAnimationFrame(again));

  // For the pictures that stand in for the scenes, and for looking at one moment of one
  root.scene = {
    at(name, seconds = length) {
      const section = sections.find((each) => each.name === name);
      Object.assign(section, { clock: seconds, playing: false, near: true });
      draw(section);
    },
  };
}

// Without WebGL, the pictures in the page stay.
try {
  begin();
} catch (error) {
  root.classList.remove("alive");
  for (const box of document.querySelectorAll(".scene")) box.remove();
  console.warn("The scenes are not shown:", error.message);
}
