import { Sources, ask, post, put, remove } from "./api.js";
import { button, element, exactField, failed, outcome } from "./dom.js";
import { say } from "./language.js";
import type { Frame } from "./shell.js";
import { sourcesTabs } from "./sources.js";

/**
 * Shows what the timelines hide, beside the list of the sources: the Shorts
 * of YouTube, which a box lets in, and the hide rules, each of which keeps
 * out the entries whose headlines have its words. A field makes a new rule.
 */
export function showHidden(frame: Frame): void {
  const { main, signal } = frame;
  // Why a change failed.
  const note = outcome("note");
  const shorts = element("input");
  shorts.type = "checkbox";
  shorts.ariaLabel = say("Show YouTube Shorts in the timelines");
  shorts.onchange = () => void act(put("/api/shorts", { shown: shorts.checked }));
  const shortsLabel = element("label", "check");
  shortsLabel.append(shorts, say("Show in the timelines"));
  const rules = element("ul", "rules");

  /** Waits for a change, tells why it failed if it did, and shows what is hidden then. */
  async function act(change: Promise<unknown>): Promise<boolean> {
    let succeeded = true;
    try {
      await change;
      note.textContent = "";
    } catch (e) {
      note.textContent = failed(e);
      succeeded = false;
    }
    frame.recount();
    await load();
    return succeeded;
  }

  function ruleForm(): HTMLFormElement {
    const field = exactField(say("Words in a headline"));
    field.required = true;
    field.maxLength = 100;
    field.setAttribute("aria-label", say("Words of a new hide rule"));
    const form = element("form", "add");
    form.append(field, element("button", "main", say("Hide")));
    form.onsubmit = async (e) => {
      e.preventDefault();
      if (await act(post("/api/hide-rules", { words: field.value }))) field.value = "";
    };
    return form;
  }

  async function load(): Promise<void> {
    let listed: Sources;
    try {
      listed = await ask<Sources>("/api/sources", signal);
    } catch {
      // The reader has left before an answer came.
      return;
    }
    if (signal.aborted) return;
    shorts.checked = listed.shorts;
    rules.replaceChildren(
      ...listed.hide_rules.map((rule) => {
        const li = element("li", "named");
        const drop = button(say("Remove"), () => void act(remove(`/api/hide-rules/${rule.id}`)));
        drop.ariaLabel = say("Remove the rule {words}", { words: rule.words });
        li.append(element("span", "", rule.words), drop);
        return li;
      }),
    );
  }

  const hint = say("An entry whose headline has every word of a rule, in any form, stays out of the timelines.");
  const page = element("div", "sources");
  page.append(
    sourcesTabs("hidden"),
    element("h2", "heading", "YouTube Shorts"),
    shortsLabel,
    element("h2", "heading", say("Words in headlines")),
    element("p", "hint", hint),
    ruleForm(),
    note,
    rules,
  );
  main.replaceChildren(page);
  void load();
}
