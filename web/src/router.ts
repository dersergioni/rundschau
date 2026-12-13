/**
 * A view of the page. Each has an address of its own. A timeline is the
 * common one or that of a folder. The query of its address has the tag that
 * narrows it, and the words that the reader seeks in it, none when empty.
 */
export type Route =
  | { view: "timeline"; folder: number | null; tag: string | null; sought: string }
  | { view: "bookmarks" }
  | { view: "sources" }
  | { view: "account" };

/** The view at a path, with the query of the address. */
export function parse(path: string, query = ""): Route | null {
  const asked = new URLSearchParams(query);
  const [tag, sought] = [asked.get("tag") || null, asked.get("q") ?? ""];
  if (path === "/") return { view: "timeline", folder: null, tag, sought };
  if (path === "/bookmarks") return { view: "bookmarks" };
  if (path === "/sources") return { view: "sources" };
  if (path === "/account") return { view: "account" };
  const folder = path.match(/^\/folder\/(\d+)$/);
  return folder ? { view: "timeline", folder: Number(folder[1]), tag, sought } : null;
}

/** The address of a timeline, and of a search in it. */
export function timelineAt(folder: number | null, tag: string | null, sought = ""): string {
  const path = folder === null ? "/" : `/folder/${folder}`;
  const query = [];
  if (tag !== null) query.push(`tag=${encodeURIComponent(tag)}`);
  if (sought) query.push(`q=${encodeURIComponent(sought)}`);
  return query.length > 0 ? `${path}?${query.join("&")}` : path;
}

/** The query by which a call to the server names a timeline. */
export function queryOf(folder: number | null, tag: string | null): string {
  const query = new URLSearchParams();
  if (folder !== null) query.set("folder", String(folder));
  if (tag !== null) query.set("tag", tag);
  return query.toString();
}

/** Where a link leads from the view on the screen. A search goes along from one timeline to another. */
export function follow(link: string, here: Route | null, to: Route): string {
  if (here?.view !== "timeline" || to.view !== "timeline") return link;
  return timelineAt(to.folder, to.tag, here.sought);
}

/** What the history keeps with a search that the reader has begun in the timeline before it. */
const SEARCH = "search";

/** The ways in which the page itself goes to another address. */
export type Ways = {
  /** Puts the address in the place of the current one. */
  replace(path: string): void;
  /** Goes on from a timeline to a search in it, so that the way back ends the search. */
  enterSearch(path: string): void;
  /** Puts other words in the address of the search on the screen, which stays there. */
  renameSearch(path: string): void;
  /** Goes back to the timeline at the address. */
  leaveSearch(path: string): void;
};

/**
 * Shows the view of the address, now and after every move inside the page.
 * `show` is told whether the reader has moved, or the page itself has.
 */
export function start(show: (route: Route | null, byReader: boolean) => void): Ways {
  // A view puts itself where the reader stopped.
  history.scrollRestoration = "manual";
  const here = (byReader = true) => show(parse(location.pathname, location.search), byReader);

  // A plain click on a link to a view changes the view, and the page is not loaded again.
  document.addEventListener("click", (e) => {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    const a = e.target instanceof Element ? e.target.closest("a") : null;
    if (!a || a.target || a.origin !== location.origin) return;
    const route = parse(a.pathname, a.search);
    if (route === null) return;
    e.preventDefault();
    const to = follow(a.pathname + a.search, parse(location.pathname, location.search), route);
    if (to !== location.pathname + location.search) history.pushState(null, "", to);
    here();
  });
  window.addEventListener("popstate", () => here());
  here();
  const replace = (path: string) => {
    history.replaceState(null, "", path);
    here(false);
  };
  return {
    replace,
    enterSearch(path) {
      history.pushState(SEARCH, "", path);
      here(false);
    },
    renameSearch: (path) => history.replaceState(history.state, "", path),
    leaveSearch(path) {
      if (history.state === SEARCH) history.back();
      else replace(path);
    },
  };
}
