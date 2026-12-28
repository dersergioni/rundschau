import { element, groupName } from "./dom.js";
import { say } from "./language.js";
import { ALL, Route, tagOf, timelineAt, withTag } from "./router.js";
import { timelineLink } from "./unseen.js";

/** A tag that narrows the bookmarks. It has no number: the numbers tell what waits in the timelines. */
function bookmarksLink(tag: string): HTMLAnchorElement {
  const a = element("a");
  a.dataset.tag = tag;
  a.append(element("span", "view", tag));
  return a;
}

/**
 * Draws the tags under the folders. A tag narrows the bookmarks or the
 * timeline on the screen, or the common timeline from another view and from
 * the timeline of a source, and a second press on it takes it away. A link
 * that has the focus keeps it when the tags are drawn again.
 */
export function showTags(panel: HTMLElement, tags: string[], route: Route | null): void {
  const focused = document.activeElement;
  const kept = focused instanceof HTMLAnchorElement && panel.contains(focused) ? focused.dataset.tag : undefined;
  const { folder, source } = route?.view === "timeline" ? route : ALL;
  const current = tagOf(route);
  const inBookmarks = route?.view === "bookmarks";

  const nav = element("nav");
  nav.setAttribute("aria-label", say("Tags"));
  for (const tag of tags) {
    const a = inBookmarks ? bookmarksLink(tag) : timelineLink(tag, { tag });
    if (inBookmarks) a.href = withTag("/bookmarks", tag === current ? null : tag);
    else a.href = timelineAt(tag === current ? { folder, source, tag: null } : { ...ALL, folder, tag });
    if (tag === current) a.setAttribute("aria-current", "true");
    nav.append(a);
  }
  panel.replaceChildren(...(tags.length > 0 ? [groupName(say("Tags")), nav] : []));
  for (const a of nav.querySelectorAll("a")) if (a.dataset.tag === kept) a.focus();
}
