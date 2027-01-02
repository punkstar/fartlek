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
// The time that goes by in the scene. It is as fast as a clock until it slows down.
export const passed = (seconds) => progress(seconds) * length * whole;
