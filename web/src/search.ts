import { element, exactField, isTouched } from "./dom.js";
import { say } from "./language.js";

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
  /** Whether the reader is in the field or at what stands beside it. */
  hasFocus(): boolean;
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
 * when there is something else to seek, and when there is nothing any more,
 * and `left` when the reader goes out of the field.
 */
export function startSearch(form: HTMLFormElement, changed: () => void, left: () => void): SearchField {
  const open = iconButton(say("Search"), LENS);
  open.classList.add("open");
  const field = exactField(say("Headline or source"));
  field.enterKeyHint = "search";
  field.setAttribute("aria-label", say("Headline or source"));
  const clear = iconButton(say("Clear the search"), CROSS);
  clear.classList.add("clear");
  const past = element("input");
  past.type = "checkbox";
  // The browser keeps the choice, so each device has its own.
  past.checked = localStorage.getItem("past") !== "off";
  const label = element("label");
  label.title = say("Search the entries you have seen and the older ones too");
  label.append(past, say("Past entries"));
  form.append(open, field, clear, label);

  // Runs while the field holds what has not been told yet.
  let pause = 0;
  // What `changed` was last told of.
  let told = "";

  const words = () => field.value.trim();
  const hasFocus = () => form.contains(document.activeElement);

  function draw(): void {
    const filled = words() !== "";
    form.classList.toggle("filled", filled);
    // The focus on the button that opens the field is no opening yet: the press would lose its button.
    form.classList.toggle("opened", filled || (hasFocus() && document.activeElement !== open));
  }

  function stopPause(): void {
    clearTimeout(pause);
    pause = 0;
  }

  /** Tells what the field holds now, unless it has been told. A space after the last word ends the word, and the search is another one. */
  function tell(): void {
    stopPause();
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
    stopPause();
    pause = setTimeout(tell, PAUSE);
  };
  form.onsubmit = (e) => {
    e.preventDefault();
    tell();
    if (isTouched()) field.blur();
  };
  clear.onclick = () => {
    field.value = "";
    // On a touch screen the timeline gets the room of the keyboard back, elsewhere the next word can be typed.
    if (isTouched()) field.blur();
    else field.focus();
    draw();
    tell();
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
  // The focus comes to its next place after this event.
  form.addEventListener("focusout", () =>
    setTimeout(() => {
      draw();
      if (!hasFocus()) left();
    }),
  );

  return {
    show(sought) {
      form.hidden = sought === null;
      if (sought === null) stopPause();
      told = sought ?? "";
      // What the reader is typing stays, and is told after its pause.
      if (!pause && field.value !== told) field.value = told;
      draw();
    },
    sought: () => ({ words: told, past: past.checked }),
    hasFocus,
  };
}
