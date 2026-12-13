import { Card, FoundCards, ask } from "./api.js";
import { cardFocus, cardRow } from "./card.js";
import { button, element } from "./dom.js";
import { searchAt } from "./router.js";
import type { Frame } from "./shell.js";

/**
 * Shows the search, of `words` when the address names them. The reader
 * types words, and the entries whose headlines have every one of them, in
 * any of its forms, stand below, the newest first. Nothing here marks an
 * entry as seen.
 */
export function showSearch(words: string, frame: Frame): void {
  const { main, signal } = frame;
  const form = element("form", "search");
  const field = element("input");
  field.required = true;
  field.autocapitalize = "off";
  field.enterKeyHint = "search";
  field.placeholder = "Words of a headline";
  field.setAttribute("aria-label", "Search");
  form.append(field, element("button", "main", "Search"));
  const list = element("ol", "cards");
  const end = element("p", "end");
  end.role = "status";
  main.replaceChildren(form, list, end);
  field.focus();

  // The words that were sought last, and what the list shows of them.
  let sought = "";
  let shown: Card[] = [];
  // The count of the calls, by which an answer that comes too late is known.
  let calls = 0;

  /** Asks for what the search finds: from the newest entry, or what follows the last one shown. */
  async function load(after?: Card): Promise<void> {
    const mine = ++calls;
    const from = after ? `&time=${after.time}&id=${after.id}` : "";
    end.textContent = "Searching";
    let found: FoundCards;
    try {
      found = await ask<FoundCards>(`/api/search?q=${encodeURIComponent(sought)}${from}`, signal);
    } catch (e) {
      // The server has refused the search, or the reader has left.
      if (mine === calls && !signal.aborted) end.textContent = `Failed: ${(e as Error).message}`;
      return;
    }
    if (mine !== calls || signal.aborted) return;
    if (!after) {
      shown = [];
      list.replaceChildren();
    }
    shown.push(...found.cards);
    list.append(...found.cards.map((card) => cardRow(card)));
    end.textContent = shown.length === 0 ? "Nothing found" : "";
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

  form.onsubmit = (e) => {
    e.preventDefault();
    sought = field.value;
    // The address names the search, so that the reader comes back to it.
    history.replaceState(null, "", searchAt(sought));
    void load();
  };
  if (words) {
    field.value = sought = words;
    void load();
  }
}
