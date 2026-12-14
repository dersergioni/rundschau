import { showAccount } from "./account.js";
import { Folder, Refused, ask, renewPage } from "./api.js";
import { showBookmarks } from "./bookmarks.js";
import { element } from "./dom.js";
import { startFolders } from "./folders.js";
import { FoundView, showFound } from "./found.js";
import { keepLooksOf, startLooks } from "./looks.js";
import { startPanel } from "./panel.js";
import { ALL, Route, start, timelineAt } from "./router.js";
import { startSearch } from "./search.js";
import { showSources } from "./sources.js";
import { showTags } from "./tags.js";
import { startTheme } from "./theme.js";
import { TimelineView, showTimeline } from "./timeline/view.js";
import { startUnseen } from "./unseen.js";

/** What the shell gives a view to live in. */
export type Frame = {
  main: HTMLElement;
  /** The place in the bar for the buttons of the view. */
  tools: HTMLElement;
  /** Aborted when the reader leaves the view. */
  signal: AbortSignal;
  /** The top edge of the reading area: the lower border of the bar. */
  edge(): number;
  /** Whether the reader looks at the view, and not at another page, the menu over it or the search field. */
  isWatched(): boolean;
  /** Loads the folders and the tags again after the view has changed them, and lets the view take the folders in. */
  reloadFolders(): Promise<void>;
  /** Counts the unseen entries anew after the view has marked some or given some back. */
  recount(): void;
};

const part = (id: string) => document.getElementById(id)!;

/** For a call that the server may refuse because what it asks for is gone. */
function nullWhenRefused(e: unknown): null {
  if (e instanceof Refused) return null;
  throw e;
}

/** Fills what stays on the page whatever the view, and shows the view of the address. */
export function startShell(): void {
  const [side, bar, tools, main] = ["side", "bar", "tools", "main"].map(part);
  const menuButton = part("menu-button");
  startTheme(part("theme") as HTMLButtonElement);

  let folders: Folder[] = [];
  let tags: string[] = [];
  // The title of the source whose timeline is on the screen, empty until the server has told it.
  let sourceTitle = "";
  // Aborted when the folders are asked for again.
  let asking = new AbortController();
  let route: Route | null = null;
  let view = new AbortController();
  // What the view does when the folders have changed.
  let foldersChanged: () => Promise<void> | void = () => {};
  // What is on the screen: a timeline, or what a search has found in it.
  let timeline: TimelineView | null = null;
  let found: FoundView | null = null;

  const isOpen = () => side.classList.contains("open");

  /**
   * On a narrow screen the folders lie over the page while the menu is open.
   * What is under them is out of reach then: it takes no press and no focus,
   * and it does not scroll.
   */
  function open(menuIsOpen: boolean): void {
    // The focus in a menu that closes goes back to its button.
    const closes = !menuIsOpen && isOpen();
    const back = closes && part("menu").contains(document.activeElement);
    side.classList.toggle("open", menuIsOpen);
    menuButton.setAttribute("aria-expanded", String(menuIsOpen));
    part("view").inert = menuIsOpen;
    if (back) menuButton.focus();
    if (closes) timeline?.watched();
  }
  menuButton.onclick = () => open(!isOpen());
  document.addEventListener("keydown", (e) => {
    if (e.key !== "Escape" || !isOpen()) return;
    open(false);
    menuButton.focus();
  });
  // A screen that becomes wide has no menu.
  matchMedia("(min-width: 730px)").addEventListener("change", () => open(false));
  startPanel(part("panel-button") as HTMLButtonElement);
  const looks = startLooks(part("looks"), () => (timeline ?? found)?.relook());
  // The words that the reader types stand in the address, so that a search is come back to.
  function seek(): void {
    if (route?.view !== "timeline") return;
    const sought = search.sought();
    const address = timelineAt(route, sought.words);
    if (!sought.words) return go.leaveSearch(address);
    if (!found) return go.enterSearch(address);
    route.sought = sought.words;
    go.renameSearch(address);
    found.seek(sought);
  }
  const search = startSearch(part("search") as HTMLFormElement, seek, () => timeline?.watched());
  const isWatched = () => !document.hidden && !isOpen() && !search.hasFocus();

  async function reloadFolders(): Promise<void> {
    await loadFolders();
    await foldersChanged();
  }

  const recount = startUnseen(
    side,
    () => (route?.view === "timeline" ? route : ALL),
    (left) => timeline?.counted(left),
  );
  const folderColumn = startFolders(part("folders"), reloadFolders);

  function draw(): void {
    folderColumn.show(folders, route?.view === "timeline" ? route.tag : null);
    showTags(part("tags"), tags, route);
    for (const a of side.querySelectorAll<HTMLAnchorElement>(".foot a")) {
      if (a.pathname === location.pathname) a.setAttribute("aria-current", "page");
      else a.removeAttribute("aria-current");
    }

    let name = "";
    if (route?.view === "timeline") {
      const shown = route;
      if (shown.source !== null) name = sourceTitle;
      else name = shown.folder === null ? "All" : (folders.find((f) => f.id === shown.folder)?.name ?? "");
      if (name && shown.tag !== null) name += ` · ${shown.tag}`;
    } else if (route) name = { sources: "Sources", bookmarks: "Bookmarks", account: "Account" }[route.view];
    part("title").textContent = name;
    part("here").textContent = name;
    if (route?.view === "timeline") {
      const common = timelineAt(route) === timelineAt(ALL);
      document.title = !common && name ? name : "rundschau";
    } else document.title = route ? `${name} - rundschau` : "rundschau";
  }

  async function loadFolders(): Promise<void> {
    recount();
    asking.abort();
    asking = new AbortController();
    const { signal } = asking;
    const source = route?.view === "timeline" ? route.source : null;
    // Null for a source that is gone.
    let titled: { title: string } | null = null;
    try {
      [folders, tags, titled] = await Promise.all([
        ask<Folder[]>("/api/folders", signal),
        ask<string[]>("/api/tags", signal),
        source === null ? null : ask<{ title: string }>(`/api/sources/${source}`, signal).catch(nullWhenRefused),
      ]);
    } catch {
      // A later call asks on.
      return;
    }
    keepLooksOf(folders.map((f) => f.id));
    sourceTitle = titled?.title ?? "";
    draw();
    // A folder or a source that is gone gives its place to the common
    // timeline, and a tag that no source carries any more stops narrowing.
    if (route?.view !== "timeline" || folders.length === 0) return;
    const shown = route;
    const there = {
      folder: folders.some((f) => f.id === shown.folder) ? shown.folder : null,
      tag: shown.tag !== null && tags.includes(shown.tag) ? shown.tag : null,
      source: titled && shown.source,
    };
    if (timelineAt(there) !== timelineAt(shown)) go.replace(timelineAt(there, shown.sought));
  }

  /** Shows the view. The side panel closes when the reader has gone there, and stays when the page has. */
  function show(to: Route | null, byReader: boolean): void {
    view.abort();
    view = new AbortController();
    route = to;
    foldersChanged = () => {};
    timeline = found = null;
    sourceTitle = "";
    if (byReader) open(false);
    main.replaceChildren();
    tools.replaceChildren();
    window.scrollTo(0, 0);
    draw();
    const shown = to?.view === "timeline" ? to : null;
    looks.show(shown);
    search.show(shown && shown.sought);

    const edge = () => bar.getBoundingClientRect().bottom;
    const frame: Frame = { main, tools, signal: view.signal, edge, isWatched, reloadFolders, recount };
    if (to === null) main.append(element("p", "end", "No such page"));
    else if (to.view === "sources") foldersChanged = showSources(frame);
    else if (to.view === "bookmarks") showBookmarks(frame);
    else if (to.view === "account") showAccount(frame);
    else if (to.sought) {
      found = showFound(to, frame);
      found.seek(search.sought());
    } else timeline = showTimeline(to, frame);
  }

  // A page that the server has replaced is loaded again when the reader
  // comes back to it or goes to another view. Another device may have
  // changed the folders meanwhile.
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden && !renewPage()) void loadFolders();
  });

  const go = start((to, byReader) => {
    if (renewPage()) return;
    // The reader who goes to another view is done with changing the folders.
    if (byReader) folderColumn.endEditing();
    show(to, byReader);
    void loadFolders();
  });
}
