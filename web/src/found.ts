import { Card, FoundCards, ask } from "./api.js";
import { cardFocus, cardRow } from "./card.js";
import { button, element } from "./dom.js";
import { lookOf } from "./looks.js";
import { queryOf } from "./router.js";
import type { Sought } from "./search.js";
import type { Frame } from "./shell.js";

/** What the shell tells the search on the screen. */
export type FoundView = {
  /** There is something else to seek. */
  seek(sought: Sought): void;
  /** The look of the timeline has changed. */
  relook(): void;
};

/**
 * Shows what a search finds in a timeline, in the place of the timeline: the
 * entries whose headlines have every word of it, in any of its forms, the
 * newest first. Nothing here marks an entry as seen.
 */
export function showFound(folder: number | null, tag: string | null, frame: Frame): FoundView {
  const { main, signal } = frame;
  const list = element("ol", "cards");
  const end = element("p", "end");
  end.role = "status";
  main.replaceChildren(list, end);
  let look = lookOf(folder);
  list.classList.toggle("tiles", look === "pictures");

  let sought: Sought = { words: "", past: true };
  // What the list shows.
  let shown: Card[] = [];
  // The count of the calls, by which an answer that comes too late is known.
  let calls = 0;

  function row(card: Card): HTMLElement {
    const el = cardRow(card, look);
    el.classList.toggle("seen", !card.unseen);
    return el;
  }

  /** Asks for what the search finds: from the newest entry, or what follows the last one shown. What stood there stays until the answer. */
  async function load(after?: Card): Promise<void> {
    const mine = ++calls;
    const query = new URLSearchParams(queryOf(folder, tag));
    query.set("q", sought.words);
    query.set("past", String(sought.past));
    if (after) {
      query.set("time", String(after.time));
      query.set("id", String(after.id));
    }
    let found: FoundCards;
    try {
      found = await ask<FoundCards>(`/api/search?${query}`, signal);
    } catch (e) {
      // The server has refused the search, or the reader has left.
      if (mine === calls && !signal.aborted) end.textContent = `Failed: ${(e as Error).message}`;
      return;
    }
    if (mine !== calls || signal.aborted) return;
    if (!after) {
      shown = [];
      list.replaceChildren();
      window.scrollTo(0, 0);
    }
    shown.push(...found.cards);
    list.append(...found.cards.map(row));
    const nothing = sought.past ? "Nothing found" : "Nothing found among the unseen entries";
    end.textContent = shown.length === 0 ? nothing : "";
    if (found.more) {
      const more = button("More", async () => {
        // The reader who goes on from the keyboard goes on from the first entry that comes.
        const fromKeys = document.activeElement === more;
        const first = list.children.length;
        await load(shown.at(-1));
        if (fromKeys && document.activeElement === document.body) cardFocus(list.children[first])?.focus();
      });
      end.append(more);
    }
  }

  return {
    seek(to) {
      sought = to;
      void load();
    },
    relook() {
      look = lookOf(folder);
      list.classList.toggle("tiles", look === "pictures");
      list.replaceChildren(...shown.map(row));
    },
  };
}
