import { Unseen, ask } from "./api.js";
import { element } from "./dom.js";
import { say } from "./language.js";
import { Scope, queryOf } from "./router.js";

/** The page looks this often, in ms, what the feeds and the other devices have changed. */
const LOOK_EVERY = 15_000;

let unseen: Unseen = { all: 0, folders: {}, tags: {}, sources: {} };

/** A link to a timeline, with the number of the unseen entries that wait there. The common timeline is the folder without an id. */
export function timelineLink(
  name: string,
  to: { folder: string } | { source: string } | { tag: string },
): HTMLAnchorElement {
  const a = element("a");
  Object.assign(a.dataset, to);
  a.append(element("span", "view", name), element("span", "count"));
  tell(a);
  return a;
}

function tell(a: HTMLAnchorElement): void {
  const { folder, source, tag } = a.dataset;
  const id = (named: string | undefined) => (named ? Number(named) : null);
  const count = waitingIn({ folder: id(folder), source: id(source), tag: tag ?? null });
  a.querySelector(".count")!.textContent = count ? String(count) : "";
  const name = a.querySelector(".view")!.textContent;
  a.ariaLabel = count ? say("{name}, {count} unseen", { name, count }) : name;
}

/** How many unseen entries wait in a timeline. */
function waitingIn({ folder, tag, source }: Scope): number {
  if (source !== null) return unseen.sources[source] ?? 0;
  if (tag !== null) return unseen.tags[tag] ?? 0;
  if (folder !== null) return unseen.folders[folder] ?? 0;
  return unseen.all;
}

/**
 * Keeps the numbers of the links in `page` right for the timeline that
 * `shown` names, and tells `counted` the number of that timeline. The
 * function that it gives counts anew at once. The links stay in their place,
 * so that a press on one is not lost.
 */
export function startUnseen(page: HTMLElement, shown: () => Scope, counted: (left: number) => void): () => void {
  let counting = false;
  let again = false;

  async function count(): Promise<void> {
    again = true;
    if (counting) return;
    counting = true;
    while (again) {
      again = false;
      const query = queryOf(shown());
      const now = await ask<Unseen>(`/api/unseen?${query}`).catch(() => null);
      // The reader has gone to another timeline meanwhile, or is signed out.
      if (now === null || queryOf(shown()) !== query) continue;
      unseen = now;
      for (const a of page.querySelectorAll<HTMLAnchorElement>("a:has(.count)")) tell(a);
      counted(waitingIn(shown()));
    }
    counting = false;
  }

  setInterval(() => {
    if (!document.hidden) void count();
  }, LOOK_EVERY);
  return () => void count();
}
