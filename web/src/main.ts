import { ask, onAnswer, onSignedOut } from "./api.js";
import { showJoin, showSignIn } from "./door.js";
import { startShell } from "./shell.js";

/** Shows the views of the reader on a device that is signed in, and the door on another. */
async function start(): Promise<void> {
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
