import { element } from "./dom.js";

/** The search begins when the reader has paused for this long, in ms. */
const PAUSE = 200;

const LENS = `<svg viewBox="0 0 18 18" aria-hidden="true"><circle cx="7.75" cy="7.75" r="4.75" /><path d="M11.25 11.25L15.5 15.5" /></svg>`;
const CROSS = `<svg viewBox="0 0 18 18" aria-hidden="true"><path d="M4.5 4.5l9 9M13.5 4.5l-9 9" /></svg>`;

/** What the reader seeks in a timeline, and whether among the past entries too: the seen ones and those that never were in the timeline. */
export type Sought = { words: string; past: boolean };

export type SearchField = {
  /** Shows the field with the words of the address, or no field on a view that is not searched. */
  show(words: string | null): void;
  sought(): Sought;
};

function iconButton(name: string, sign: string): HTMLButtonElement {
  const button = element("button", "icon");
  button.type = "button";
  button.innerHTML = sign;
  button.setAttribute("aria-label", name);
  return button;
}

/**
 * The field in the bar that searches the timeline on the screen while the
 * reader types. Where the bar is short, a button opens it in the place of
 * the other buttons, and it closes when it is left empty. `changed` is told
 * when there is something else to seek, and when there is nothing any more.
 */
export function startSearch(form: HTMLFormElement, changed: () => void): SearchField {
  const open = iconButton("Search", LENS);
  open.classList.add("open");
  const field = element("input");
  field.autocapitalize = "off";
  field.autocomplete = "off";
  field.enterKeyHint = "search";
  field.placeholder = "Search headlines";
  field.setAttribute("aria-label", "Search headlines");
  const clear = iconButton("Clear the search", CROSS);
  const past = element("input");
  past.type = "checkbox";
  // The browser keeps the choice, so each device has its own.
  past.checked = localStorage.getItem("past") !== "off";
  const label = element("label");
  label.title = "Search the entries you have seen and the older ones too";
  label.append(past, "Past entries");
  form.append(open, field, clear, label);

  let pause = 0;
  // What `changed` was last told of.
  let told = "";

  const words = () => field.value.trim();
  // The keyboard of a touch screen leaves its room to the entries when the field is done with.
  const touched = () => matchMedia("(pointer: coarse)").matches;

  function draw(): void {
    const on = words() !== "";
    // The focus on the button that opens the field is no opening yet: the press would lose its button.
    const inside = form.contains(document.activeElement) && document.activeElement !== open;
    form.classList.toggle("opened", on || inside);
    clear.hidden = label.hidden = !on;
  }

  /** Tells what the field holds now, unless it has been told. A space after the last word ends the word, and the search is another one. */
  function tell(): void {
    clearTimeout(pause);
    const now = words() && field.value;
    if (now === told) return;
    told = now;
    changed();
  }

  open.onclick = () => {
    form.classList.add("opened");
    field.focus();
  };
  field.oninput = () => {
    draw();
    clearTimeout(pause);
    pause = setTimeout(tell, words() ? PAUSE : 0);
  };
  form.onsubmit = (e) => {
    e.preventDefault();
    tell();
    if (touched()) field.blur();
  };
  clear.onclick = () => {
    field.value = "";
    tell();
    if (touched()) draw();
    else field.focus();
  };
  field.onkeydown = (e) => {
    if (e.key !== "Escape") return;
    if (field.value === "") field.blur();
    else clear.click();
  };
  past.onchange = () => {
    localStorage.setItem("past", past.checked ? "on" : "off");
    changed();
  };
  form.addEventListener("focusin", draw);
  form.addEventListener("focusout", () => setTimeout(draw));

  return {
    show(sought) {
      form.hidden = sought === null;
      clearTimeout(pause);
      told = sought ?? "";
      if (field.value !== told) field.value = told;
      draw();
    },
    sought: () => ({ words: told, past: past.checked }),
  };
}
