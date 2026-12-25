import { ask, onAnswer, onSignedOut } from "./api.js";
import { showJoin, showSignIn } from "./door.js";
import { language, say } from "./language.js";
import { startShell } from "./shell.js";

/** Puts the words of the skeleton of the page, in index.html, into the language of the interface. */
function translateSkeleton(): void {
  document.documentElement.lang = language;
  const label = (selector: string, phrase: string) =>
    document.querySelector(selector)!.setAttribute("aria-label", phrase);
  const text = (selector: string, phrase: string) => (document.querySelector(selector)!.textContent = phrase);
  label("#panel-button", say("Side panel"));
  label("#menu-button .bars", say("menu"));
  label("#folders-button", say("Folders and tags"));
  label("#menu .foot nav", say("Pages"));
  label("#bookmarks", say("Bookmarks"));
  text("#bookmarks span", say("Bookmarks"));
  text('#menu .foot a[href="/sources"] span', say("Sources"));
  text('#menu .foot a[href="/account"] span', say("Account"));
  text("#status", say("The server does not answer"));
  text(".build > span:first-child", say("Version"));
}

/** Shows the views of the reader on a device that is signed in, and the door on another. */
async function start(): Promise<void> {
  translateSkeleton();
  const status = document.getElementById("status")!;
  onAnswer((answers) => (status.hidden = answers));

  const invitation = location.pathname.match(/^\/join\/(\w+)$/);
  if (invitation) return showJoin(invitation[1]);
  try {
    await ask("/api/account");
  } catch {
    return showSignIn();
  }
  // A session that ends while the page is open leads to the sign-in.
  onSignedOut(() => location.reload());
  startShell();
}

void start();
