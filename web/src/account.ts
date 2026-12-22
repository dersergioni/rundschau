import { Account, Device, Invitation, Person, ask, post, put, remove } from "./api.js";
import { button, element, failed, listRow, outcome, redraw } from "./dom.js";
import { field, form, newPassword } from "./door.js";
import { LANGUAGES, Language, choose, language, say, sayIfKnown } from "./language.js";
import type { Frame } from "./shell.js";
import { when } from "./time.js";

/** The name of a device as the server gives it, such as "Chrome on Mac", in the language of the interface. */
function deviceName(name: string): string {
  const [, browser, system] = name.match(/^(.+) on (.+)$/) ?? [];
  return browser ? say("{browser} on {system}", { browser: sayIfKnown(browser), system }) : sayIfKnown(name);
}

/** The languages of the interface, each by its own name. The choice holds for this device. */
function languageChoice(): HTMLSelectElement {
  const choice = element("select");
  choice.setAttribute("aria-label", say("Language"));
  for (const [code, name] of Object.entries(LANGUAGES)) {
    const option = element("option", "", name);
    option.value = code;
    option.lang = code;
    option.selected = code === language;
    choice.append(option);
  }
  choice.onchange = () => choose(choice.value as Language);
  return choice;
}

/**
 * Shows the account of the reader: the password, the devices that are signed
 * in and the language. The owner also sees the readers, invites a new one and
 * removes one.
 */
export function showAccount(frame: Frame): void {
  const { main, tools, signal } = frame;
  const devices = element("ul");
  const readers = element("ul");
  const link = element("div");
  const note = outcome("note");

  let account: Account | null = null;
  // The reader whom the owner is asked to confirm the removal of.
  let removing: number | null = null;
  // The link that the owner has just made, and whom it is for.
  let made: { link: string; name: string | null } | null = null;

  /** Waits for a change, shows why it failed if it did, and loads the account again. */
  async function act(change: Promise<unknown>): Promise<void> {
    try {
      await change;
      note.textContent = "";
    } catch (e) {
      note.textContent = failed(e);
    }
    await load();
  }

  /** Signs this device out and shows the sign-in. */
  async function leave(how: Promise<unknown>): Promise<void> {
    try {
      await how;
      location.reload();
    } catch (e) {
      note.textContent = failed(e);
    }
  }

  function passwordForm(): HTMLFormElement {
    const old = field("password", say("Current password"), "current-password");
    const { fields, chosen } = newPassword();
    const changed = outcome("told");
    const change = form([old, ...fields], say("Change the password"), async () => {
      changed.textContent = "";
      await put("/api/account/password", { old: old.value, new: chosen() });
      for (const input of [old, ...fields]) input.value = "";
      changed.textContent = say("The password is changed, and the other devices are signed out.");
      void load();
    });
    change.append(changed);
    return change;
  }

  function device(d: Device): HTMLLIElement {
    const li = listRow(d.id);
    const signOut = () => void (d.current ? leave(post("/api/sign-out")) : act(remove(`/api/devices/${d.id}`)));
    li.append(
      element(
        "p",
        "",
        d.current ? say("{device}, this device", { device: deviceName(d.device) }) : deviceName(d.device),
      ),
      element(
        "span",
        "address",
        say("signed in {when}, last used {used}", { when: when(d.created_at), used: when(d.used_at) }),
      ),
      button(say("Sign out"), signOut),
    );
    return li;
  }

  async function makeLink(invitation: Promise<Invitation>, name: string | null): Promise<void> {
    made = null;
    await act(invitation.then(({ token }) => (made = { link: `${location.origin}/join/${token}`, name })));
  }

  function reader(r: Person): HTMLLIElement {
    const li = listRow(r.id);
    const name = r.name ?? say("Invited, has not come yet");
    if (r.is_owner) {
      li.append(element("p", "", say("{name}, the owner", { name })));
      return li;
    }
    const buttons = element("div", "row");
    if (removing === r.id) {
      const yes = button(
        say("Remove"),
        () => {
          removing = null;
          void act(remove(`/api/readers/${r.id}`));
        },
        "away",
      );
      const no = button(
        say("Keep"),
        () => {
          removing = null;
          draw();
        },
        "main",
      );
      buttons.append(no, yes);
      const question =
        r.name === null
          ? say("Remove the invited reader? Their sources, folders and bookmarks go.")
          : say("Remove {name}? Their sources, folders and bookmarks go.", { name: r.name });
      li.append(element("p", "", question), buttons);
      return li;
    }
    const again = r.name === null ? say("New invitation") : say("Link for a new password");
    buttons.append(
      button(again, () => void makeLink(post<Invitation>(`/api/readers/${r.id}/invitation`), r.name)),
      button(
        say("Remove"),
        () => {
          removing = r.id;
          draw();
        },
        "away",
      ),
    );
    li.append(element("p", "", name), buttons);
    return li;
  }

  /** The link that was made, to copy and send. The server keeps no copy of it. */
  function madeLink(): HTMLElement[] {
    if (made === null) return [];
    const { link: address, name } = made;
    const shown = element("input");
    shown.readOnly = true;
    shown.value = address;
    shown.setAttribute("aria-label", say("Link"));
    shown.onfocus = () => shown.select();
    const row = element("div", "add");
    row.append(shown);
    // Without HTTPS a page may not write to the clipboard, and the reader copies the link from its field.
    if (navigator.clipboard) {
      const copy = () => {
        shown.select();
        void navigator.clipboard.writeText(address);
      };
      row.append(button(say("Copy"), copy));
    }
    const send =
      name === null
        ? say("Send this link to the new reader, to choose a name and a password. It holds once, for a week.")
        : say("Send this link to {name}, to choose a new password. It holds once, for a week.", { name });
    return [element("p", "", send), row];
  }

  function draw(): void {
    if (account === null) return;
    const { devices: signedIn, readers: invited, is_owner } = account;
    redraw(devices, () => devices.replaceChildren(...signedIn.map(device)));
    redraw(readers, () => readers.replaceChildren(...invited.map(reader)));
    link.replaceChildren(...madeLink());
    ofOwner.hidden = !is_owner;
  }

  /** Loads the account, at first and after every change. */
  async function load(): Promise<void> {
    try {
      account = await ask<Account>("/api/account", signal);
    } catch {
      // The reader has left before an answer came, or is signed out.
      return;
    }
    if (!signal.aborted) draw();
  }

  // What only the owner sees.
  const ofOwner = element("section");
  const invite = button(say("Invite a reader"), () => void makeLink(post<Invitation>("/api/readers"), null), "main");
  ofOwner.append(element("h2", "heading", say("Readers")), readers, invite, link);
  ofOwner.hidden = true;
  const everywhere = button(say("Sign out everywhere"), () => void leave(remove("/api/devices")), "away");
  const page = element("div", "account");
  page.append(
    note,
    element("h2", "heading", say("Password")),
    passwordForm(),
    element("h2", "heading", say("Devices")),
    devices,
    everywhere,
    element("h2", "heading", say("Language")),
    languageChoice(),
    ofOwner,
  );
  main.replaceChildren(page);
  tools.append(button(say("Sign out"), () => void leave(post("/api/sign-out"))));
  void load();
}
