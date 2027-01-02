// Brings the terminal on the page to life (SITE-20). It goes on only while it can be seen, and it is
// the reader's as soon as they use it.
import { Program, tour } from "./program.js";

const view = document.querySelector("#living");
const calm = matchMedia("(prefers-reduced-motion: reduce)");
const program = new Program();
let columns = 100;
let rows = 20;
let seen = false;
let theirs = false;
let timer;
let last = 0;
let next = 0;
let waited = 0;
let shown = "";

function draw() {
  const html = program.draw(columns, rows).html();
  if (html !== shown) view.innerHTML = shown = html;
}

// As many columns as there is room for. The program needs 60, so on a phone the letters are smaller.
function fit() {
  view.style.fontSize = "";
  const style = getComputedStyle(view);
  const room = view.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
  const pen = document.createElement("canvas").getContext("2d");
  pen.font = `${style.fontSize} ${style.fontFamily}`;
  const letter = pen.measureText("0").width;
  columns = Math.max(60, Math.min(140, Math.floor(room / letter)));
  if (columns * letter > room) view.style.fontSize = `${(parseFloat(style.fontSize) * room) / (columns * letter) - 0.01}px`;
  rows = columns < 100 ? 20 : 18;
  draw();
}

function turn() {
  const now = performance.now();
  const went = Math.min(0.5, (now - last) / 1000);
  last = now;
  program.step(went);
  if (!theirs) {
    waited += went;
    const [wait, key] = tour[next];
    if (waited >= wait) {
      program.press(key);
      waited = 0;
      next = (next + 1) % tour.length;
    }
  }
  draw();
}
function go() {
  clearInterval(timer);
  if (!seen || calm.matches || document.hidden) return;
  last = performance.now();
  timer = setInterval(turn, 100);
}
function used(did) {
  theirs = true;
  // Without the clock, what was asked for is done at once.
  if (did && calm.matches) program.step(2.1);
  draw();
}

view.addEventListener("keydown", (event) => {
  if (event.metaKey || event.ctrlKey || event.altKey || event.key === "Tab") return;
  used(program.press(event.key));
});
view.addEventListener("click", (event) => {
  // A text that was selected is to be copied.
  if (!getSelection().isCollapsed) return;
  const box = view.getBoundingClientRect();
  const style = getComputedStyle(view);
  const width = (view.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight)) / columns;
  const x = (event.clientX - box.left - parseFloat(style.paddingLeft)) / Math.min(width, parseFloat(style.fontSize) * 0.6);
  const y = (event.clientY - box.top - parseFloat(style.paddingTop)) / parseFloat(style.lineHeight);
  used(program.click(Math.floor(x), Math.floor(y)));
});

new IntersectionObserver(([{ isIntersecting }]) => {
  seen = isIntersecting;
  // Once it is out of sight it is nobody's, and goes on by itself the next time.
  if (theirs && !seen && document.activeElement !== view && program.runs) {
    theirs = false;
    program.page = "list";
    next = waited = 0;
  }
  go();
}).observe(view);
new ResizeObserver(fit).observe(view.parentElement);
document.fonts.ready.then(fit);
document.addEventListener("visibilitychange", go);
calm.addEventListener("change", go);
document.querySelector("#living-note").hidden = false;
