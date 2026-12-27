import { element } from "./dom.js";
import { say } from "./language.js";
import { ALL, Scope } from "./router.js";
import type { Phrase } from "./words/ru.js";

/**
 * How a list shows its cards, in the order in which the switch goes through
 * the looks: as rows, as rows with a small picture each, or as tiles with a
 * large one.
 */
const LOOKS = ["compact", "small", "pictures"] as const;
export type Look = (typeof LOOKS)[number];

/** A list that has a look: a timeline or the bookmarks. */
type List = Scope | "bookmarks";

const SIGNS: Record<Look, { name: Phrase; lines: string; pictures: string }> = {
  compact: {
    name: "Look: list",
    lines: "M2.5 4.5h1.5M6.5 4.5h9M2.5 9h1.5M6.5 9h9M2.5 13.5h1.5M6.5 13.5h9",
    pictures: "",
  },
  small: {
    name: "Look: list with pictures",
    lines: "M2.5 3.75h5.5M2.5 6.75h5.5M2.5 11.25h5.5M2.5 14.25h5.5",
    pictures: "M11 3h4.5v4.5h-4.5zM11 10.5h4.5v4.5h-4.5z",
  },
  pictures: {
    name: "Look: tiles",
    lines: "",
    pictures: "M2.75 2.75h4.5v4.5h-4.5zM10.75 2.75h4.5v4.5h-4.5zM2.75 10.75h4.5v4.5h-4.5zM10.75 10.75h4.5v4.5h-4.5z",
  },
};

/**
 * The looks of the lists. The browser keeps them, so each device has its own.
 * `all` is the look that every list has until the reader gives it another,
 * and `own` holds the looks of the lists that differ from it.
 */
type Kept = { all: Look; own: Record<string, Look> };

const isLook = (value: unknown): value is Look => LOOKS.includes(value as Look);

function kept(): Kept {
  try {
    const { all, own } = JSON.parse(localStorage.getItem("looks") ?? "{}");
    const differing = Object.entries(own ?? {}).filter(([, look]) => isLook(look) && look !== all);
    if (isLook(all)) return { all, own: Object.fromEntries(differing) as Record<string, Look> };
  } catch {
    // What is kept is not what this page has written.
  }
  return { all: "compact", own: {} };
}

const keep = (looks: Kept) => localStorage.setItem("looks", JSON.stringify(looks));

/** The name under which the look of a list is kept. A folder has one look, whatever tag narrows it. */
function name(list: List): string {
  if (list === "bookmarks") return list;
  const { folder, source } = list;
  if (source !== null) return `source ${source}`;
  return folder === null ? "common" : String(folder);
}

export function lookOf(list: List): Look {
  const { all, own } = kept();
  return own[name(list)] ?? all;
}

function setLook(list: List, look: Look): void {
  const looks = kept();
  looks.own[name(list)] = look;
  keep(looks);
}

/** Gives every list the look. */
function setLookOfAll(look: Look): void {
  keep({ all: look, own: {} });
}

/**
 * Forgets the looks of the folders that are gone, so that a new folder with
 * the id of one starts without a look. The id of a source stays its own.
 */
export function keepLooksOf(folders: number[]): void {
  const looks = kept();
  const there = new Set((["bookmarks", ALL, ...folders.map((folder) => ({ ...ALL, folder }))] as List[]).map(name));
  const stays = (list: string) => there.has(list) || list.startsWith("source ");
  const own = Object.fromEntries(Object.entries(looks.own).filter(([list]) => stays(list)));
  if (Object.keys(own).length < Object.keys(looks.own).length) keep({ ...looks, own });
}

/** Whether every list has one look. */
function oneLook(): boolean {
  return Object.keys(kept().own).length === 0;
}

export type LookSwitch = {
  /** Shows the look of the list on the screen, or no switch on a view without one. */
  show(list: List | null): void;
};

/**
 * Puts the rows of a list in the place of the same rows in another look. The
 * card at the top edge stays there, and one that the edge cuts comes out
 * from under it.
 */
export function redraw(list: HTMLElement, look: Look, rows: HTMLElement[], edge: number): void {
  const at = [...list.children].findIndex((card) => card.getBoundingClientRect().bottom > edge);
  const top = () => list.children[at]?.getBoundingClientRect().top ?? edge;
  const before = Math.max(top(), edge);
  list.classList.toggle("tiles", look === "pictures");
  list.replaceChildren(...rows);
  window.scrollBy(0, top() - before);
}

/**
 * The switch in the bar, which shows the look of a list and gives it the
 * next one, and the button that gives this look to every list, offered
 * after a change while another one differs. `changed` is told when the list
 * on the screen has a new look.
 */
export function startLooks(place: HTMLElement, changed: () => void): LookSwitch {
  const next = element("button", "icon");
  const forAll = element("button", "for-all", say("For all"));
  forAll.title = say("Give every list this look");
  place.append(forAll, next);
  let shown: List = ALL;

  function draw(offered: boolean): void {
    const { name, lines, pictures } = SIGNS[lookOf(shown)];
    next.innerHTML = `<svg viewBox="0 0 18 18" aria-hidden="true"><path d="${lines}" /><path class="photo" d="${pictures}" /></svg>`;
    next.setAttribute("aria-label", say(name));
    next.title = say(name);
    forAll.hidden = !offered || oneLook();
  }

  next.onclick = () => {
    setLook(shown, LOOKS[(LOOKS.indexOf(lookOf(shown)) + 1) % LOOKS.length]);
    draw(true);
    changed();
  };
  forAll.onclick = () => {
    setLookOfAll(lookOf(shown));
    const focused = document.activeElement === forAll;
    draw(false);
    if (focused) next.focus();
  };

  return {
    show(list) {
      place.hidden = list === null;
      shown = list ?? ALL;
      draw(false);
    },
  };
}
