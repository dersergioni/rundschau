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

export function setLook(folder: number | null, look: Look): void {
  const looks = kept();
  looks.own[name(folder)] = look;
  keep(looks);
}

/** Gives every view the look. */
export function setLookOfAll(look: Look): void {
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
export function oneLook(): boolean {
  return Object.keys(kept().own).length === 0;
}
