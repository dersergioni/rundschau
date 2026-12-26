import { Folder, Panel, patch, post, put, remove } from "./api.js";
import { button as plainButton, closesField, element, groupName, outcome, tellFailure } from "./dom.js";
import { say } from "./language.js";
import { sourcesIn } from "./names.js";
import { ALL, sourceAt, timelineAt } from "./router.js";
import { timelineLink } from "./unseen.js";

// The common timeline in the narrow side panel: its entries one under another.
const ALL_SIGN = `<svg class="sign" viewBox="0 0 18 18" aria-hidden="true"><path d="M3 4.5h12M3 9h12M3 13.5h12" /></svg>`;
const UNFOLD = `<svg viewBox="0 0 14 14" aria-hidden="true"><path d="M1 2.5 5.5 7 1 11.5" /></svg>`;

/** The ids of the folders that show their sources. The browser keeps them, so each device has its own. */
function unfolded(): number[] {
  try {
    const kept = JSON.parse(localStorage.getItem("unfolded") ?? "[]");
    if (Array.isArray(kept)) return kept;
  } catch {
    // What is kept is not what this page has written.
  }
  return [];
}

const keepUnfolded = (ids: number[]) => localStorage.setItem("unfolded", JSON.stringify(ids));

/** Where the focus goes when the button that was pressed is gone or can do no more, by the words of the buttons. */
const NEXT: Record<string, string> = {
  [say("Edit")]: say("Done"),
  [say("Done")]: say("Edit"),
  [say("Keep")]: say("Remove"),
  [say("Remove")]: say("Done"),
  [say("Up")]: say("Down"),
  [say("Down")]: say("Up"),
};

export type FolderColumn = {
  /** Draws the folders as they are now. Their links keep the tag that narrows the timeline on the screen. */
  show(folders: Folder[], sources: Panel["sources"], tag: string | null): void;
  /** Ends the changing of the folders, as "Done" does. The next `show` draws the column so. */
  endEditing(): void;
};

/**
 * The column of folders in the side panel. The reader opens a folder from it,
 * or one of its sources when the folder is unfolded, or changes the folders:
 * their names, their order, and which of them there are.
 *
 * `changed` loads the folders again and ends in a call of `show`.
 */
export function startFolders(panel: HTMLElement, changed: () => Promise<void>): FolderColumn {
  let folders: Folder[] = [];
  let sources: Panel["sources"] = [];
  let tag: string | null = null;
  let editing = false;
  // The folder that shows its name as a field, with the buttons that move and remove it.
  let picked: number | null = null;
  // Whether the reader is asked to confirm that the picked folder goes.
  let removing = false;
  // Why the last change failed.
  const note = outcome("note");
  // What the reader has typed as the name of a new folder, kept until it is added.
  let newName = "";
  // The button that the reader pressed keeps the focus when the folders are drawn again, and so does a link that has it.
  let pressed = "";

  /**
   * Waits for a change, calls `done` or says at once why it failed and calls
   * `undo`, and loads the folders again, which waits for the server. The
   * reader who is done with the folders meanwhile sees the failure too: they
   * open for a change again.
   */
  async function act(change: Promise<unknown>, done = () => {}, undo = () => {}): Promise<void> {
    try {
      await change;
      note.textContent = "";
      done();
    } catch (e) {
      if (!editing) {
        editing = true;
        draw();
      }
      tellFailure(note, e);
      undo();
    }
    await changed();
  }

  function button(text: string, press: () => void, kind = ""): HTMLButtonElement {
    const remembered = () => {
      pressed = text;
      press();
    };
    return plainButton(text, remembered, kind);
  }

  /** A link to the timeline of a folder, or to the common one. */
  function link(folder: number | null, name: string): HTMLAnchorElement {
    const a = timelineLink(name, { folder: String(folder ?? "") });
    a.href = timelineAt({ ...ALL, folder, tag });
    if (a.pathname === location.pathname) a.setAttribute("aria-current", "page");
    return a;
  }

  /** The link to a folder, and under it the links to its sources while it is unfolded: those that the tag leaves. */
  function branch(f: Folder): HTMLElement[] {
    const row = element("div", "folder");
    row.append(link(f.id, f.name));
    const own = sourcesIn({ ...ALL, folder: f.id, tag }, sources);
    if (own.length === 0) return [row];

    const leaves = element("div", "leaves");
    const unfold = element("button", "unfold");
    unfold.type = "button";
    unfold.innerHTML = UNFOLD;
    unfold.ariaLabel = say("Sources of {folder}", { folder: f.name });
    const show = (open: boolean) => {
      unfold.ariaExpanded = String(open);
      leaves.replaceChildren(...(open ? own.map(leaf) : []));
    };
    unfold.onclick = () => {
      const open = unfold.ariaExpanded !== "true";
      keepUnfolded(open ? [...unfolded(), f.id] : unfolded().filter((id) => id !== f.id));
      show(open);
    };
    show(unfolded().includes(f.id));
    row.prepend(unfold);
    return [row, leaves];
  }

  /** The link to a source takes one line, and a name that is cut there is told in full under the pointer. */
  function leaf(s: Panel["sources"][number]): HTMLAnchorElement {
    const a = timelineLink(s.title, { source: String(s.id) });
    a.href = sourceAt(s.id, tag);
    a.title = s.title;
    if (a.pathname === location.pathname) a.setAttribute("aria-current", "page");
    return a;
  }

  function links(): HTMLElement[] {
    const edit = button(say("Edit"), () => {
      editing = true;
      draw();
    });
    edit.setAttribute("aria-label", say("Edit folders"));
    const nav = element("nav");
    nav.setAttribute("aria-label", say("Feeds"));
    nav.append(...folders.flatMap(branch));
    return [groupName(say("Feeds"), edit), nav];
  }

  /** The row of the picked folder: its name to change, and the ways to move and remove it. */
  function pickedRow(f: Folder, at: number): HTMLElement[] {
    if (removing) {
      const home = folders.find((other) => other.is_default)!.name;
      const yes = button(
        say("Remove"),
        () => {
          picked = null;
          removing = false;
          draw();
          void act(remove(`/api/folders/${f.id}`));
        },
        "away",
      );
      const no = button(
        say("Keep"),
        () => {
          removing = false;
          draw();
        },
        "main",
      );
      const buttons = element("div", "row");
      buttons.append(no, yes);
      return [element("p", "", say("Remove {folder}? Its sources move to {home}.", { folder: f.name, home })), buttons];
    }

    const name = element("input");
    name.value = f.name;
    name.required = true;
    name.setAttribute("aria-label", say("Name of the folder"));
    const stored = () => (name.value = folders.find((other) => other.id === f.id)?.name ?? "");
    name.onchange = () => void act(patch(`/api/folders/${f.id}`, { name: name.value }), undefined, stored);

    const move = (up: boolean) => void act(put(`/api/folders/${f.id}/place`, { up }));
    const up = button(say("Up"), () => move(true));
    const down = button(say("Down"), () => move(false));
    up.disabled = at === 0;
    down.disabled = at === folders.length - 1;
    const buttons = element("div", "row");
    buttons.append(up, down);
    if (!f.is_default) {
      buttons.append(
        button(
          say("Remove"),
          () => {
            removing = true;
            // A second press of the same key keeps the folder.
            pressed = say("Keep");
            draw();
          },
          "away",
        ),
      );
    }
    return [name, buttons];
  }

  function endEditing(): void {
    editing = false;
    picked = null;
    removing = false;
    note.textContent = "";
    newName = "";
  }

  function editor(): HTMLElement[] {
    const rows = element("ul", "edit");
    folders.forEach((f, at) => {
      const row = element("li");
      if (f.id === picked) row.append(...pickedRow(f, at));
      else {
        const pick = () => {
          picked = f.id;
          removing = false;
          draw();
          panel.querySelector<HTMLInputElement>(".edit input")?.focus();
        };
        row.append(button(f.name, pick, "pick"));
      }
      rows.append(row);
    });

    const form = element("form", "row");
    const name = element("input");
    name.required = true;
    name.placeholder = say("New folder");
    name.value = newName;
    name.oninput = () => (newName = name.value);
    form.append(name, element("button", "", say("Add")));
    form.onsubmit = async (e) => {
      e.preventDefault();
      await act(post("/api/folders", { name: name.value }), () => (newName = ""));
      // The field is ready for the next folder.
      panel.querySelector<HTMLInputElement>("form input")?.focus();
    };

    const done = button(
      say("Done"),
      () => {
        endEditing();
        draw();
      },
      "main",
    );
    closesField(done);
    return [groupName(say("Feeds"), done), rows, form, note];
  }

  function draw(): void {
    const focused = document.activeElement;
    const kept = focused instanceof HTMLAnchorElement && panel.contains(focused) ? focused.pathname : null;
    // A button with a sign has no word, and is known by its label.
    const wordOf = (b: HTMLButtonElement) => b.textContent || b.ariaLabel;
    const word = pressed || (focused instanceof HTMLButtonElement && panel.contains(focused) ? wordOf(focused)! : "");
    // The common timeline is the first of the feeds, under their heading and over the folders.
    const common = element("nav", "common");
    common.setAttribute("aria-label", say("All folders"));
    const all = link(null, say("All"));
    all.insertAdjacentHTML("afterbegin", ALL_SIGN);
    common.append(all);
    const [heading, ...rest] = editing ? editor() : links();
    panel.replaceChildren(heading, common, ...rest);
    const buttons = [...panel.querySelectorAll("button")].filter((b) => !b.disabled);
    const named = (text: string) => buttons.find((b) => wordOf(b) === text);
    (named(word) ?? named(NEXT[word]))?.focus();
    for (const a of panel.querySelectorAll("a")) {
      if (a.pathname === kept) a.focus();
    }
    pressed = "";
  }

  return {
    show(now, theirs, narrowedBy) {
      // While the reader changes the folders, the column is drawn only for
      // news about them, and the new name of the picked one is none: a press
      // or a word that is under way would be lost.
      const others = (of: Folder[]) => of.map((f) => (f.id === picked ? f.id : `${f.id} ${f.name}`)).join("\n");
      const same = editing && others(now) === others(folders);
      folders = now;
      sources = theirs;
      tag = narrowedBy;
      // A new folder with the id of one that is gone starts folded.
      const there = unfolded().filter((id) => now.some((f) => f.id === id));
      if (now.length > 0 && there.length < unfolded().length) keepUnfolded(there);
      if (!same) draw();
    },
    endEditing,
  };
}
