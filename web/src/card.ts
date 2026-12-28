import { Card, put, remove } from "./api.js";
import { element } from "./dom.js";
import { say } from "./language.js";
import type { Look } from "./looks.js";
import { sourceAt } from "./router.js";
import { when } from "./time.js";
import { inTurn } from "./turn.js";

const BOOKMARK = `<svg viewBox="0 0 18 18" aria-hidden="true"><path d="M5.25 3h7.5v12L9 12.1 5.25 15z" /></svg>`;

/** A link that opens in a tab of its own. */
function outside(link: HTMLAnchorElement, address: string): void {
  link.href = address;
  link.target = "_blank";
  link.rel = "noopener noreferrer";
}

/**
 * The place of the picture of an entry. It has its size from the start, so
 * that a picture that arrives moves nothing. `missing` is told when one that
 * was to come does not.
 */
function media(card: Card, missing: () => void): HTMLElement {
  const media = element("div", "media");
  if (!card.picture) return media;
  const picture = element("img", "picture");
  picture.src = `/api/entries/${card.id}/picture`;
  picture.alt = "";
  picture.loading = "lazy";
  picture.decoding = "async";
  picture.onerror = () => {
    // The card itself keeps this, for a row that is drawn anew from it.
    card.picture = false;
    missing();
  };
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

/** What stands between two parts of a line. A line that breaks there ends with the dot. */
const DOT = "\u00a0· ";

/**
 * An entry in a list: its headline as a link to the article, its source as a
 * link to the timeline of that source, its time, a link to its discussion
 * when it has one, the tags of its source, and its bookmark. Once the reader
 * has opened its article it is fainter and says "watched" in its upper left
 * corner, where a short video says "short". In the look "compact" it is a row,
 * and in the look "small" one with the beginning of its description under the
 * headline and its picture at the end. A row that turns out to have no picture
 * gives the room to its text and tells so with the event "bare". In the look
 * "pictures" the entry is a tile, with its picture or its description above
 * the headline. `tag` is the one that narrows the list.
 */
export function cardRow(card: Card, look: Look, tag: string | null = null): HTMLLIElement {
  const tile = look === "pictures";
  const row = element("li", look === "compact" ? "card" : `card ${look}`);
  // The text of a row stands in a place of its own. A tile holds it itself.
  const text = tile ? row : element("div");
  const labels = element("div", "labels");
  const [watched, short] = [say("watched"), say("short")].map((word) => element("span", "", word));
  const headline = element(card.link ? "a" : "span", "headline", card.headline);
  if (headline instanceof HTMLAnchorElement) outside(headline, card.link!);
  const time = element("time", "", when(card.time));
  time.dateTime = new Date(card.time * 1000).toISOString();
  const source = element(card.source_id === null ? "span" : "a", "source", card.source);
  if (source instanceof HTMLAnchorElement) source.href = sourceAt(card.source_id!, tag);
  const meta = element("p", "meta");
  meta.append(source, DOT, time);
  if (card.discussion) {
    const discussion = element("a", "discussion", say("comments"));
    outside(discussion, card.discussion);
    meta.append(DOT, discussion);
  }
  card.tags.forEach((tag, i) => meta.append(i === 0 ? DOT : " ", element("span", "tag", `#${tag}`)));
  const showOpened = () => {
    row.classList.toggle("opened", card.opened);
    labels.replaceChildren(...(card.opened ? [watched] : []), ...(card.short ? [short] : []));
  };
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

  const bookmark = element("button", "icon bookmark");
  bookmark.type = "button";
  bookmark.innerHTML = BOOKMARK;
  bookmark.setAttribute("aria-label", say("Bookmark"));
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

  if (look === "compact") {
    text.append(headline, meta);
    row.append(text, bookmark);
  } else {
    const base = element("div", "base");
    base.append(meta, bookmark);
    const about = card.description ? [element("p", "about", card.description)] : [];
    if (tile) {
      const place = media(card, () => place.replaceChildren(...about));
      if (!card.picture) place.append(...about);
      row.append(place, headline, base);
    } else {
      text.append(headline, ...about);
      row.append(text, base);
      if (card.picture) {
        const place = media(card, () => {
          place.remove();
          row.dispatchEvent(new Event("bare", { bubbles: true }));
        });
        row.append(place);
      }
    }
  }
  text.prepend(labels);
  showOpened();
  return row;
}

/** Where the focus reaches a card: its first control that takes the focus. */
export const cardFocus = (row: Element | undefined) =>
  row?.querySelector<HTMLElement>("a.headline, a.source, a.discussion, .bookmark") ?? null;
