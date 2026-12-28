import { Bookmark, Card, ask, post, remove } from "./api.js";
import { cardRow } from "./card.js";
import { button, element, tellWaiting } from "./dom.js";
import { say } from "./language.js";
import { lookOf, redraw } from "./looks.js";
import { kept, withTag } from "./router.js";
import type { Frame } from "./shell.js";
import { inTurn } from "./turn.js";

/** What the shell tells the bookmarks on the screen. */
export type BookmarksView = {
  /** Their look has changed. */
  relook(): void;
};

/**
 * Shows the bookmarked entries, only those with the tag when one narrows
 * them, the last bookmarked first. They are asked
 * for after a bookmark that is still on its way to the server. A button in
 * the bar takes away the bookmarks of the watched entries at once, and
 * "Undo" in its place puts them back until another press or another view.
 */
export function showBookmarks(tag: string | null, frame: Frame): BookmarksView {
  const { main, tools, signal } = frame;
  // Until the bookmarks have come, there is nothing to draw anew.
  let relook = () => {};
  const end = element("p", "end");
  main.replaceChildren(end);
  const told = tellWaiting(end, signal);
  inTurn(async () => {
    if (signal.aborted) return;
    let cards: Card[];
    try {
      cards = await ask<Card[]>(withTag("/api/bookmarks", tag), signal);
    } catch {
      // The reader has left before an answer came.
      return;
    }
    told();
    if (signal.aborted) return;
    const inLook = () => cards.map((card) => ({ card, row: cardRow(card, lookOf("bookmarks"), tag) }));
    let rows = inLook();
    // The entries that the button has taken out of the list, and the bookmarks of its last press.
    const gone = new Set<number>();
    let taken: Bookmark[] = [];
    const left = () => rows.filter(({ card }) => !gone.has(card.id));

    const list = element("ol", "cards bookmarks");
    const clear = button(say("Remove watched"), () =>
      change(clear, undo, async () => {
        taken = await remove<Bookmark[]>(withTag("/api/bookmarks/opened", tag));
        for (const { id } of taken) gone.add(id);
      }),
    );
    const undo = button(say("Undo"), () =>
      change(undo, clear, async () => {
        await post("/api/bookmarks", taken);
        for (const { id } of taken) gone.delete(id);
        taken = [];
      }),
    );
    tools.replaceChildren(clear, undo);

    /** Shows the button that has work: "Remove watched" while the list shows a watched entry, and otherwise "Undo" after a press. */
    const showButtons = () => {
      clear.hidden = !left().some(({ card }) => card.opened && card.bookmarked);
      undo.hidden = !clear.hidden || taken.length === 0;
    };
    const draw = () => {
      const shown = left();
      list.replaceChildren(...shown.map(({ row }) => row));
      end.textContent = shown.length === 0 ? say("No bookmarks") : "";
      showButtons();
    };
    /**
     * Makes the change of a press in its turn, and draws the list when the
     * server has taken it. The focus of the pressed button goes on to the
     * button that comes in its place.
     */
    function change(pressed: HTMLButtonElement, next: HTMLButtonElement, made: () => Promise<void>): void {
      const focused = document.activeElement === pressed;
      pressed.hidden = true;
      inTurn(async () => {
        try {
          await made();
        } catch {
          // The server has not taken the change.
        }
        draw();
        if (focused && !next.hidden) next.focus({ preventScroll: true });
      });
    }

    // An article opened from the list, or a bookmark pressed, changes what the button can take away.
    list.addEventListener("click", showButtons);
    list.addEventListener("auxclick", showButtons);
    list.classList.toggle("tiles", lookOf("bookmarks") === "pictures");
    main.prepend(list);
    draw();
    window.scrollTo(0, kept().top ?? 0);
    relook = () => {
      rows = inLook();
      const shown = left().map(({ row }) => row);
      redraw(list, lookOf("bookmarks"), shown, frame.edge());
    };
  });
  return { relook: () => relook() };
}
