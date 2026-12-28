import { say } from "./language.js";
import { inTurn } from "./turn.js";

/** The calls to the server and the shapes of its answers. */

export type Card = {
  id: number;
  headline: string;
  link: string | null;
  source: string;
  /** Null when the reader has removed the source. */
  source_id: number | null;
  /** Unix seconds. */
  time: number;
  /** The place in the order of seeing, null while unseen. */
  place: number | null;
  /** Whether the entry waits in the timeline. One that is kept for the search only has no place there and does not wait. */
  unseen: boolean;
  bookmarked: boolean;
  /** Whether the reader has opened the article from its card. */
  opened: boolean;
  description: string;
  /** Whether the entry has a picture, or may have one, at `/api/entries/<id>/picture`. */
  picture: boolean;
  /** Where the entry is discussed, when that is elsewhere than on the page of the article. */
  discussion: string | null;
  /** Whether the entry is a short video. */
  short: boolean;
  /** The tags of the source, in the order of their names. A removed source has none. */
  tags: string[];
};

/** A bookmark that was taken away, with its time in Unix seconds, to be put back. */
export type Bookmark = { id: number; at: number };

/** `in_common` tells whether the common timeline shows the folder when no tag narrows it. */
export type Folder = { id: number; name: string; is_default: boolean; in_common: boolean };

/** What the side panel leads to. The sources and the tags are in the order of their names. */
export type Panel = {
  folders: Folder[];
  sources: { id: number; title: string; folder_id: number; tags: string[] }[];
  tags: string[];
};

export type Source = {
  id: number;
  title: string;
  feed_url: string;
  folder_id: number;
  /** In the order of their names. */
  tags: string[];
  last_entry_at: number | null;
  failing_since: number | null;
  error: string | null;
};

/** A feed that the server has found at the address of a site. */
export type Found = {
  feed_url: string;
  title: string;
  /** How the server came to it: the address itself is the feed, the page there declares it, or it is at a common address. */
  origin: "given" | "declared" | "common";
  kind: "articles" | "section" | "comments";
  /** Entries a week, null when no entry has a date. */
  per_week: number | null;
  last_entry_at: number | null;
  /** The latest headlines, up to three. */
  headlines: string[];
};

/** A view at the reading position. */
export type Opened = {
  rev: number;
  head: number;
  undo: boolean;
  seen: Card[];
  older: boolean;
  unseen: Card[];
  more: boolean;
};
export type Older = { cards: Card[]; older: boolean };
/** A page of what a search has found, the newest first, and whether more follows. */
export type FoundCards = { cards: Card[]; more: boolean };
export type More = { rev: number; head: number; cards: Card[]; more: boolean };
export type Marked = { rev: number; head: number; stale: boolean };
/** How many unseen entries wait in the common timeline, in each folder and each source by its id, and in each tag by its name. One that has none is left out. */
export type Unseen = {
  all: number;
  folders: Record<string, number>;
  tags: Record<string, number>;
  sources: Record<string, number>;
};
export type Sources = {
  folders: Folder[];
  sources: Source[];
  /** Whether the timelines show the Shorts of YouTube. */
  shorts: boolean;
  hide_rules: HideRule[];
  /** When a feed of the reader's sources was last fetched, and when the database was last copied: Unix seconds, null before the first time. */
  fetched_at: number | null;
  backup_at: number | null;
};

/** A rule that hides the unseen entries whose headlines have its words. */
export type HideRule = { id: number; words: string };

/** A device that is signed in: what it is, such as "Safari on Mac", and what the reader calls it, if anything. */
export type Device = { id: number; kind: string; name: string | null; used_at: number; current: boolean };
/** A reader, as the owner sees them. The name is null until the reader takes up the invitation. */
export type Person = { id: number; name: string | null; is_owner: boolean };
export type Account = { name: string; is_owner: boolean; devices: Device[]; readers: Person[] };
/** Whom an invitation is for: null for a reader who has yet to choose a name. */
export type Invited = { name: string | null };

/** What an OPML file brought: how many sources were new, how many were here, and the feed addresses that are not http or https. */
export type Imported = { added: number; present: number; refused: string[] };
/** The token of an invitation, which stands at the end of its link. */
export type Invitation = { token: string };

/** The server has answered, and the answer is a refusal. */
export class Refused extends Error {}

/** A call that has no answer after this long, in ms, has failed. */
const ANSWER_WITHIN = 10_000;
/**
 * The server takes up to 30 s to ask the feed of a source that the reader
 * adds, or to find the feeds of a site, and these calls wait this long.
 */
export const FETCHING_WITHIN = 40_000;
/** A call that is made until it has an answer waits this long between two tries, in ms. */
const TRY_AGAIN_AFTER = 3000;

let tell: (answers: boolean) => void = () => {};

// The version of the page that the server named first. Another one later
// means that the server has a new page.
let version: string | null = null;
let replaced = false;

/**
 * Loads the page again when the server has a new one, after the calls
 * given before. Says whether it does.
 */
export function renewPage(): boolean {
  if (replaced) inTurn(async () => location.reload());
  return replaced;
}

/** `listener` hears after every call whether the server has answered it. */
export function onAnswer(listener: (answers: boolean) => void): void {
  tell = listener;
}

let signedOut: () => void = () => {};

/** `listener` hears when the server answers that this device is not signed in. */
export function onSignedOut(listener: () => void): void {
  signedOut = listener;
}

/**
 * Makes a call. A file goes as it is, any other body as JSON. With a
 * `signal` the call ends when it is aborted.
 */
async function call<T>(
  method: string,
  path: string,
  body?: unknown,
  signal?: AbortSignal,
  within = ANSWER_WITHIN,
): Promise<T> {
  const json = body !== undefined && !(body instanceof Blob);
  // One controller ends the call when its time is up and when `signal` is
  // aborted: in WebKit a fetch sometimes outlives the abort of a signal that
  // `AbortSignal.any` joins.
  const ended = new AbortController();
  const end = () => ended.abort();
  const timer = setTimeout(end, within);
  signal?.addEventListener("abort", end);
  try {
    let response: Response;
    try {
      response = await fetch(path, {
        method,
        headers: json ? { "content-type": "application/json" } : undefined,
        body: json ? JSON.stringify(body) : (body as Blob | undefined),
        signal: ended.signal,
      });
    } catch (e) {
      if (signal?.aborted) throw e;
      tell(false);
      throw new Error(say("the server does not answer"));
    }
    const named = response.headers.get("page-version");
    if (named !== null) {
      version ??= named;
      replaced ||= named !== version;
    }
    // A server that has failed has given no answer to the call.
    const answered = response.status < 500;
    tell(answered);
    if (response.status === 401) signedOut();
    if (response.ok) return response.status === 204 ? (undefined as T) : await response.json();
    const answer = await response.json().catch(() => null);
    const reason = answer?.error ?? `HTTP ${response.status}`;
    throw answered ? new Refused(reason) : new Error(reason);
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener("abort", end);
  }
}

/**
 * Makes a call again and again until the server answers it. A refusal is an
 * answer. With a `signal` the tries end when it is aborted, and the failure
 * of the last one is thrown.
 */
export async function untilAnswered<T>(attempt: () => Promise<T>, signal?: AbortSignal): Promise<T> {
  for (;;) {
    try {
      return await attempt();
    } catch (e) {
      if (e instanceof Refused || signal?.aborted) throw e;
      await new Promise((done) => setTimeout(done, TRY_AGAIN_AFTER));
      if (signal?.aborted) throw e;
    }
  }
}

/**
 * Asks for what a view shows, until the server answers or the reader leaves
 * the view. A view that is left stops waiting at once, so the next one asks
 * without waiting behind it.
 */
export const ask = <T>(path: string, signal?: AbortSignal) =>
  untilAnswered(() => call<T>("GET", path, undefined, signal), signal);

/**
 * Asks for what a view shows at first and after every change. It gives null
 * when the reader has left, and when it has been asked again meanwhile: the
 * answer may be older than the last change.
 */
export function askAnew<T>(path: string, signal: AbortSignal): () => Promise<T | null> {
  let asked = 0;
  return async () => {
    const turn = ++asked;
    const answer = await ask<T>(path, signal).catch(() => null);
    return signal.aborted || turn < asked ? null : answer;
  };
}

export const post = <T = void>(path: string, body?: unknown, within?: number) =>
  call<T>("POST", path, body, undefined, within);
export const patch = (path: string, body: unknown) => call<void>("PATCH", path, body);
export const put = (path: string, body?: unknown) => call<void>("PUT", path, body);
export const remove = <T = void>(path: string) => call<T>("DELETE", path);
