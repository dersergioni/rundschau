/**
 * Makes the button narrow the side panel of a wide screen to a column of
 * signs and widen it again. The choice is kept in the browser, and the page
 * itself applies a kept choice before it is drawn.
 */
export function startPanel(button: HTMLButtonElement): void {
  const root = document.documentElement;
  const narrow = () => root.dataset.panel === "narrow";
  const show = () => button.setAttribute("aria-pressed", String(!narrow()));

  button.addEventListener("click", () => {
    if (narrow()) localStorage.removeItem("panel");
    else localStorage.setItem("panel", "narrow");
    root.dataset.panel = narrow() ? "" : "narrow";
    show();
  });
  show();
}
