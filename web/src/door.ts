import { Invited, Refused, ask, post } from "./api.js";
import { element, failed, outcome } from "./dom.js";
import { say } from "./language.js";

/**
 * What the page shows to a device that is not signed in, in place of the
 * views of a reader: the sign-in, or the page of an invitation.
 */
function door(title: string, ...content: HTMLElement[]): void {
  document.documentElement.dataset.door = "";
  document.title = `${title} - rundschau`;
  const page = element("div", "door");
  page.append(...content);
  document.getElementById("main")!.replaceChildren(page);
}

export function field(type: string, label: string, autocomplete: AutoFill): HTMLInputElement {
  const input = element("input");
  input.type = type;
  input.required = true;
  input.placeholder = label;
  input.setAttribute("aria-label", label);
  input.autocomplete = autocomplete;
  return input;
}

/**
 * A form that sends what the reader typed when its button is pressed, and
 * says under the button why that failed.
 */
export function form(fields: HTMLInputElement[], word: string, send: () => Promise<void>): HTMLFormElement {
  const form = element("form");
  const done = element("button", "main", word);
  const note = outcome("note");
  form.append(...fields, done, note);
  form.onsubmit = async (e) => {
    e.preventDefault();
    done.disabled = true;
    try {
      await send();
      note.textContent = "";
    } catch (e) {
      note.textContent = failed(e);
    }
    done.disabled = false;
  };
  return form;
}

/** The two fields of a new password, and the check that they hold the same. */
export function newPassword(): { fields: HTMLInputElement[]; chosen: () => string } {
  const password = field("password", say("New password"), "new-password");
  const again = field("password", say("The new password again"), "new-password");
  password.minLength = 8;
  const chosen = () => {
    if (password.value !== again.value) throw new Refused(say("the two passwords differ"));
    return password.value;
  };
  return { fields: [password, again], chosen };
}

export function showSignIn(): void {
  const name = field("text", say("Name"), "username");
  const password = field("password", say("Password"), "current-password");
  const signIn = form([name, password], say("Sign in"), async () => {
    await post("/api/sign-in", { name: name.value, password: password.value });
    location.reload();
  });
  const forgot = element(
    "p",
    "told",
    say("Forgot the password? The owner of this server gives you a link to choose a new one."),
  );
  door(say("Sign in"), element("h1", "", say("Sign in")), signIn, forgot);
  name.focus();
}

/** The page of an invitation: a new reader chooses a name and a password, and one who has a name a new password. */
export async function showJoin(token: string): Promise<void> {
  const invitation = `/api/invitations/${token}`;
  let invited: Invited;
  try {
    invited = await ask<Invited>(invitation);
  } catch {
    const lost = element("p", "", say("This invitation does not hold: it was used, or it is older than a week."));
    return door(say("Invitation"), element("h1", "", say("Invitation")), lost);
  }

  const name = field("text", say("Name"), "username");
  const { fields, chosen } = newPassword();
  const isNew = invited.name === null;
  if (!isNew) {
    name.value = invited.name!;
    name.readOnly = true;
  }
  const join = form([name, ...fields], isNew ? say("Join") : say("Set the password"), async () => {
    await post(invitation, { name: isNew ? name.value : undefined, password: chosen() });
    location.replace("/");
  });
  const word = isNew ? say("Choose a name and a password") : say("Choose a new password");
  door(say("Invitation"), element("h1", "", word), join);
  (isNew ? name : fields[0]).focus();
}
