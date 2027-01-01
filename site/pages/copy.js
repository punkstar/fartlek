// The buttons are hidden until this runs, because without it they would do nothing (SITE-10).
for (const command of document.querySelectorAll(".ft-command")) {
  const button = command.querySelector("button");
  const code = command.querySelector("code");
  let back;
  button.hidden = false;
  button.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(code.textContent);
      button.textContent = "Copied";
    } catch {
      // The browser said no. The command is selected instead, so one key copies it.
      getSelection().selectAllChildren(code);
      button.textContent = "Selected";
    }
    clearTimeout(back);
    back = setTimeout(() => (button.textContent = "Copy"), 2000);
  });
}
