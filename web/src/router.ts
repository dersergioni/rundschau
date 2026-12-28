/**
 * What a timeline holds: all sources or those of a folder, narrowed to a tag
 * when one is given, or one source alone. The tag of a source narrows nothing
 * there, and stays for the folders that the reader goes on to.
 */
export type Scope = { folder: number | null; tag: string | null; source: number | null };

/** The scope of the common timeline. */
export const ALL: Scope = { folder: null, tag: null, source: null };

/**
 * A view of the page. Each has an address of its own. The query of the
 * address of a timeline or of the bookmarks has the tag that narrows them,
 * and that of a timeline the words that the reader seeks in it, none when
 * empty.
 */
export type Route =
  | ({ view: "timeline"; sought: string } & Scope)
  | { view: "bookmarks"; tag: string | null }
  | { view: "sources" }
  | { view: "hidden" }
  | { view: "account" };

/** The view at a path, with the query of the address. */
export function parse(path: string, query = ""): Route | null {
  const asked = new URLSearchParams(query);
  const [tag, sought] = [asked.get("tag") || null, asked.get("q") ?? ""];
  if (path === "/") return { view: "timeline", ...ALL, tag, sought };
  if (path === "/bookmarks") return { view: "bookmarks", tag };
  if (path === "/sources") return { view: "sources" };
  if (path === "/sources/hidden") return { view: "hidden" };
  if (path === "/account") return { view: "account" };
  const [, kind, id] = path.match(/^\/(folder|source)\/(\d+)$/) ?? [];
  if (kind === "folder") return { view: "timeline", ...ALL, folder: Number(id), tag, sought };
  if (kind === "source") return { view: "timeline", ...ALL, source: Number(id), tag, sought };
  return null;
}

/** The address of a timeline, and of a search in it. */
export function timelineAt({ folder, tag, source }: Scope, sought = ""): string {
  const path = source !== null ? `/source/${source}` : folder !== null ? `/folder/${folder}` : "/";
  const query = [];
  if (tag !== null) query.push(`tag=${encodeURIComponent(tag)}`);
  if (sought) query.push(`q=${encodeURIComponent(sought)}`);
  return query.length > 0 ? `${path}?${query.join("&")}` : path;
}

/** The tag that narrows the view, if one does. */
export const tagOf = (route: Route | null) => (route !== null && "tag" in route ? route.tag : null);

/** The address of the bookmarks, or of a call about them, with the tag that narrows them. */
export const withTag = (path: string, tag: string | null) =>
  tag === null ? path : `${path}?tag=${encodeURIComponent(tag)}`;

/** The address of the timeline of a source, which keeps the tag that narrows the timeline before it. */
export const sourceAt = (source: number, tag: string | null = null) => timelineAt({ ...ALL, source, tag });

/** The query by which a call to the server names a timeline. */
export function queryOf({ folder, tag, source }: Scope): string {
  const query = new URLSearchParams();
  if (folder !== null) query.set("folder", String(folder));
  if (tag !== null) query.set("tag", tag);
  if (source !== null) query.set("source", String(source));
  return query.toString();
}

/**
 * Where a link leads from the view on the screen. A search goes along from
 * one timeline to another. The name of a source opens all that it has.
 */
export function follow(link: string, here: Route | null, to: Route): string {
  if (here?.view !== "timeline" || to.view !== "timeline" || to.source !== null) return link;
  return timelineAt(to, here.sought);
}

/** What the history keeps with the address of a view, for the reader who comes back to it. */
type Kept = {
  /** The view is a search that the reader has begun in the timeline before it. */
  search?: true;
  /** How far the page was scrolled. */
  top?: number;
  /** What the list of the sources was narrowed to. */
  sifted?: { words: string; folder: string; tag: string };
};

export const kept = (): Kept => history.state ?? {};

export const keep = (more: Kept) => history.replaceState({ ...kept(), ...more }, "");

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
    if (to !== location.pathname + location.search) {
      keep({ top: window.scrollY });
      history.pushState(null, "", to);
    }
    // The view that is on the screen already opens as if for the first time.
    else history.replaceState({ search: kept().search }, "");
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
      history.pushState({ search: true }, "", path);
      here(false);
    },
    renameSearch: (path) => history.replaceState(history.state, "", path),
    leaveSearch(path) {
      if (kept().search) history.back();
      else replace(path);
    },
  };
}
