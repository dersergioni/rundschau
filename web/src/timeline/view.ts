import { Card, Marked, More, Older, Opened, Refused, ask, post, renewPage, untilAnswered } from "../api.js";
import { cardFocus, cardRow } from "../card.js";
import { button, element, tellWaiting } from "../dom.js";
import { say } from "../language.js";
import { lookOf } from "../looks.js";
import { Scope, queryOf } from "../router.js";
import type { Frame } from "../shell.js";
import { when } from "../time.js";
import { inTurn } from "../turn.js";
import { Timeline } from "./model.js";

/** Older seen entries are loaded this many pixels before the reader reaches them. */
const OLDER_WITHIN = 1500;
/** Further unseen entries are loaded this many pixels before the reader reaches them. */
const MORE_WITHIN = 2500;
/** At the end of the timeline the server is asked for news at most this often, in ms. */
const ASK_AGAIN_AFTER = 30_000;
/** How far down the reading area the line stands when the page opens: the end of the last seen entries above it, and what waits filling the rest. */
const LINE_AT = 1 / 6;
/** How long the line runs across the end of the timeline when it marks the last entries, in ms. */
const RUN = 1600;
/** The line: it draws itself across, stays a moment and fades. */
const RUNS: Keyframe[] = [
  { transform: "scaleX(0)", opacity: 1, easing: "ease-out" },
  { transform: "scaleX(1)", opacity: 1, offset: 0.35 },
  { transform: "scaleX(1)", opacity: 1, offset: 0.65 },
  { transform: "scaleX(1)", opacity: 0 },
];
/** The line on a device set to reduce motion: it only comes and fades. */
const SHOWS: Keyframe[] = [{ opacity: 0 }, { opacity: 1, offset: 0.2 }, { opacity: 1, offset: 0.65 }, { opacity: 0 }];
/** How long the wheel rests before its next turn is a new pull past the end, in ms. */
const PULL_PAUSE = 300;
/** How far a finger moves up at the bottom of the page to pull past the end, in px. */
const PULL = 24;

/** What the shell tells a timeline on the screen. */
export type TimelineView = {
  /** The reader looks at it again, after the menu or the search field. */
  watched(): void;
  /** The server counts so many unseen entries in it. */
  counted(left: number): void;
  /** Its look has changed. */
  relook(): void;
};

/** Shows the timeline of a scope. */
export function showTimeline({ folder, tag, source }: Scope, frame: Frame): TimelineView {
  const { main, tools, signal } = frame;
  const scope = { folder, tag, source };
  const query = queryOf(scope);
  // What each address of the view begins its query with.
  const view = query ? `${query}&` : "";
  const timeline = new Timeline();

  const list = element("ol", "cards");
  const end = element("p", "end");
  main.replaceChildren(list, end);

  // The line at the place where the reading position was when the view was loaded.
  const mark = element("li", "mark");
  mark.role = "separator";
  mark.ariaLabel = say("Unseen from here");

  let look = lookOf(scope);
  list.classList.toggle("tiles", look === "pictures");

  // The way back has one place in the bar: "Read from here" while the top
  // edge is above the reading position, and otherwise "Undo" while the last
  // skip can be undone.
  const undo = element("button", "", say("Undo"));
  const from = element("button", "from", say("Read from here"));
  const back = element("span", "back");
  back.append(undo, from);
  let undoable = false;
  let above = false;
  // Whether the top edge is among the seen rows that the page itself shows above the reading position.
  let atLine = false;
  // Shown while there is something to skip.
  const newest = element("button", "newest", say("Skip to newest"));
  newest.hidden = true;
  tools.replaceChildren(back, newest);
  showWayBack();

  // The rows of the cards of the timeline, in their order.
  let rows: HTMLElement[] = [];
  // Whether the view has been loaded.
  let loaded = false;
  // Whether the end of the timeline offers what has come since.
  let offered = false;
  let loadingOlder = false;
  let loadingMore = false;
  let asked = 0;
  // The element at the top edge, its distance from the edge and its height, kept when the layout changes.
  type Held = { el: Element; offset: number; height: number };
  let held: Held | null = null;
  // What `held` was when the page put the line in its place.
  let rest: Held = { el: end, offset: 0, height: 0 };
  // Whether a card has passed the top edge since the view was loaded.
  let marked = false;
  // The row that `align` has moved from the start of its line of tiles.
  let indented: HTMLElement | null = null;

  /** A step of the talk with the server. A view that the reader has left takes no further step. */
  function step(job: () => Promise<void>): void {
    inTurn(async () => {
      if (signal.aborted) return;
      await job().catch((e) => {
        if (!signal.aborted) throw e;
      });
    });
  }

  function row(card: Card): HTMLElement {
    const el = cardRow(card, look, tag);
    el.classList.toggle("seen", !card.unseen);
    return el;
  }

  /** What stands under the last row. A timeline without entries, unless it is that of one source, sends the reader to the sources. */
  function tellEnd(): void {
    offered = false;
    if (rows.length > 0) {
      // Until the rest of the unseen entries is loaded, nothing stands there.
      end.textContent = timeline.moreLeft ? "" : say("Nothing more has come");
      return;
    }
    end.textContent = say(
      "Nothing has come yet. A source brings the entries published since the day before it was added.",
    );
    if (source !== null) return;
    const add = element("a", "", say("Add a source"));
    add.href = "/sources";
    end.append(" ", add);
  }

  /** Loads the view, from the line of the reading position. */
  async function load(): Promise<void> {
    if (renewPage()) return;
    const opened = await ask<Opened>(`/api/timeline?${view}`, signal);
    if (signal.aborted) return;
    timeline.open(opened);
    loaded = true;
    undoable = opened.undo;

    rows = timeline.cards.map(row);
    list.replaceChildren(...rows);
    if (timeline.unseenFrom > 0) list.insertBefore(mark, rows[timeline.unseenFrom] ?? null);
    align();
    tellEnd();
    toLine();
    seeEnd();
    newest.hidden = !timeline.unseenLeft;
  }

  /** Puts the line of the reading position in its place on the screen. */
  function toLine(): void {
    // Without seen entries the first card stands at the top edge. With less than a screen of unseen entries the page stops at its end, short of this.
    const top = frame.edge();
    const [place, at] =
      timeline.unseenFrom > 0 ? [mark, top + Math.round((frame.bottom() - top) * LINE_AT)] : [rows[0] ?? end, top];
    window.scrollBy(0, place.getBoundingClientRect().top - at);
    marked = false;
    hold();
    if (held) rest = { ...held };
    // Now measured from there.
    hold();
  }

  /** Loads the view again after another device has changed it, and the folders, which it may have changed too. */
  async function reload(): Promise<void> {
    void frame.reloadFolders();
    await load();
  }

  /** Asks the server what has come and adds it after the rows of the page. */
  async function loadMore(): Promise<void> {
    const { time, id, head } = timeline.after;
    const more = await ask<More>(`/api/timeline/more?${view}time=${time}&id=${id}&head=${head}`, signal);
    asked = Date.now();
    if (signal.aborted) return;
    const cards = timeline.append(more);
    if (cards === null) {
      await reload();
      return;
    }
    const added = cards.map(row);
    rows.push(...added);
    list.append(...added);
    // The reader who has called them from the keyboard goes on from the first one.
    const called = end.contains(document.activeElement);
    tellEnd();
    if (called) cardFocus(added[0])?.focus();
    seeEnd();
    newest.hidden = !timeline.unseenLeft;
  }

  function more(now = false): void {
    if (loadingMore) return;
    if (!now && !timeline.moreLeft && Date.now() - asked < ASK_AGAIN_AFTER) return;
    loadingMore = true;
    step(() => loadMore().finally(() => (loadingMore = false)));
  }

  /** Loads the seen entries before the first row and keeps the page where it is. */
  function older(): void {
    if (loadingOlder) return;
    loadingOlder = true;
    step(async () => {
      try {
        const before = timeline.before;
        if (rows.length === 0 || before === null) return;
        const older = await ask<Older>(`/api/timeline/older?${view}before=${before}`, signal);
        if (signal.aborted) return;
        const added = older.cards.map(row);
        // Taken after the answer: a change of the look meanwhile draws every row anew.
        const first = rows[0]!;
        const y = first.getBoundingClientRect().top;
        list.prepend(...added);
        rows.unshift(...added);
        align();
        window.scrollBy(0, first.getBoundingClientRect().top - y);
        timeline.prepend(older);
      } finally {
        loadingOlder = false;
      }
    });
  }

  /**
   * Sends the reports that wait. The reader may leave meanwhile, and they
   * are sent all the same: what comes after them in turn builds on them.
   */
  function send(): void {
    undoable = false;
    showWayBack();
    inTurn(async () => {
      const told = await timeline.send(async (ids, rev) => {
        const marked = await untilAnswered(() => post<Marked>("/api/seen", { ids, rev }));
        frame.recount();
        return marked;
      });
      if (signal.aborted) return;
      if (told === "stale") await reload();
      else if (told === "news") await loadMore();
    });
  }

  const endOnScreen = () => end.getBoundingClientRect().bottom <= frame.bottom() + 1;

  /**
   * With the end of the timeline on the screen, every entry on the screen is
   * seen, if the reader looks at it, and a line runs across the end.
   */
  function seeEnd(): void {
    if (!frame.isWatched() || !endOnScreen() || !timeline.seeEnd()) return;
    send();
    runLine();
  }

  // The line across the end, once it has run.
  let line: Animation | null = null;

  /** Runs the line across the end, unless it runs already. */
  function runLine(): void {
    if (line?.playState === "running") return;
    const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
    line = end.animate(still ? SHOWS : RUNS, { duration: RUN, pseudoElement: "::before" });
  }

  /** Whether the page stands at its bottom, under the last entry of the timeline. */
  function atBottom(): boolean {
    const bottom = window.scrollY + window.innerHeight >= document.documentElement.scrollHeight - 1;
    return bottom && rows.length > 0 && !timeline.moreLeft && !offered && frame.isWatched();
  }

  /**
   * The entries that the server counts and the page lacks join below the
   * screen. With the end on the screen they would be seen as they come, and
   * there they wait until the reader calls them.
   */
  function counted(left: number): void {
    if (!loaded || timeline.moreLeft) return;
    const lacking = left > timeline.unreported;
    if (lacking && !endOnScreen()) more(true);
    else if (lacking && !offered) {
      offered = true;
      end.replaceChildren(button(say("More has come"), () => more(true)));
    } else if (!lacking && offered) tellEnd();
  }

  /** Marks the cards that the scrolling has moved past the top edge. */
  function check(): void {
    // WebKit moves the page itself when the column takes another width, and
    // tells it as a scroll before the new width is observed. That move is
    // the layout's, not the reader's: the row at the top edge goes back first.
    fit();
    const top = frame.edge();
    let to = timeline.unseenFrom;
    while (to < rows.length && rows[to].getBoundingClientRect().bottom <= top) to++;
    if (to > timeline.unseenFrom) {
      for (const el of rows.slice(timeline.unseenFrom, to)) el.classList.add("seen");
      marked = true;
      if (timeline.pass(to)) send();
    }
    seeEnd();
    newest.hidden = !timeline.unseenLeft;
    hold();
    if (timeline.olderLeft && window.scrollY < OLDER_WITHIN) older();
    if (end.getBoundingClientRect().top - frame.bottom() < MORE_WITHIN) more();
  }

  /** The index of the row at the top edge: the first one that has not passed it. */
  function topRow(): number {
    const top = frame.edge();
    let low = 0;
    let high = rows.length;
    while (low < high) {
      const middle = (low + high) >> 1;
      if (rows[middle].getBoundingClientRect().bottom > top) high = middle;
      else low = middle + 1;
    }
    return low;
  }

  /** Remembers the row at the top edge, and offers "read from here" when the reader has scrolled back. */
  function hold(): void {
    const top = frame.edge();
    const at = topRow();
    const el = rows[at] ?? end;
    const box = el.getBoundingClientRect();
    held = { el, offset: box.top - top, height: box.height };
    const before = at < timeline.unseenFrom;
    atLine = before && !marked && rest.el.getBoundingClientRect().top - top < rest.offset + 1;
    above = before && !atLine;
    showWayBack();
  }

  function showWayBack(): void {
    from.hidden = !above;
    undo.hidden = above || !undoable;
  }

  /**
   * The tiles before the line of the reading position fill their lines from
   * the end: older ones that join above them move none of them sideways.
   */
  function align(): void {
    if (indented) indented.style.gridColumnStart = "";
    indented = null;
    const before = Array.prototype.indexOf.call(list.children, mark);
    if (look !== "pictures" || before <= 0) return;
    const columns = getComputedStyle(list).gridTemplateColumns.split(" ").length;
    indented = rows[0];
    indented.style.gridColumnStart = String(((columns - (before % columns)) % columns) + 1);
  }

  /** Puts the remembered row back when the layout has moved it. */
  function keep(): void {
    if (!held) return;
    const box = held.el.getBoundingClientRect();
    // A row that the edge cuts keeps its share above the edge: one that has
    // become shorter does not pass the edge by that.
    const cut = held.offset < 0 && held.height > 0;
    const offset = cut ? (held.offset * box.height) / held.height : held.offset;
    held = { el: held.el, offset, height: box.height };
    const moved = box.top - frame.edge() - offset;
    if (Math.abs(moved) >= 1) window.scrollBy(0, moved);
    if (atLine) rest.offset = rest.el.getBoundingClientRect().top - frame.edge();
  }

  /** A time shown as a clock becomes a date when its day is over. */
  function tellTimesAgain(): void {
    for (const time of list.querySelectorAll("time")) {
      time.textContent = when(Date.parse(time.dateTime) / 1000);
    }
  }

  /**
   * Draws the rows anew in the look that the timeline has now. The row at the
   * top edge stays there, and a reader who has not left the line has it in
   * its place again.
   */
  function relook(): void {
    look = lookOf(scope);
    list.classList.toggle("tiles", look === "pictures");
    rows = rows.map((old, at) => {
      const el = row(timeline.cards[at]);
      el.classList.toggle("seen", old.classList.contains("seen"));
      old.replaceWith(el);
      for (const kept of [held, rest]) if (kept?.el === old) kept.el = el;
      return el;
    });
    align();
    if (atLine) toLine();
    else keep();
  }

  // Whether a press that moves the reading position waits for its turn.
  let moving = false;

  /**
   * Moves the reading position and loads the view anew. The press waits its
   * turn behind the reports, and until it has had it another press does
   * nothing. A view that the server refuses to move shows what is no longer
   * so, and is loaded anew as well.
   */
  function move(change: () => Promise<void>): void {
    if (moving) return;
    moving = true;
    const pressed = [undo, from, newest].find((b) => b === document.activeElement);
    step(async () => {
      try {
        await change();
      } catch (e) {
        if (!(e instanceof Refused)) throw e;
      } finally {
        moving = false;
      }
      await load();
      frame.recount();
      // The focus of a button that the view has hidden goes on to the reading
      // position, or at the end of the timeline to a button that is left.
      const lost = document.activeElement === pressed || document.activeElement === document.body;
      const next = cardFocus(rows[timeline.unseenFrom]) ?? [undo, newest].find((b) => !b.hidden);
      if (pressed?.hidden && lost) next?.focus({ preventScroll: true });
    });
  }

  newest.onclick = () => move(() => post("/api/to-newest", { ...scope, head: timeline.head, rev: timeline.rev }));
  from.onclick = () => {
    // The row at the top edge at the press, whenever the turn of the press comes.
    const at = topRow();
    if (at >= timeline.unseenFrom) return;
    const { id } = timeline.cards[at];
    move(() => post("/api/read-from", { ...scope, id }));
  };
  undo.onclick = () => move(() => post("/api/undo"));

  let framed = false;
  window.addEventListener(
    "scroll",
    () => {
      if (framed) return;
      framed = true;
      requestAnimationFrame(() => {
        framed = false;
        if (!signal.aborted) check();
      });
    },
    { passive: true, signal },
  );
  // A pull past the end runs the line again: the wheel that turns on after a pause, or a finger that moves up at the bottom, once a touch.
  let turned = -Infinity;
  window.addEventListener(
    "wheel",
    (e) => {
      const rested = e.timeStamp - turned > PULL_PAUSE;
      turned = e.timeStamp;
      if (rested && e.deltaY > 0 && atBottom()) runLine();
    },
    { passive: true, signal },
  );
  let finger = 0;
  let pulled = 0;
  let pulledOnce = false;
  window.addEventListener(
    "touchstart",
    (e) => {
      finger = e.touches[0].clientY;
      pulled = 0;
      pulledOnce = false;
    },
    { passive: true, signal },
  );
  window.addEventListener(
    "touchmove",
    (e) => {
      const y = e.touches[0].clientY;
      if (atBottom()) pulled += finger - y;
      finger = y;
      if (pulledOnce || pulled < PULL) return;
      pulledOnce = true;
      runLine();
    },
    { passive: true, signal },
  );
  // A reading column of another width wraps the headlines anew, and has room for another number of tiles.
  let width = main.clientWidth;
  function fit(): void {
    if (main.clientWidth === width) return;
    width = main.clientWidth;
    align();
    keep();
  }
  const column = new ResizeObserver(fit);
  column.observe(main);
  signal.addEventListener("abort", () => column.disconnect());
  // A row that turns out to have no picture takes another height.
  list.addEventListener("bare", keep);
  // A typeface that arrives late wraps the headlines anew.
  document.fonts.addEventListener("loadingdone", keep, { signal });
  document.addEventListener(
    "visibilitychange",
    () => {
      if (document.hidden) return;
      tellTimesAgain();
      // A date is longer than a clock, and may have wrapped a line.
      keep();
      more(true);
    },
    { signal },
  );
  window.addEventListener(
    "pageshow",
    (e) => {
      if (e.persisted) more(true);
    },
    { signal },
  );

  // The view opens after the reports of the view before it.
  const told = tellWaiting(end, signal);
  step(async () => {
    await load();
    told();
  });
  return { watched: check, counted, relook };
}
