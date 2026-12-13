export function element<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className = "",
  text = "",
): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  if (className) el.className = className;
  if (text) el.textContent = text;
  return el;
}

/**
 * The line under a form or a list that tells how a press has ended, "note"
 * for a failure and "told" for the rest. It is empty until then, and a
 * screen reader reads out what comes into it.
 */
export function outcome(kind: "note" | "told"): HTMLParagraphElement {
  const line = element("p", kind);
  line.role = "status";
  return line;
}

/** A row of a list that `redraw` draws anew, with the key by which it is known again. */
export function listRow(key: number): HTMLLIElement {
  const li = element("li", "item");
  li.dataset.key = String(key);
  li.tabIndex = -1;
  return li;
}

/**
 * Draws the rows of a list anew. The focus that was in a row goes to the
 * row itself, and the next press of Tab leads into it.
 */
export function redraw(list: HTMLElement, draw: () => void): void {
  const focused = list.contains(document.activeElement) && document.activeElement!.closest<HTMLElement>("[data-key]");
  draw();
  if (focused) list.querySelector<HTMLElement>(`[data-key="${focused.dataset.key}"]`)?.focus({ preventScroll: true });
}

/** A button with its word. `kind` is its class: "main" finishes a step, "away" removes. */
export function button(text: string, press: () => void, kind = ""): HTMLButtonElement {
  const b = element("button", kind, text);
  b.type = "button";
  b.onclick = press;
  return b;
}
