import { Card, Marked, More, Older, Opened, Refused } from "../api.js";

/** What the answers to the reports told about the view. */
export type Told = "same" | "news" | "stale";

/**
 * A view of the timeline as the page knows it: its cards and how far the
 * reader has come. It knows no page and no network, so its rules are tested
 * on their own.
 */
export class Timeline {
  /** The cards from top to bottom: the seen ones, then the unseen ones. */
  cards: Card[] = [];
  /** The first card that has not passed the top edge. */
  unseenFrom = 0;
  /** The first card that is not reported as seen. With the end of the timeline on the screen it is ahead of `unseenFrom`. */
  private reported = 0;
  /** The ids of the entries that wait to be reported as seen. */
  private unsent: number[] = [];
  /** The latest of the unseen entries that the page has received. */
  private last = { time: 0, id: 0 };
  rev = 0;
  /** The last entry that had arrived at the server, as its last answer named it. */
  head = 0;
  /** Whether seen entries before the first card exist. */
  olderLeft = false;
  /** Whether unseen entries after the last card exist. */
  moreLeft = false;

  open(t: Opened): void {
    this.cards = [...t.seen, ...t.unseen];
    this.unseenFrom = t.seen.length;
    this.reported = this.unseenFrom;
    this.rev = t.rev;
    this.head = t.head;
    this.olderLeft = t.older;
    this.moreLeft = t.more;
    this.last = { time: 0, id: 0 };
    this.noteLast(t.unseen);
  }

  /** The cards before `to` have passed the top edge. True when a report waits because of it. */
  pass(to: number): boolean {
    this.unseenFrom = Math.max(this.unseenFrom, to);
    return this.report(this.unseenFrom);
  }

  /** Whether the view has unseen entries that the reader has not passed: what "skip to newest" would mark. */
  get unseenLeft(): boolean {
    return this.moreLeft || this.reported < this.cards.length;
  }

  /** The end of the timeline is on the screen, and with it every card that is left. True when a report waits because of it. */
  seeEnd(): boolean {
    return !this.moreLeft && this.report(this.cards.length);
  }

  /** How many entries of the page the server does not know as seen yet. */
  get unreported(): number {
    return this.cards.length - this.reported + this.unsent.length;
  }

  private report(to: number): boolean {
    if (to <= this.reported) return false;
    for (const card of this.cards.slice(this.reported, to)) this.unsent.push(card.id);
    this.reported = to;
    return true;
  }

  /**
   * Sends the reports that wait, in order. One that did not reach the server
   * waits on and goes with the next one. One that the server refuses cannot
   * succeed later either: it is dropped, and the view is stale.
   */
  async send(post: (ids: number[], rev: number) => Promise<Marked>): Promise<Told> {
    let told: Told = "same";
    while (this.unsent.length > 0) {
      const ids = this.unsent.slice();
      try {
        const marked = await post(ids, this.rev);
        this.unsent.splice(0, ids.length);
        // A stale view keeps its old rev, so that it stays stale until it is opened again.
        if (marked.stale) told = "stale";
        else this.rev = marked.rev;
        if (marked.head > this.head && told === "same") told = "news";
      } catch (e) {
        if (!(e instanceof Refused)) throw e;
        this.unsent.splice(0, ids.length);
        return "stale";
      }
    }
    return told;
  }

  /** What the page tells the server when it asks what has come. */
  get after(): { time: number; id: number; head: number } {
    return { ...this.last, head: this.head };
  }

  /** Takes what has come and gives the cards to add at the end, or null when another device has moved the reading position. */
  append(more: More): Card[] | null {
    if (more.rev !== this.rev) return null;
    this.head = more.head;
    this.moreLeft = more.more;
    this.noteLast(more.cards);
    this.cards.push(...more.cards);
    return more.cards;
  }

  /** The place before which the older seen entries are asked for, or null when there is nothing to ask. */
  get before(): number | null {
    return this.olderLeft ? (this.cards[0]?.place ?? null) : null;
  }

  /** Takes seen entries that come before the first card. */
  prepend(older: Older): void {
    this.cards.unshift(...older.cards);
    this.unseenFrom += older.cards.length;
    this.reported += older.cards.length;
    this.olderLeft = older.older;
  }

  private noteLast(cards: Card[]): void {
    for (const c of cards) {
      if (c.time > this.last.time || (c.time === this.last.time && c.id > this.last.id)) {
        this.last = { time: c.time, id: c.id };
      }
    }
  }
}
