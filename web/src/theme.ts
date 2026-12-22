import { say } from "./language.js";
/** As the device says, or as the reader has chosen. The choice is kept in the browser. */
const MODES = ["auto", "light", "dark"] as const;

type Mode = (typeof MODES)[number];

/**
 * Makes the button go through the colour themes. Its sign is a sun for
 * light, a moon for dark and a half-filled circle for what the device says.
 * The page itself applies a kept choice before it is drawn.
 */
export function startTheme(button: HTMLButtonElement): void {
  const root = document.documentElement;
  const mode = (): Mode => MODES.find((m) => m === root.dataset.theme) ?? "auto";
  const show = () => {
    const name = { auto: say("Theme: auto"), light: say("Theme: light"), dark: say("Theme: dark") }[mode()];
    button.setAttribute("aria-label", name);
    button.title = name;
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
