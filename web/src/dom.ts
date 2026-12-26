import { say, sayIfKnown } from "./language.js";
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

/** A field for names, addresses and words to seek, which no keyboard and no browser may mend. */
export function exactField(placeholder: string): HTMLInputElement {
  const field = element("input");
  field.placeholder = placeholder;
  field.autocapitalize = "off";
  field.autocomplete = "off";
  field.spellcheck = false;
  field.setAttribute("autocorrect", "off");
  return field;
}

/** Whether the screen is touched. Its keyboard covers a part of the page while a field has the focus. */
export const isTouched = () => matchMedia("(pointer: coarse)").matches;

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

/** The name of a group of links in the side panel, with the button that changes the group. */
export function groupName(name: string, ...change: HTMLButtonElement[]): HTMLElement {
  const row = element("div", "group");
  row.append(element("h2", "", name), ...change);
  return row;
}

/** A view that has waited this long says so, in ms. */
const WAITING_AFTER = 1000;

/** Tells in `line`, while it is empty, that a view waits for the server. The function that it gives back ends the waiting. */
export function tellWaiting(line: HTMLElement, signal: AbortSignal): () => void {
  const waiting = setTimeout(() => {
    if (!signal.aborted && !line.hasChildNodes()) line.textContent = say("Waiting for the server");
  }, WAITING_AFTER);
  return () => clearTimeout(waiting);
}

/** Why a press has failed. */
export const failed = (e: unknown) => say("Failed: {why}", { why: sayIfKnown((e as Error).message) });

/** Tells in the line why a press has failed, and brings the line onto the screen when it is beyond an edge. */
export function tellFailure(line: HTMLElement, e: unknown): void {
  line.textContent = failed(e);
  line.scrollIntoView({ block: "nearest" });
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

/**
 * Lets a button that closes the row of a field take the focus at the end of
 * the press. The change of the field starts then, just before the row closes.
 * With a start at the beginning of the press, a quick refusal would come into
 * the row and close with it unread.
 */
export function closesField(b: HTMLButtonElement): void {
  b.onmousedown = (e) => e.preventDefault();
  b.addEventListener("click", () => b.focus(), { capture: true });
}

/** A button with its word. `kind` is its class: "main" finishes a step, "away" removes. */
export function button(text: string, press: () => void, kind = ""): HTMLButtonElement {
  const b = element("button", kind, text);
  b.type = "button";
  b.onclick = press;
  return b;
}
