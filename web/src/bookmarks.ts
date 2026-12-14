import { Card, ask } from "./api.js";
import { cardRow } from "./card.js";
import { element } from "./dom.js";
import { kept } from "./router.js";
import type { Frame } from "./shell.js";
import { inTurn } from "./turn.js";

/**
 * Shows the bookmarked entries, the last bookmarked first. They are asked
 * for after a bookmark that is still on its way to the server.
 */
export function showBookmarks(frame: Frame): void {
  const { main, signal } = frame;
  const end = element("p", "end");
  main.replaceChildren(end);
  inTurn(async () => {
    if (signal.aborted) return;
    let cards: Card[];
    try {
      cards = await ask<Card[]>("/api/bookmarks", signal);
    } catch {
      // The reader has left before an answer came.
      return;
    }
    if (signal.aborted) return;
    const list = element("ol", "cards bookmarks");
    list.append(...cards.map((card) => cardRow(card)));
    main.prepend(list);
    if (cards.length === 0) end.textContent = "No bookmarks";
    window.scrollTo(0, kept().top ?? 0);
  });
}
