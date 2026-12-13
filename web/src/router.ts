/**
 * A view of the page. Each has an address of its own. A timeline is the
 * common one or that of a folder, and a tag in its query narrows it. The
 * query of the search holds the words that it seeks.
 */
export type Route =
  | { view: "timeline"; folder: number | null; tag: string | null }
  | { view: "search"; sought: string }
  | { view: "bookmarks" }
  | { view: "sources" }
  | { view: "account" };

/** The view at a path, with the query of the address. */
export function parse(path: string, query = ""): Route | null {
  const asked = new URLSearchParams(query);
  const tag = asked.get("tag") || null;
  if (path === "/") return { view: "timeline", folder: null, tag };
  if (path === "/search") return { view: "search", sought: asked.get("q") ?? "" };
  if (path === "/bookmarks") return { view: "bookmarks" };
  if (path === "/sources") return { view: "sources" };
  if (path === "/account") return { view: "account" };
  const folder = path.match(/^\/folder\/(\d+)$/);
  return folder ? { view: "timeline", folder: Number(folder[1]), tag } : null;
}

/** The address of a timeline. */
export function timelineAt(folder: number | null, tag: string | null): string {
  const path = folder === null ? "/" : `/folder/${folder}`;
  return tag === null ? path : `${path}?tag=${encodeURIComponent(tag)}`;
}

/** The query by which a call to the server names a timeline. */
export function queryOf(folder: number | null, tag: string | null): string {
  const query = new URLSearchParams();
  if (folder !== null) query.set("folder", String(folder));
  if (tag !== null) query.set("tag", tag);
  return query.toString();
}

/** The address of a search for the words. */
export function searchAt(sought: string): string {
  return sought ? `/search?q=${encodeURIComponent(sought)}` : "/search";
}

/**
 * Shows the view of the address, now and after every move inside the page.
 * Gives the way to put another address in the place of the current one.
 * `show` is told whether the reader has moved, or the page itself has.
 */
export function start(show: (route: Route | null, byReader: boolean) => void): (path: string) => void {
  // A view puts itself where the reader stopped.
  history.scrollRestoration = "manual";
  const here = (byReader = true) => show(parse(location.pathname, location.search), byReader);

  // A plain click on a link to a view changes the view, and the page is not loaded again.
  document.addEventListener("click", (e) => {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    const a = e.target instanceof Element ? e.target.closest("a") : null;
    if (!a || a.target || a.origin !== location.origin || parse(a.pathname) === null) return;
    e.preventDefault();
    const to = a.pathname + a.search;
    if (to !== location.pathname + location.search) history.pushState(null, "", to);
    here();
  });
  window.addEventListener("popstate", () => here());
  here();
  return (path) => {
    history.replaceState(null, "", path);
    here(false);
  };
}
