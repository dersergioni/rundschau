import { showAccount } from "./account.js";
import { Panel, ask, renewPage } from "./api.js";
import { BookmarksView, showBookmarks } from "./bookmarks.js";
import { element } from "./dom.js";
import { startFlags } from "./flags.js";
import { startFolders } from "./folders.js";
import { FoundView, showFound } from "./found.js";
import { showHidden } from "./hidden.js";
import { startKeys } from "./keys.js";
import { say } from "./language.js";
import { keepLooksOf, startLooks } from "./looks.js";
import { startPanel } from "./panel.js";
import { ALL, Route, start, tagOf, timelineAt, withTag } from "./router.js";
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
  /** The top edge of the reading area: the lower border of the bar, or of the head where the bar is at the lower edge. */
  edge(): number;
  /** The lower edge of the reading area: the upper border of the bar where it is at the lower edge, or else the end of the screen. */
  bottom(): number;
  /** Whether the reader looks at the view, and not at another page, the menu over it or the search field. */
  isWatched(): boolean;
  /** Loads the folders and the tags again after the view has changed them, and lets the view take the folders in. */
  reloadFolders(): Promise<void>;
  /** The sources of the reader, once the server has told them. */
  sources(): Promise<Panel["sources"]>;
  /** Counts the unseen entries anew after the view has marked some or given some back. */
  recount(): void;
};

const part = (id: string) => document.getElementById(id)!;

/** Fills what stays on the page whatever the view, and shows the view of the address. */
export function startShell(): void {
  const [side, bar, tools, main] = ["side", "bar", "tools", "main"].map(part);
  const menuButton = part("menu-button");
  const foldersButton = part("folders-button");
  // The page ends above the bar at the lower edge of a narrow screen, however many lines the bar takes.
  new ResizeObserver(() => document.documentElement.style.setProperty("--bar", `${bar.offsetHeight}px`)).observe(bar);
  startTheme(part("theme") as HTMLButtonElement);
  startFlags(part("language") as HTMLButtonElement, part("languages"));

  let { folders, sources, tags }: Panel = { folders: [], sources: [], tags: [] };
  // Settled when the server has told them for the first time.
  let tell = () => {};
  const told = new Promise<void>((done) => (tell = done));
  // Aborted when the folders are asked for again.
  let asking = new AbortController();
  let route: Route | null = null;
  let view = new AbortController();
  // What the view does when the folders have changed.
  let foldersChanged: () => Promise<void> | void = () => {};
  // The list on the screen: a timeline, what a search has found in it, or the bookmarks.
  let timeline: TimelineView | null = null;
  let found: FoundView | null = null;
  let bookmarks: BookmarksView | null = null;

  const isOpen = () => side.classList.contains("open");
  const wide = matchMedia("(min-width: 730px)");
  // The button that opens the panel on this screen.
  const opener = () => (wide.matches ? foldersButton : menuButton);

  /**
   * The folders lie over the page while the panel is open: the menu of a
   * narrow screen, and what the narrow panel of a wide screen leaves out.
   * What is under them is out of reach then: it takes no press and no focus,
   * and it does not scroll.
   */
  function open(menuIsOpen: boolean): void {
    // The focus in a panel that closes goes back to its button.
    const closes = !menuIsOpen && isOpen();
    const back = closes && part("menu").contains(document.activeElement);
    side.classList.toggle("open", menuIsOpen);
    for (const b of [menuButton, foldersButton]) b.setAttribute("aria-expanded", String(menuIsOpen));
    part("view").inert = menuIsOpen;
    if (back) opener().focus();
    if (closes) timeline?.watched();
  }
  menuButton.onclick = () => open(!isOpen());
  // This button goes when the panel opens, and its focus goes on to the folders.
  foldersButton.onclick = () => {
    open(true);
    part("folders").querySelector("a")?.focus();
  };
  document.addEventListener("keydown", (e) => {
    if (e.key !== "Escape" || !isOpen()) return;
    open(false);
    opener().focus();
  });
  // A press beside the panel over the page of a wide screen closes it.
  document.addEventListener("pointerdown", (e) => {
    if (isOpen() && wide.matches && !part("menu").contains(e.target as Node)) open(false);
  });
  // The menu of a narrow screen and the open panel of a wide one are not the same.
  wide.addEventListener("change", () => open(false));
  const head = side.querySelector(".top")!;
  const edge = () => (wide.matches ? bar : head).getBoundingClientRect().bottom;
  const bottom = () => (wide.matches ? window.innerHeight : bar.getBoundingClientRect().top);
  // Firefox leaves where it is a control that the bar half covers when the keyboard brings the focus to it.
  main.addEventListener("focusin", ({ target }) => {
    const el = target as Element;
    const box = el.getBoundingClientRect();
    if (el.matches(":focus-visible") && (box.top < edge() || box.bottom > bottom()))
      el.scrollIntoView({ block: "nearest" });
  });
  startKeys(main, edge, bottom, isOpen);
  startPanel(part("panel-button") as HTMLButtonElement);
  const looks = startLooks(part("looks"), () => (timeline ?? found ?? bookmarks)?.relook());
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
    document.body,
    () => (route?.view === "timeline" ? route : { ...ALL, tag: tagOf(route) }),
    (left) => timeline?.counted(left),
  );
  const folderColumn = startFolders(part("folders"), reloadFolders);

  function draw(): void {
    const tag = tagOf(route);
    folderColumn.show(folders, sources, tag);
    showTags(part("tags"), tags, route);
    side.querySelector<HTMLAnchorElement>("#bookmarks a")!.href = withTag("/bookmarks", tag);
    // What the timelines hide is a page of the sources.
    const at = route?.view === "hidden" ? "/sources" : location.pathname;
    for (const a of side.querySelectorAll<HTMLAnchorElement>("#bookmarks a, .foot a")) {
      if (a.pathname === at) a.setAttribute("aria-current", "page");
      else a.removeAttribute("aria-current");
    }

    let name = "";
    if (route?.view === "timeline") {
      const shown = route;
      if (shown.source !== null) name = sources.find((s) => s.id === shown.source)?.title ?? "";
      else name = shown.folder === null ? say("All") : (folders.find((f) => f.id === shown.folder)?.name ?? "");
    } else if (route)
      name = { sources: say("Sources"), hidden: say("Sources"), bookmarks: say("Bookmarks"), account: say("Account") }[
        route.view
      ];
    // A source shows all that it has, whatever the tag.
    if (name && tag !== null && !(route?.view === "timeline" && route.source !== null)) name += ` · ${tag}`;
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
    try {
      ({ folders, sources, tags } = await ask<Panel>("/api/panel", signal));
    } catch {
      // A later call asks on.
      return;
    }
    tell();
    keepLooksOf(folders.map((f) => f.id));
    draw();
    // A folder or a source that is gone gives its place to the common
    // timeline, and a tag that no source carries any more, or that the source
    // on the screen does not, stops narrowing.
    if (folders.length === 0) return;
    if (route?.view === "bookmarks" && route.tag !== null && !tags.includes(route.tag)) go.replace("/bookmarks");
    if (route?.view !== "timeline") return;
    const shown = route;
    const source = sources.find((s) => s.id === shown.source);
    const there = {
      folder: folders.some((f) => f.id === shown.folder) ? shown.folder : null,
      tag: shown.tag !== null && (source?.tags ?? tags).includes(shown.tag) ? shown.tag : null,
      source: source?.id ?? null,
    };
    if (timelineAt(there) !== timelineAt(shown)) go.replace(timelineAt(there, shown.sought));
  }

  /** Shows the view. The side panel closes when the reader has gone there, and stays when the page has. */
  function show(to: Route | null, byReader: boolean): void {
    view.abort();
    view = new AbortController();
    route = to;
    foldersChanged = () => {};
    timeline = found = bookmarks = null;
    if (byReader) open(false);
    main.replaceChildren();
    tools.replaceChildren();
    window.scrollTo(0, 0);
    draw();
    const shown = to?.view === "timeline" ? to : null;
    looks.show(to?.view === "bookmarks" ? "bookmarks" : shown);
    search.show(shown && shown.sought);

    const theirs = () => told.then(() => sources);
    const frame: Frame = {
      main,
      tools,
      signal: view.signal,
      edge,
      bottom,
      isWatched,
      reloadFolders,
      sources: theirs,
      recount,
    };
    if (to === null) main.append(element("p", "end", say("No such page")));
    else if (to.view === "sources") foldersChanged = showSources(frame);
    else if (to.view === "hidden") showHidden(frame);
    else if (to.view === "bookmarks") bookmarks = showBookmarks(to.tag, frame);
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
