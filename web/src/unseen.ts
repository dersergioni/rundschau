import { Unseen, ask } from "./api.js";
import { element } from "./dom.js";
import { queryOf } from "./router.js";

/** The page looks this often, in ms, what the feeds and the other devices have changed. */
const LOOK_EVERY = 15_000;

let unseen: Unseen = { all: 0, folders: {}, tags: {} };

/** A link of the side panel to a timeline, with the number of the unseen entries that wait there. The common timeline is the folder without an id. */
export function timelineLink(name: string, to: { folder: string } | { tag: string }): HTMLAnchorElement {
  const a = element("a");
  Object.assign(a.dataset, to);
  a.append(element("span", "view", name), element("span", "count"));
  tell(a);
  return a;
}

function tell(a: HTMLAnchorElement): void {
  const { folder, tag } = a.dataset;
  const count = tag !== undefined ? unseen.tags[tag] : folder ? unseen.folders[folder] : unseen.all;
  a.querySelector(".count")!.textContent = count ? String(count) : "";
  const name = a.querySelector(".view")!.textContent;
  a.ariaLabel = count ? `${name}, ${count} unseen` : name;
}

/**
 * Keeps the numbers of the links in `panel` right for the timeline that
 * `shown` names, and tells `counted` the number of that timeline. The
 * function that it gives counts anew at once. The links stay in their place,
 * so that a press on one is not lost.
 */
export function startUnseen(
  panel: HTMLElement,
  shown: () => { folder: number | null; tag: string | null },
  counted: (left: number) => void,
): () => void {
  let counting = false;
  let again = false;

  async function count(): Promise<void> {
    again = true;
    if (counting) return;
    counting = true;
    while (again) {
      again = false;
      const { folder, tag } = shown();
      const query = queryOf(folder, tag);
      const now = await ask<Unseen>(`/api/unseen?${query}`).catch(() => null);
      const left = shown();
      // The reader has gone to another timeline meanwhile, or is signed out.
      if (now === null || queryOf(left.folder, left.tag) !== query) continue;
      unseen = now;
      for (const a of panel.querySelectorAll<HTMLAnchorElement>("a:has(.count)")) tell(a);
      counted((tag !== null ? now.tags[tag] : folder !== null ? now.folders[folder] : now.all) ?? 0);
    }
    counting = false;
  }

  setInterval(() => {
    if (!document.hidden) void count();
  }, LOOK_EVERY);
  return () => void count();
}
