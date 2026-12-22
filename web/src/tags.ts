import { element, groupName } from "./dom.js";
import { say } from "./language.js";
import { ALL, Route, timelineAt } from "./router.js";
import { timelineLink } from "./unseen.js";

/**
 * Draws the tags under the folders. A tag narrows the timeline on the
 * screen, or the common one from another view and from the timeline of a
 * source, and a second press on it takes it away. A link that has the focus keeps it when the tags are
 * drawn again.
 */
export function showTags(panel: HTMLElement, tags: string[], route: Route | null): void {
  const focused = document.activeElement;
  const kept = focused instanceof HTMLAnchorElement && panel.contains(focused) ? focused.dataset.tag : undefined;
  const { folder, source, tag: current } = route?.view === "timeline" ? route : ALL;

  const nav = element("nav");
  nav.setAttribute("aria-label", say("Tags"));
  for (const tag of tags) {
    const a = timelineLink(tag, { tag });
    a.href = timelineAt(tag === current ? { folder, source, tag: null } : { ...ALL, folder, tag });
    if (tag === current) a.setAttribute("aria-current", "true");
    nav.append(a);
  }
  panel.replaceChildren(...(tags.length > 0 ? [groupName(say("Tags")), nav] : []));
  for (const a of nav.querySelectorAll("a")) if (a.dataset.tag === kept) a.focus();
}
