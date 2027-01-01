// The diagrams are complete without this. It makes them move (SITE-16).
{
  const diagrams = document.querySelectorAll(".diagram");
  const buttons = document.querySelectorAll(".pause");
  let moving = !matchMedia("(prefers-reduced-motion: reduce)").matches;

  const show = () => {
    for (const diagram of diagrams) {
      // Once started, a diagram stops where it is and does not jump back to the beginning.
      if (moving) diagram.classList.add("started");
      diagram.classList.toggle("stopped", !moving);
    }
    for (const button of buttons) button.textContent = moving ? "Pause diagrams" : "Play diagrams";
  };

  const seen = new IntersectionObserver((entries) => {
    for (const { target, isIntersecting } of entries) target.classList.toggle("away", !isIntersecting);
  });
  for (const diagram of diagrams) seen.observe(diagram);

  for (const button of buttons) {
    button.hidden = false;
    button.addEventListener("click", () => {
      moving = !moving;
      show();
    });
  }
  show();
}
