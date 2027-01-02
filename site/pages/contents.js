// Marks the part of the page that the reader is in (SITE-19). It only follows: the links go where they
// say, as any link, and nothing here scrolls the page.
const list = document.querySelector(".contents ul");
const links = [...list.querySelectorAll("a")];
const sections = [...document.querySelectorAll("main > section")];
// A section without a link of its own belongs to the part before it.
const parts = links.map((link) => sections.indexOf(document.querySelector(link.hash).closest("section")));

const watch = new IntersectionObserver((entries) => {
  // The newest: one call can bring what was true at several moments.
  const here = entries.findLast((entry) => entry.isIntersecting);
  if (!here) return;
  const now = links[parts.findLastIndex((part) => part <= sections.indexOf(here.target))];
  for (const link of links) {
    if (link === now) link.setAttribute("aria-current", "true");
    else link.removeAttribute("aria-current");
  }
  // On a phone the list is wider than the screen, and the mark stays in the middle of it.
  if (now) list.scrollLeft = now.offsetLeft - (list.clientWidth - now.offsetWidth) / 2;
  else list.scrollLeft = 0;
}, { rootMargin: "-40% 0px -60%" });
for (const section of sections) watch.observe(section);
