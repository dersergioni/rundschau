import { Card, put, remove } from "./api.js";
import { element } from "./dom.js";
import type { Look } from "./looks.js";
import { sourceAt } from "./router.js";
import { when } from "./time.js";
import { inTurn } from "./turn.js";

const OPENED = `<svg viewBox="0 0 18 18" role="img" aria-label="opened"><path d="M3.5 9.5l3.75 3.75 7.25-8" /></svg>`;
const BOOKMARK = `<svg viewBox="0 0 18 18" aria-hidden="true"><path d="M5.25 3h7.5v12L9 12.1 5.25 15z" /></svg>`;

/** A link that opens in a tab of its own. */
function outside(link: HTMLAnchorElement, address: string): void {
  link.href = address;
  link.target = "_blank";
  link.rel = "noopener noreferrer";
}

/**
 * The upper part of a tile: the picture of the entry, and without one its
 * description. It has its size from the start, so that a picture that
 * arrives, or does not, moves nothing.
 */
function media(card: Card): HTMLElement {
  const media = element("div", "media");
  const about = () => media.replaceChildren(...(card.description ? [element("p", "about", card.description)] : []));
  if (!card.picture) {
    about();
    return media;
  }
  const picture = element("img", "picture");
  picture.src = `/api/entries/${card.id}/picture`;
  picture.alt = "";
  picture.loading = "lazy";
  picture.decoding = "async";
  picture.onerror = about;
  if (card.link) {
    // The headline is the link of the card for a keyboard and for a screen reader.
    const link = element("a");
    outside(link, card.link);
    link.tabIndex = -1;
    link.setAttribute("aria-hidden", "true");
    link.append(picture);
    media.append(link);
  } else {
    media.append(picture);
  }
  return media;
}

/**
 * An entry in a list: its headline as a link to the article, its source as a
 * link to the timeline of that source, its time, a link to its discussion
 * when it has one, a sign once the reader has opened its article, and its
 * bookmark. In the look "compact" it is a row. In
 * the look "pictures" it is a tile, with its picture or its description
 * above the headline. `tag` is the one that narrows the list.
 */
export function cardRow(card: Card, look: Look = "compact", tag: string | null = null): HTMLLIElement {
  const tile = look === "pictures";
  const row = element("li", tile ? "card pictures" : "card");
  const headline = element(card.link ? "a" : "span", "headline", card.headline);
  if (headline instanceof HTMLAnchorElement) outside(headline, card.link!);
  const time = element("time", "", when(card.time));
  time.dateTime = new Date(card.time * 1000).toISOString();
  const source = element(card.source_id === null ? "span" : "a", "source", card.source);
  if (source instanceof HTMLAnchorElement) source.href = sourceAt(card.source_id!, tag);
  const meta = element("p", "meta");
  meta.append(source, " · ", time);
  if (card.discussion) {
    const discussion = element("a", "discussion", "comments");
    outside(discussion, card.discussion);
    meta.append(" · ", discussion);
  }
  const opened = element("span", "opened");
  opened.innerHTML = ` · ${OPENED}`;
  const showOpened = () => (card.opened ? meta.append(opened) : opened.remove());
  // The headline and the picture open the article, with a click or the middle button.
  const opening = (event: MouseEvent) => {
    if (card.opened || event.button > 1 || !(event.target as Element).closest("a.headline, .media a")) return;
    card.opened = true;
    showOpened();
    put(`/api/entries/${card.id}/opened`).catch(() => {
      card.opened = false;
      showOpened();
    });
  };
  row.addEventListener("click", opening);
  row.addEventListener("auxclick", opening);
  showOpened();

  const bookmark = element("button", "icon bookmark");
  bookmark.type = "button";
  bookmark.innerHTML = BOOKMARK;
  bookmark.setAttribute("aria-label", "Bookmark");
  // The card itself keeps the state, for a row that is drawn anew from it.
  const show = () => {
    bookmark.setAttribute("aria-pressed", String(card.bookmarked));
    row.classList.toggle("bookmarked", card.bookmarked);
  };
  bookmark.onclick = () => {
    const to = (card.bookmarked = !card.bookmarked);
    show();
    const path = `/api/entries/${card.id}/bookmark`;
    inTurn(async () => {
      try {
        await (to ? put(path) : remove(path));
      } catch {
        // The server has not taken the change.
        card.bookmarked = !to;
        show();
      }
    });
  };
  show();

  if (tile) {
    const base = element("div", "base");
    base.append(meta, bookmark);
    row.append(media(card), headline, base);
  } else {
    const text = element("div");
    text.append(headline, meta);
    row.append(text, bookmark);
  }
  return row;
}

/** Where the focus reaches a card: its first control that takes the focus. */
export const cardFocus = (row: Element | undefined) =>
  row?.querySelector<HTMLElement>("a.headline, a.source, a.discussion, .bookmark") ?? null;
