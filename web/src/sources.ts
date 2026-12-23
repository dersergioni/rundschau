import { FETCHING_WITHIN, Folder, Found, Imported, Source, Sources, ask, patch, post, put, remove } from "./api.js";
import { button, element, exactField, failed, isTouched, listRow, outcome, redraw } from "./dom.js";
import { say, sayIfKnown } from "./language.js";
import { keep, kept, sourceAt } from "./router.js";
import type { Frame } from "./shell.js";
import { when } from "./time.js";

/** One failed round is not news. The error of a source is shown when it has failed for longer than this, in seconds. */
const FAILING_FOR = 24 * 60 * 60;

const ORIGIN = {
  given: say("this address"),
  declared: say("declared by the site"),
  common: say("at a common address"),
};
const KIND = { articles: say("articles"), section: say("a section"), comments: say("comments") };
const NO_FEED = say(
  "No feed found at this address. If the site links one as RSS or Atom, give the address of that link.",
);

/** An option of a list to choose from: its value and its name. */
type Choice = [value: string, name: string];

/** A heading with the number of the sources under it. */
function headed(name: string, count: HTMLElement): HTMLElement {
  const row = element("div", "headed");
  row.append(element("h2", "heading", name), count);
  return row;
}

/** Gives a list its options. What is chosen stays so while it is there. */
function fill(select: HTMLSelectElement, options: Choice[], chosen = select.value): void {
  select.replaceChildren(...options.map(([value, name]) => new Option(name, value)));
  if (options.some(([value]) => value === chosen)) select.value = chosen;
}

/** What an import tells the reader. */
function report(r: Imported): string {
  let text = r.added === 1 ? say("1 source added") : say("{count} sources added", { count: r.added });
  if (r.present > 0) text += say(", {count} already here", { count: r.present });
  text += ".";
  if (r.refused.length > 0)
    text += say(" Left out, without an http or https address: {list}.", { list: r.refused.join(", ") });
  return text;
}

/**
 * Shows the sources by folder. The reader gives the address of a site,
 * chooses among the feeds that the server finds there, and picks a source to
 * change its title, folder and tags, or to remove it. The name of a source
 * leads to its timeline. Words, a folder and a tag narrow the list, and the
 * reader who comes back finds it as they left it. The folders themselves are
 * changed in the side panel, and the function that this one gives back takes
 * the changed folders into the list. The sources leave as an OPML file, the
 * file in which feed readers pass on their sources, and come in from one.
 * The Shorts of YouTube are shown in the timelines or hidden from them, and
 * hide rules keep out the entries with the words that they name.
 */
export function showSources(frame: Frame): () => Promise<void> {
  const { main, signal } = frame;
  const list = element("div");
  const note = outcome("note");
  // Why a change of the picked source failed.
  const pickedNote = outcome("note");
  // Why a change of what the timelines hide failed.
  const hiddenNote = outcome("note");
  // What the last import brought.
  const told = outcome("told");
  // Tells that the server does its work.
  const health = element("p", "health");
  const address = exactField(say("Site or YouTube channel address"));
  const into = element("select");
  const find = element("button", "main", say("Find feeds"));
  // The feeds found at the address, for the reader to choose from.
  const found = element("div", "found");
  let feeds: Found[] = [];
  // The addresses of the feeds among them that the reader has added.
  const added = new Set<string>();

  // What the list is narrowed to, and how many sources that leaves.
  const words = exactField(say("Name, address or tag"));
  const ofFolder = element("select");
  const ofTag = element("select");
  const left = element("span");
  // How the reader left the list, until it is drawn so.
  let before: ReturnType<typeof kept> | null = kept();

  let listed: Sources = { folders: [], sources: [], shorts: false, hide_rules: [], fetched_at: null, backup_at: null };
  // The source that shows its title as a field, with its folder and the button that removes it.
  let picked: number | null = null;
  // Whether the reader is asked to confirm that the picked source goes.
  let removing = false;
  // The source whose row has made the change that the list is loaded after.
  // The row stays in its place then: a press or a word that is under way in
  // it would be lost with it. The list is drawn when the row closes.
  let changedIn: number | null = null;
  // Tells the tags of the picked source anew in its row.
  let tellTags = () => {};

  /**
   * Waits for a change, shows in `where` why it failed if it did, and loads
   * the list again, with the folders and the tags of the side panel: a
   * source takes its tags along when it comes and goes.
   */
  async function act(change: Promise<unknown>, where = note): Promise<boolean> {
    const row = where === pickedNote ? picked : null;
    let succeeded = true;
    try {
      await change;
      where.textContent = "";
    } catch (e) {
      where.textContent = failed(e);
      succeeded = false;
    }
    changedIn = row;
    await frame.reloadFolders();
    return succeeded;
  }

  const folderChoices = () => listed.folders.map((f): Choice => [String(f.id), f.name]);
  const allTags = () =>
    [...new Set(listed.sources.flatMap((s) => s.tags))].sort((one, other) => one.localeCompare(other));

  function addForm(): HTMLFormElement {
    const form = element("form", "fields");
    // A site is named without "https://" as well.
    address.inputMode = "url";
    address.required = true;
    into.setAttribute("aria-label", say("Folder of the new source"));
    form.append(address, into, find);
    form.onsubmit = async (e) => {
      e.preventDefault();
      const focused = document.activeElement === find;
      find.disabled = true;
      note.textContent = "";
      found.replaceChildren(element("p", "told", say("Looking for feeds")));
      added.clear();
      // An address that gave nothing stays, for the reader to mend it.
      try {
        feeds = await post<Found[]>("/api/find-feeds", { address: address.value }, FETCHING_WITHIN);
        if (feeds.length === 0) note.textContent = NO_FEED;
      } catch (e) {
        feeds = [];
        note.textContent = failed(e);
      }
      find.disabled = false;
      if (focused) find.focus();
      drawFound();
    };
    return form;
  }

  function siftForm(): HTMLFormElement {
    const form = element("form", "fields");
    form.role = "search";
    words.enterKeyHint = "search";
    words.setAttribute("aria-label", say("Words of a source"));
    ofFolder.setAttribute("aria-label", say("Sources of the folder"));
    ofTag.setAttribute("aria-label", say("Sources with the tag"));
    left.role = "status";
    const sift = () => {
      keep({ sifted: { words: words.value, folder: ofFolder.value, tag: ofTag.value } });
      drawList();
    };
    words.oninput = ofFolder.onchange = ofTag.onchange = sift;
    form.onsubmit = (e) => {
      e.preventDefault();
      if (isTouched()) words.blur();
    };
    words.onkeydown = (e) => {
      if (e.key !== "Escape") return;
      words.value = "";
      sift();
    };
    form.append(words, ofFolder, ofTag);
    return form;
  }

  /** Whether the list shows the source: one in the chosen folder, with the chosen tag, and with every typed word in its title, its address or its tags. */
  function sifted(s: Source): boolean {
    if (ofFolder.value && ofFolder.value !== String(s.folder_id)) return false;
    if (ofTag.value === "none" ? s.tags.length > 0 : ofTag.value && !s.tags.includes(ofTag.value.slice(1)))
      return false;
    const text = [s.title, s.feed_url, ...s.tags].join("\n").toLowerCase();
    return words.value
      .toLowerCase()
      .split(/\s+/)
      .every((word) => text.includes(word));
  }

  // Whether the timelines show the Shorts of YouTube, and the button that changes it.
  const shortsState = element("span");
  const shortsButton = button("", () => void act(put("/api/shorts", { shown: !listed.shorts }), hiddenNote));
  const shorts = element("div", "exchange");
  shorts.append(shortsState, shortsButton);
  // The hide rules, each with the button that removes it.
  const rules = element("ul", "rules");

  /** What the timelines hide: the Shorts of YouTube, and the hide rules with the field of a new one. */
  function hidden(): HTMLElement {
    const block = element("div", "hide-rules");
    const field = exactField(say("Words in a headline"));
    field.required = true;
    field.maxLength = 100;
    field.setAttribute("aria-label", say("Words of a new hide rule"));
    const form = element("form", "add");
    form.append(field, element("button", "main", say("Hide")));
    form.onsubmit = async (e) => {
      e.preventDefault();
      if (await act(post("/api/hide-rules", { words: field.value }), hiddenNote)) field.value = "";
    };
    const hint = element(
      "p",
      "hint",
      say("An entry whose headline has every word of a rule, in any form, stays out of the timelines."),
    );
    block.append(element("h2", "heading", say("Hidden entries")), shorts, hint, form, hiddenNote, rules);
    return block;
  }

  function drawRules(): void {
    rules.replaceChildren(
      ...listed.hide_rules.map((rule) => {
        const li = element("li", "named");
        const drop = button(say("Remove"), () => void act(remove(`/api/hide-rules/${rule.id}`), hiddenNote));
        drop.ariaLabel = say("Remove the rule {words}", { words: rule.words });
        li.append(element("span", "", rule.words), drop);
        return li;
      }),
    );
  }

  function exchange(): HTMLElement {
    const row = element("div", "exchange");
    const out = element("a", "", say("Export OPML"));
    out.href = "/api/opml";
    out.download = "rundschau.opml";
    const file = element("input");
    file.type = "file";
    file.accept = ".opml,.xml";
    file.hidden = true;
    const take = button(say("Import OPML"), () => file.click());
    file.onchange = async () => {
      const chosen = file.files?.[0];
      // The same file can be chosen again.
      file.value = "";
      if (chosen === undefined) return;
      take.disabled = true;
      try {
        told.textContent = report(await post<Imported>("/api/opml", chosen));
        await frame.reloadFolders();
      } catch (e) {
        told.textContent = failed(e);
      }
      take.disabled = false;
    };
    row.append(out, take, file);
    return row;
  }

  /** What tells the reader which of the feeds of a site to take. */
  function facts(f: Found): string {
    const facts = [ORIGIN[f.origin], KIND[f.kind]];
    if (f.per_week !== null)
      facts.push(
        f.per_week < 1 ? say("under 1 a week") : say("about {count} a week", { count: Math.round(f.per_week) }),
      );
    if (f.last_entry_at !== null) facts.push(say("last entry: {when}", { when: when(f.last_entry_at) }));
    return facts.join(" · ");
  }

  function foundItem(f: Found): HTMLLIElement {
    const li = element("li", "item");
    li.append(element("strong", "", f.title), element("span", "address", facts(f)));
    li.append(...f.headlines.map((headline) => element("span", "address latest", headline)));
    li.append(element("span", "address", f.feed_url));
    if (added.has(f.feed_url)) {
      li.append(element("span", "address", say("Added")));
      return li;
    }
    const add = button(
      say("Add"),
      async () => {
        add.disabled = true;
        const source = { feed_url: f.feed_url, folder_id: Number(into.value) };
        if (await act(post("/api/sources", source, FETCHING_WITHIN))) {
          added.add(f.feed_url);
          // With every feed of the site added, the reader is done with it.
          if (feeds.every((feed) => added.has(feed.feed_url))) {
            close();
            // The list below may be narrowed, and is long in any case.
            found.append(
              element(
                "p",
                "told",
                say("{source} added to {folder}", { source: f.title, folder: into.selectedOptions[0].text }),
              ),
            );
            return;
          }
        }
        drawFound();
      },
      "main",
    );
    li.append(add);
    return li;
  }

  function close(): void {
    feeds = [];
    address.value = "";
    drawFound();
  }

  function drawFound(): void {
    if (feeds.length === 0) {
      found.replaceChildren();
      return;
    }
    const items = element("ul");
    items.append(...feeds.map(foundItem));
    found.replaceChildren(items, button(say("Done"), close));
  }

  /** What the list tells of a source: where its feed is, and how the fetching goes. */
  function state(s: Source): HTMLElement[] {
    const lines = [element("span", "address", s.feed_url)];
    if (s.last_entry_at !== null)
      lines.push(element("span", "address", say("last entry: {when}", { when: when(s.last_entry_at) })));
    if (s.error !== null && s.failing_since !== null && Date.now() / 1000 - s.failing_since > FAILING_FOR) {
      lines.push(
        element(
          "span",
          "failing",
          say("failing since {when}: {error}", { when: when(s.failing_since), error: sayIfKnown(s.error) }),
        ),
      );
    }
    return lines;
  }

  /**
   * The tags of the reader, each a switch that gives the picked source the
   * tag or takes it away, and the field that gives it a new one.
   */
  function tagEditor(s: Source): HTMLElement {
    const give = (tag: string, carried: boolean) => act(put(`/api/sources/${s.id}/tags`, { tag, carried }), pickedNote);
    const switches = element("div", "switches");
    const isOn = (toggle: Element) => toggle.getAttribute("aria-pressed") === "true";
    const made = new Map<string, HTMLButtonElement>();
    const toggleOf = (tag: string) => {
      const toggle = made.get(tag) ?? button(tag, () => void give(tag, !isOn(toggle)));
      made.set(tag, toggle);
      return toggle;
    };

    const form = element("form", "row");
    const field = element("input");
    field.required = true;
    field.placeholder = say("New tag");
    field.setAttribute("aria-label", say("New tag of the source"));
    form.append(field, element("button", "", say("Add")));
    form.onsubmit = async (e) => {
      e.preventDefault();
      const typed = field.value;
      if ((await give(typed, true)) && field.value === typed) field.value = "";
    };

    tellTags = () => {
      const carried = stored(s).tags;
      const toggles = allTags().map(toggleOf);
      for (const toggle of toggles) toggle.setAttribute("aria-pressed", String(carried.includes(toggle.textContent)));
      // A switch comes with a new tag and goes with the last source that carries it.
      if (toggles.length === switches.children.length && toggles.every((t) => switches.contains(t))) return;
      const focused = switches.contains(document.activeElement) && (document.activeElement as HTMLElement);
      switches.replaceChildren(...toggles);
      if (focused) (focused.isConnected ? focused : field).focus();
    };
    tellTags();
    const block = element("div", "tags");
    block.append(switches, form);
    return block;
  }

  /** The source as the server has it now. */
  const stored = (s: Source) => listed.sources.find((other) => other.id === s.id) ?? s;

  function pickedItem(s: Source): HTMLElement[] {
    const buttons = element("div", "row");
    if (removing) {
      const yes = button(
        say("Remove"),
        async () => {
          removing = false;
          if (!(await act(remove(`/api/sources/${s.id}`), pickedNote))) drawList();
        },
        "away",
      );
      const no = button(
        say("Keep"),
        () => {
          removing = false;
          drawList();
        },
        "main",
      );
      buttons.append(no, yes);
      return [
        element("p", "", say("Remove {source}? Its unseen entries leave the timeline.", { source: s.title })),
        pickedNote,
        buttons,
      ];
    }

    const title = element("input", "title");
    title.value = s.title;
    title.required = true;
    title.setAttribute("aria-label", say("Title of the source"));
    // A change that fails leaves what the source had.
    title.onchange = async () => {
      if (!(await act(patch(`/api/sources/${s.id}`, { title: title.value }), pickedNote)))
        title.value = stored(s).title;
    };
    const move = element("select");
    fill(move, folderChoices(), String(s.folder_id));
    move.setAttribute("aria-label", say("Folder of the source"));
    move.onchange = async () => {
      const change = patch(`/api/sources/${s.id}`, { folder_id: Number(move.value) });
      if (!(await act(change, pickedNote))) move.value = String(stored(s).folder_id);
    };
    const drop = button(
      say("Remove"),
      () => {
        removing = true;
        drawList();
      },
      "away",
    );
    const done = button(
      say("Done"),
      () => {
        picked = null;
        drawList();
      },
      "main",
    );
    buttons.append(move, done, drop);
    return [title, ...state(s), tagEditor(s), pickedNote, buttons];
  }

  function item(s: Source): HTMLLIElement {
    const li = listRow(s.id);
    if (s.id === picked) {
      li.classList.add("picked");
      li.append(...pickedItem(s));
    } else {
      const pick = () => {
        picked = s.id;
        removing = false;
        pickedNote.textContent = "";
        drawList();
      };
      const name = element("a", "name", s.title);
      name.href = sourceAt(s.id);
      const edit = button(say("Edit"), pick);
      edit.ariaLabel = say("Edit {source}", { source: s.title });
      const head = element("div", "named");
      head.append(name, edit);
      li.append(head);
      if (s.tags.length > 0) li.append(element("span", "address", say("tags: {tags}", { tags: s.tags.join(", ") })));
      li.append(...state(s));
    }
    return li;
  }

  /** What stands around the list. */
  function drawFrame(): void {
    const { folders, fetched_at, backup_at } = listed;
    shortsState.textContent = listed.shorts ? say("YouTube Shorts are shown") : say("YouTube Shorts are hidden");
    shortsButton.textContent = listed.shorts ? say("Hide") : say("Show");
    drawRules();
    const at = (time: number | null) => (time === null ? say("not yet") : when(time));
    health.textContent = say("Last round of fetching: {fetched}. Last backup: {backup}.", {
      fetched: at(fetched_at),
      backup: at(backup_at),
    });
    // The folder chosen for a new source stays chosen while it is there.
    const kept = folders.find((f) => String(f.id) === into.value) ?? folders.find((f) => f.is_default)!;
    fill(into, folderChoices(), String(kept.id));
    fill(ofFolder, [["", say("All folders")], ...folderChoices()], before?.sifted?.folder);
    // A tag has a sign before it: its name may be that of another value.
    fill(
      ofTag,
      [["", say("All tags")], ["none", say("No tag")], ...allTags().map((tag): Choice => [`=${tag}`, tag])],
      before?.sifted?.tag,
    );
  }

  /** The box that keeps the folder out of the common timeline, or shows it there. */
  function inCommon(f: Folder): HTMLLabelElement {
    const box = element("input");
    box.type = "checkbox";
    box.checked = f.in_common;
    box.ariaLabel = say("Show {folder} in All", { folder: f.name });
    box.onchange = () => void act(put(`/api/folders/${f.id}/common`, { shown: box.checked }));
    const label = element("label", "common");
    label.append(box, say("In All"));
    return label;
  }

  function drawList(): void {
    const all = listed.sources.length;
    const shown = listed.sources.filter(sifted);
    left.textContent = shown.length < all ? say("{shown} of {all}", { shown: shown.length, all }) : String(all);
    // A folder without sources is told as long as nothing narrows the list.
    const folders = listed.folders.filter((f) => shown.length === all || shown.some((s) => s.folder_id === f.id));
    const sections = () =>
      folders.map((f) => {
        const section = element("section");
        const items = element("ul");
        items.append(...shown.filter((s) => s.folder_id === f.id).map(item));
        const head = headed(f.name, element("span", "", String(items.children.length)));
        head.append(inCommon(f));
        section.append(head, items);
        return section;
      });
    redraw(list, () => list.replaceChildren(...sections()));
  }

  /** Loads the list, at first and after every change. */
  async function load(): Promise<void> {
    const row = changedIn;
    changedIn = null;
    try {
      listed = await ask<Sources>("/api/sources", signal);
    } catch {
      // The reader has left before an answer came.
      return;
    }
    if (signal.aborted) return;
    // A picked source that is gone is picked no more.
    if (!listed.sources.some((s) => s.id === picked)) picked = null;
    drawFrame();
    if (picked !== null && picked === row) tellTags();
    else drawList();
    if (before) window.scrollTo(0, before.top ?? 0);
    before = null;
  }

  const page = element("div", "sources");
  page.append(element("h2", "heading", say("Add a source")), addForm(), note, found);
  words.value = before.sifted?.words ?? "";
  page.append(headed(say("Your sources"), left), siftForm(), list, hidden(), exchange(), told, health);
  main.replaceChildren(page);
  void load();
  return load;
}
