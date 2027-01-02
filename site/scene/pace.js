// How fast the scene runs. Scrolling makes it faster, and by itself it comes to rest (SITE-16).
export const rest = { fastest: 3.2, slowing: 1.6, easing: 0.3, least: 0 };

export const faster = (pace, scrolled) => Math.min(rest.fastest, Math.max(pace, 1) + scrolled * 0.006);

// First quickly down to a walk, and then gently to a standstill
export const slower = (pace, seconds) =>
  pace > 1 ? Math.max(1, pace - seconds * rest.slowing) : Math.max(rest.least, pace - seconds * rest.easing);
