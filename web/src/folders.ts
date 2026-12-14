import { Folder, patch, post, put, remove } from "./api.js";
import { button as plainButton, element, groupName, outcome } from "./dom.js";
import { ALL, timelineAt } from "./router.js";
import { timelineLink } from "./unseen.js";

/** Where the focus goes when the button that was pressed is gone or can do no more. */
const NEXT: Record<string, string> = {
  Edit: "Done",
  Done: "Edit",
  Keep: "Remove",
  Remove: "Done",
  Up: "Down",
  Down: "Up",
};

export type FolderColumn = {
  /** Draws the folders as they are now. Their links keep the tag that narrows the timeline on the screen. */
  show(folders: Folder[], tag: string | null): void;
  /** Ends the changing of the folders, as "Done" does. The next `show` draws the column so. */
  endEditing(): void;
};

/**
 * The column of folders in the side panel. The reader opens a folder from it,
 * or changes the folders: their names, their order, and which of them there are.
 *
 * `changed` loads the folders again and ends in a call of `show`.
 */
export function startFolders(panel: HTMLElement, changed: () => Promise<void>): FolderColumn {
  let folders: Folder[] = [];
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
   * `undo`, and loads the folders again, which waits for the server.
   */
  async function act(change: Promise<unknown>, done = () => {}, undo = () => {}): Promise<void> {
    try {
      await change;
      note.textContent = "";
      done();
    } catch (e) {
      note.textContent = `Failed: ${(e as Error).message}`;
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

  function links(): HTMLElement[] {
    const edit = button("Edit", () => {
      editing = true;
      draw();
    });
    edit.setAttribute("aria-label", "Edit folders");
    const nav = element("nav");
    nav.setAttribute("aria-label", "Folders");
    nav.append(...folders.map((f) => link(f.id, f.name)));
    return [groupName("Folders", edit), nav];
  }

  /** The row of the picked folder: its name to change, and the ways to move and remove it. */
  function pickedRow(f: Folder, at: number): HTMLElement[] {
    if (removing) {
      const home = folders.find((other) => other.is_default)!.name;
      const yes = button(
        "Remove",
        () => {
          picked = null;
          removing = false;
          draw();
          void act(remove(`/api/folders/${f.id}`));
        },
        "away",
      );
      const no = button(
        "Keep",
        () => {
          removing = false;
          draw();
        },
        "main",
      );
      const buttons = element("div", "row");
      buttons.append(no, yes);
      return [element("p", "", `Remove ${f.name}? Its sources move to ${home}.`), buttons];
    }

    const name = element("input");
    name.value = f.name;
    name.required = true;
    name.setAttribute("aria-label", "Name of the folder");
    const stored = () => (name.value = folders.find((other) => other.id === f.id)?.name ?? "");
    name.onchange = () => void act(patch(`/api/folders/${f.id}`, { name: name.value }), undefined, stored);

    const move = (up: boolean) => void act(put(`/api/folders/${f.id}/place`, { up }));
    const up = button("Up", () => move(true));
    const down = button("Down", () => move(false));
    up.disabled = at === 0;
    down.disabled = at === folders.length - 1;
    const buttons = element("div", "row");
    buttons.append(up, down);
    if (!f.is_default) {
      buttons.append(
        button(
          "Remove",
          () => {
            removing = true;
            // A second press of the same key keeps the folder.
            pressed = "Keep";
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
    name.placeholder = "New folder";
    name.value = newName;
    name.oninput = () => (newName = name.value);
    form.append(name, element("button", "", "Add"));
    form.onsubmit = async (e) => {
      e.preventDefault();
      await act(post("/api/folders", { name: name.value }), () => (newName = ""));
      // The field is ready for the next folder.
      panel.querySelector<HTMLInputElement>("form input")?.focus();
    };

    const done = button(
      "Done",
      () => {
        endEditing();
        draw();
      },
      "main",
    );
    return [groupName("Folders", done), rows, form, note];
  }

  function draw(): void {
    const focused = document.activeElement;
    const kept = focused instanceof HTMLAnchorElement && panel.contains(focused) ? focused.pathname : null;
    const word =
      pressed || (focused instanceof HTMLButtonElement && panel.contains(focused) ? focused.textContent : "");
    const common = element("nav");
    common.setAttribute("aria-label", "All folders");
    common.append(link(null, "All"));
    panel.replaceChildren(common, ...(editing ? editor() : links()));
    const buttons = [...panel.querySelectorAll("button")].filter((b) => !b.disabled);
    const named = (text: string) => buttons.find((b) => b.textContent === text);
    (named(word) ?? named(NEXT[word]))?.focus();
    for (const a of panel.querySelectorAll("a")) {
      if (a.pathname === kept) a.focus();
    }
    pressed = "";
  }

  return {
    show(now, narrowedBy) {
      // While the reader changes the folders, the column is drawn only for
      // news about them, and the new name of the picked one is none: a press
      // or a word that is under way would be lost.
      const others = (of: Folder[]) => of.map((f) => (f.id === picked ? f.id : `${f.id} ${f.name}`)).join("\n");
      const same = editing && others(now) === others(folders);
      folders = now;
      tag = narrowedBy;
      if (!same) draw();
    },
    endEditing,
  };
}
