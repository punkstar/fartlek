// How a scene plays: once, for less than five seconds, and then it stands still (SITE-16).
export const length = 4.8;

// It runs evenly, and slows down over the last part, so it does not stop with a jolt.
const even = 0.7;
const whole = (1 + even) / 2;
export function progress(seconds) {
  const x = Math.min(1, Math.max(0, seconds / length));
  const late = Math.max(0, x - even);
  return (x - (late * late) / (2 * (1 - even))) / whole;
}
// How something is set down, for x from 0 to 1: how high it still is, as a share of where it began,
// and how much it gives as it touches the floor. It never goes below it.
export function settle(x) {
  const fall = Math.min(1, Math.max(0, x / 0.62));
  const touch = Math.min(1, Math.max(0, (x - 0.62) / 0.38));
  return { height: 1 - fall * fall, give: Math.max(0, Math.sin(touch * Math.PI)) * 0.12 };
}
// The time that goes by in the scene. It is as fast as a clock until it slows down.
export const passed = (seconds) => progress(seconds) * length * whole;
