/** As the device says, or as the reader has chosen. The choice is kept in the browser. */
const MODES = ["auto", "light", "dark"];

/**
 * Makes the button go through the colour themes. Its sign is a sun for
 * light, a moon for dark and a half-filled circle for what the device says.
 * The page itself applies a kept choice before it is drawn.
 */
export function startTheme(button: HTMLButtonElement): void {
  const root = document.documentElement;
  const mode = () => (MODES.includes(root.dataset.theme!) ? root.dataset.theme! : "auto");
  const show = () => {
    button.setAttribute("aria-label", `Theme: ${mode()}`);
    button.title = `Theme: ${mode()}`;
  };

  button.onclick = () => {
    const next = MODES[(MODES.indexOf(mode()) + 1) % MODES.length];
    if (next === "auto") localStorage.removeItem("theme");
    else localStorage.setItem("theme", next);
    root.dataset.theme = next;
    show();
  };
  show();
}
