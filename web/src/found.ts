import { Card, FoundCards, Panel, ask } from "./api.js";
import { cardFocus, cardRow } from "./card.js";
import { button, element, failed, tellWaiting } from "./dom.js";
import { say } from "./language.js";
import { lookOf } from "./looks.js";
import { named, sourcesIn } from "./names.js";
import { Scope, kept, queryOf, sourceAt } from "./router.js";
import type { Sought } from "./search.js";
import type { Frame } from "./shell.js";
import { inTurn } from "./turn.js";
import { timelineLink } from "./unseen.js";

/** So many sources are shown at most, so that the headlines stay in sight. */
const SOURCES = 5;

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
 * newest first. The sources with such a name stand above them. Nothing here
 * marks an entry as seen.
 */
export function showFound(scope: Scope, frame: Frame): FoundView {
  const { main } = frame;
  const places = element("nav", "places");
  places.ariaLabel = say("Sources found");
  const list = element("ol", "cards");
  // Tells how much is found, and stands apart from the button, which is no news for a screen reader.
  const end = element("p", "end");
  end.role = "status";
  const onward = element("p", "end");
  onward.append(button(say("More"), () => load(true)));
  onward.hidden = true;
  main.replaceChildren(places, list, end, onward);
  let look = lookOf(scope);
  list.classList.toggle("tiles", look === "pictures");

  let sought: Sought = { words: "", past: true };
  // What the list shows.
  let shown: Card[] = [];
  // Where the first cards open: at the top, or where the reader left them.
  let top = kept().top ?? 0;
  // Aborted when the reader seeks something else or leaves.
  let seeking = new AbortController();
  frame.signal.addEventListener("abort", () => seeking.abort());

  function row(card: Card): HTMLElement {
    const el = cardRow(card, look, scope.tag);
    el.classList.toggle("seen", !card.unseen);
    return el;
  }

  /**
   * Asks for what the search finds, after the marks that the reader has
   * made before: from the newest entry, or what follows the last one shown.
   * The cards stay until the answer.
   */
  function load(following: boolean): void {
    const { signal } = seeking;
    const told = tellWaiting(end, signal);
    inTurn(async () => {
      if (signal.aborted) return;
      const query = new URLSearchParams(queryOf(scope));
      query.set("q", sought.words);
      query.set("past", String(sought.past));
      const after = shown.at(-1);
      if (following && after) {
        query.set("time", String(after.time));
        query.set("id", String(after.id));
      }
      try {
        const [found, sources] = await Promise.all([ask<FoundCards>(`/api/search?${query}`, signal), frame.sources()]);
        if (signal.aborted) return;
        if (!following) showSources(named(sought.words, sourcesIn(scope, sources)));
        show(found, following);
      } catch (e) {
        // The server has refused the search, unless it has been given up.
        if (!signal.aborted) end.textContent = failed(e);
      }
      told();
    });
  }

  function showSources(sources: Panel["sources"]): void {
    const links = sources.slice(0, SOURCES).map((s) => {
      const a = timelineLink(s.title, { source: String(s.id) });
      a.href = sourceAt(s.id, scope.tag);
      return a;
    });
    const more = sources.length - links.length;
    places.replaceChildren(
      ...(links.length > 0 ? [element("h2", "", say("Sources")), ...links] : []),
      ...(more > 0 ? [element("p", "", say("and {count} more", { count: more }))] : []),
    );
  }

  function show(found: FoundCards, following: boolean): void {
    if (!following) {
      shown = [];
      list.replaceChildren();
    }
    const first = list.children.length;
    // The reader who has called for more from the keyboard goes on from the first entry that comes.
    const called = onward.contains(document.activeElement);
    shown.push(...found.cards);
    list.append(...found.cards.map(row));
    if (called) cardFocus(list.children[first])?.focus();
    onward.hidden = !found.more;
    if (found.more) end.textContent = say("The newest {count}", { count: shown.length });
    else if (shown.length > 0) end.textContent = say("{count} found", { count: shown.length });
    else if (sought.past) end.textContent = places.hasChildNodes() ? say("No headlines found") : say("Nothing found");
    else
      end.textContent = places.hasChildNodes()
        ? say("No headlines found among the unseen entries")
        : say("Nothing found among the unseen entries");
    if (!following) window.scrollTo(0, top);
    top = 0;
  }

  return {
    seek(to) {
      sought = to;
      seeking.abort();
      seeking = new AbortController();
      // What stands under the cards belongs to the search before.
      end.textContent = "";
      onward.hidden = true;
      load(false);
    },
    relook() {
      look = lookOf(scope);
      // The card at the top edge stays there, and one that the edge cuts comes out from under it.
      const edge = frame.edge();
      const at = [...list.children].findIndex((card) => card.getBoundingClientRect().bottom > edge);
      const top = () => list.children[at]?.getBoundingClientRect().top ?? edge;
      const before = Math.max(top(), edge);
      list.classList.toggle("tiles", look === "pictures");
      list.replaceChildren(...shown.map(row));
      window.scrollBy(0, top() - before);
    },
  };
}
