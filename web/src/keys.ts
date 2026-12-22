import { cardFocus } from "./card.js";
import { button, element } from "./dom.js";
import { say } from "./language.js";

/** The keys by their places on the keyboard, so that they work in any layout. */
const KEYS: Record<string, "next" | "previous" | "open" | "bookmark"> = {
  KeyJ: "next",
  KeyK: "previous",
  KeyO: "open",
  KeyS: "bookmark",
};

/** The keys that go along the folders and the tags of the side panel, a step forward or back. */
const PANEL: Record<string, [group: "folder" | "tag", step: 1 | -1]> = {
  "Shift+KeyJ": ["folder", 1],
  "Shift+KeyK": ["folder", -1],
  KeyT: ["tag", 1],
  "Shift+KeyT": ["tag", -1],
};

/** What "?" shows: the keys and what each of them does. */
const HELP = [
  ["j", say("The next card")],
  ["k", say("The previous card")],
  ["o, Enter", say("Open the article")],
  ["s", say("Bookmark, or take the bookmark away")],
  ["Shift+j", say("The next folder")],
  ["Shift+k", say("The previous folder")],
  ["t", say("The next tag")],
  ["Shift+t", say("The previous tag")],
  ["?", say("These keys")],
];

/** The list of the keys, over the page until the reader closes it. */
function keyList(): HTMLDialogElement {
  const dialog = element("dialog", "keys");
  const heading = element("h2", "", say("Keys"));
  heading.id = "keys";
  dialog.setAttribute("aria-labelledby", heading.id);
  const list = element("dl");
  for (const [keys, what] of HELP) list.append(element("dt", "", keys), element("dd", "", what));
  dialog.append(
    heading,
    list,
    button(say("Close"), () => dialog.close(), "main"),
  );
  document.body.append(dialog);
  return dialog;
}

/**
 * The link to the next or the previous folder, "All" first, and round again
 * past the last. From a view that is none of them the way begins at "All",
 * or at the last folder going back.
 */
function toFolder(step: 1 | -1): HTMLAnchorElement | undefined {
  const links = [...document.querySelectorAll<HTMLAnchorElement>("#folders a[data-folder]")];
  const i = links.findIndex((a) => a.hasAttribute("aria-current"));
  const to = i === -1 ? links.at(step === 1 ? 0 : -1) : links[(i + step + links.length) % links.length];
  return to === links[i] ? undefined : to;
}

/** The link to the next or the previous tag. Past the last tag and before the first comes the chosen one, whose press takes it away. */
function toTag(step: 1 | -1): HTMLAnchorElement | undefined {
  const links = [...document.querySelectorAll<HTMLAnchorElement>("#tags a[data-tag]")];
  const i = links.findIndex((a) => a.hasAttribute("aria-current"));
  if (i === -1) return links.at(step === 1 ? 0 : -1);
  return links[i + step] ?? links[i];
}

/**
 * Reads the list of cards on the screen from the keyboard. "j" brings the
 * next card to the top edge of the reading area and puts the focus on it, so
 * that the card before it passes the edge as with scrolling, and "k" brings
 * the previous one. "o" opens the article of the card in focus, and
 * "s" bookmarks it or takes the bookmark away. Shift with "j" and "k" goes to the
 * next and the previous folder, and "t" with and without Shift goes along the
 * tags, as presses on their links in the side panel do. "?" lists the keys.
 * The keys do nothing while the reader writes in a field or the menu is open.
 */
export function startKeys(main: HTMLElement, edge: () => number, bottom: () => number, menuOpen: () => boolean): void {
  const top = (el: Element) => el.getBoundingClientRect().top;
  const onScreen = (el: Element) => {
    const box = el.getBoundingClientRect();
    return box.bottom > edge() && box.top < bottom();
  };

  /** The next card: after the one in focus, else at the line of the reading position on the screen, else the first under the top edge. */
  function next(cards: HTMLElement[], current: HTMLElement | null): HTMLElement | undefined {
    if (current) return cards[cards.indexOf(current) + 1];
    const line = main.querySelector(".cards > .mark");
    if (line && onScreen(line)) return (line.nextElementSibling as HTMLElement | null) ?? undefined;
    return cards.find((card) => top(card) > edge() + 1);
  }

  /** The previous card: before the one in focus, else the last that begins above the top edge. */
  function previous(cards: HTMLElement[], current: HTMLElement | null): HTMLElement | undefined {
    if (current) return cards[cards.indexOf(current) - 1];
    return cards.filter((card) => top(card) < edge() - 1).at(-1);
  }

  let help: HTMLDialogElement | null = null;

  document.addEventListener("keydown", (e) => {
    if (e.ctrlKey || e.metaKey || e.altKey || e.isComposing || menuOpen() || help?.open) return;
    if (document.querySelector(":popover-open")) return;
    if (e.target instanceof Element && e.target.closest("input, textarea, select, [contenteditable]")) return;
    // "?" by its sign, and by its place in a layout that has another sign there.
    if (e.key === "?" || (e.code === "Slash" && e.shiftKey)) {
      e.preventDefault();
      (help ??= keyList()).showModal();
      return;
    }
    const key = (e.shiftKey ? "Shift+" : "") + e.code;
    if (key in PANEL) {
      const [group, step] = PANEL[key];
      const link = group === "folder" ? toFolder(step) : toTag(step);
      if (!link) return;
      e.preventDefault();
      link.click();
      return;
    }
    const action = KEYS[key];
    if (!action) return;
    const cards = [...main.querySelectorAll<HTMLElement>(".cards > .card")];
    if (cards.length === 0) return;
    // The card in focus, while it is on the screen. Once the reader has scrolled it away, the screen decides where to go.
    const focused = document.activeElement?.closest<HTMLElement>(".cards > .card") ?? null;
    const current = focused && onScreen(focused) ? focused : null;

    if (action === "open" || action === "bookmark") {
      const control = current?.querySelector<HTMLElement>(action === "open" ? "a.headline" : ".bookmark");
      if (!control) return;
      e.preventDefault();
      control.click();
      return;
    }
    e.preventDefault();
    const to = action === "next" ? next(cards, current) : previous(cards, current);
    if (to) {
      // Rounded up, so that the card before it passes the edge whole.
      window.scrollBy(0, Math.ceil(top(to) - edge()));
      cardFocus(to)?.focus({ preventScroll: true });
    } else if (action === "next") {
      // Past the last card the end of the list comes on the screen, with the button that calls what has come since.
      window.scrollTo(0, document.documentElement.scrollHeight);
      main.querySelector<HTMLElement>(".end button")?.focus({ preventScroll: true });
    } else {
      // Above the first card the older ones load.
      window.scrollTo(0, 0);
    }
  });
}
