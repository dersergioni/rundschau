/**
 * Makes the button hide the side panel of a wide screen and bring it back.
 * The choice is kept in the browser, and the page itself applies a kept
 * choice before it is drawn.
 */
export function startPanel(button: HTMLButtonElement): void {
  const root = document.documentElement;
  const hidden = () => root.dataset.panel === "hidden";
  const show = () => button.setAttribute("aria-pressed", String(!hidden()));

  button.onclick = () => {
    if (hidden()) localStorage.removeItem("panel");
    else localStorage.setItem("panel", "hidden");
    root.dataset.panel = hidden() ? "" : "hidden";
    show();
  };
  show();
}
