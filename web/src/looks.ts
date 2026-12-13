import { element } from "./dom.js";

const PICTURES = `<svg viewBox="0 0 18 18" aria-hidden="true"><path class="frame" d="M2.75 2.75h5v5h-5zM10.25 2.75h5v5h-5zM2.75 10.25h5v5h-5zM10.25 10.25h5v5h-5z" /></svg>`;

/** How a timeline shows its entries: the headlines alone, or each with its picture and its description. */
export type Look = "compact" | "pictures";

/**
 * The looks of the views. The browser keeps them, so each device has its own.
 * `all` is the look that every view has until the reader gives it another,
 * and `own` holds the looks of the views that differ from it.
 */
type Kept = { all: Look; own: Record<string, Look> };

const isLook = (value: unknown): value is Look => value === "compact" || value === "pictures";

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

/** The name under which the look of the common timeline or of a folder is kept. */
const name = (folder: number | null) => (folder === null ? "common" : String(folder));

export function lookOf(folder: number | null): Look {
  const { all, own } = kept();
  return own[name(folder)] ?? all;
}

function setLook(folder: number | null, look: Look): void {
  const looks = kept();
  looks.own[name(folder)] = look;
  keep(looks);
}

/** Gives every view the look. */
function setLookOfAll(look: Look): void {
  keep({ all: look, own: {} });
}

/** Forgets the looks of the folders that are gone, so that a new folder with the id of one starts without a look. */
export function keepLooksOf(folders: number[]): void {
  const looks = kept();
  const there = new Set([name(null), ...folders.map(name)]);
  const own = Object.fromEntries(Object.entries(looks.own).filter(([view]) => there.has(view)));
  if (Object.keys(own).length < Object.keys(looks.own).length) keep({ ...looks, own });
}

/** Whether every view has one look. */
function oneLook(): boolean {
  return Object.keys(kept().own).length === 0;
}

export type LookSwitch = {
  /** Shows the look of the timeline on the screen, or no switch on a view without one. */
  show(timeline: { folder: number | null } | null): void;
};

/**
 * The switch in the bar that gives a timeline its look, and the button that
 * gives this look to every timeline, offered after a change to the others
 * that have another one. `changed` is told when the timeline on the screen
 * has a new look.
 */
export function startLooks(place: HTMLElement, changed: () => void): LookSwitch {
  const pictures = element("button", "icon");
  pictures.innerHTML = PICTURES;
  pictures.setAttribute("aria-label", "Pictures");
  pictures.title = "Tiles with pictures";
  const forAll = element("button", "for-all", "For all");
  forAll.title = "Give every timeline this look";
  place.append(pictures, forAll);
  let folder: number | null = null;

  function draw(offered: boolean): void {
    pictures.setAttribute("aria-pressed", String(lookOf(folder) === "pictures"));
    forAll.hidden = !offered || oneLook();
  }

  pictures.onclick = () => {
    setLook(folder, lookOf(folder) === "pictures" ? "compact" : "pictures");
    draw(true);
    changed();
  };
  forAll.onclick = () => {
    setLookOfAll(lookOf(folder));
    const focused = document.activeElement === forAll;
    draw(false);
    if (focused) pictures.focus();
  };

  return {
    show(timeline) {
      place.hidden = timeline === null;
      folder = timeline?.folder ?? null;
      draw(false);
    },
  };
}
