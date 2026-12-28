import { expect, test } from "@playwright/test";
import { Card, Marked, Refused } from "../../src/api.js";
import { Timeline } from "../../src/timeline/model.js";

function card(id: number, place: number | null = null): Card {
  return {
    id,
    headline: `Entry ${id}`,
    link: null,
    source: "Site",
    source_id: 1,
    time: 1000 + id,
    place,
    unseen: place === null,
    bookmarked: false,
    opened: false,
    description: "",
    picture: false,
    discussion: null,
    short: false,
    tags: [],
  };
}

/** A timeline with the cards 1 and 2 seen and 3, 4 and 5 unseen. */
function opened(more = false): Timeline {
  const timeline = new Timeline();
  timeline.open({
    rev: 7,
    head: 5,
    undo: false,
    seen: [card(1, 1), card(2, 2)],
    older: true,
    unseen: [card(3), card(4), card(5)],
    more,
  });
  return timeline;
}

/** A server that marks what it is sent, and notes the calls. */
function server(answer: (call: number) => Marked | Error) {
  const calls: { ids: number[]; rev: number }[] = [];
  return {
    calls,
    post: async (ids: number[], rev: number) => {
      calls.push({ ids, rev });
      const result = answer(calls.length);
      if (result instanceof Error) throw result;
      return result;
    },
  };
}

const marked = (rev: number, head = 5, stale = false): Marked => ({ rev, head, stale });

test("a view opens at the border between seen and unseen", () => {
  const timeline = opened();
  expect(timeline.unseenFrom).toBe(2);
  expect(timeline.after).toEqual({ time: 1005, id: 5, head: 5 });
  expect(timeline.before).toBe(1);
});

test("a card that has passed the top edge is reported once", async () => {
  const timeline = opened();
  const s = server(() => marked(8));
  expect(timeline.pass(4)).toBe(true);
  expect(timeline.pass(4)).toBe(false);
  expect(timeline.pass(3)).toBe(false);
  expect(timeline.unseenFrom).toBe(4);

  expect(await timeline.send(s.post)).toBe("same");
  expect(s.calls).toEqual([{ ids: [3, 4], rev: 7 }]);
  expect(timeline.rev).toBe(8);
  expect(await timeline.send(s.post)).toBe("same");
  expect(s.calls).toHaveLength(1);
});

test("the end of the timeline on the screen makes every card seen, unless more is to come", async () => {
  const waiting = opened(true);
  expect(waiting.seeEnd()).toBe(false);

  const timeline = opened();
  const s = server(() => marked(8));
  expect(timeline.seeEnd()).toBe(true);
  expect(timeline.seeEnd()).toBe(false);
  // The cards are reported and still below the top edge.
  expect(timeline.unseenFrom).toBe(2);
  expect(timeline.pass(4)).toBe(false);
  await timeline.send(s.post);
  expect(s.calls[0].ids).toEqual([3, 4, 5]);
});

test("unseen entries are left while a card has not been passed or more is to come", async () => {
  const timeline = opened();
  expect(timeline.unseenLeft).toBe(true);
  timeline.pass(4);
  expect(timeline.unseenLeft).toBe(true);
  timeline.pass(5);
  expect(timeline.unseenLeft).toBe(false);

  const atEnd = opened();
  atEnd.seeEnd();
  expect(atEnd.unseenLeft).toBe(false);
  const waiting = opened(true);
  waiting.pass(5);
  expect(waiting.unseenLeft).toBe(true);
});

test("a report that did not arrive waits and goes with what passes after it", async () => {
  const timeline = opened();
  const s = server((call) => (call === 1 ? new TypeError("offline") : marked(8)));
  timeline.pass(3);
  await expect(timeline.send(s.post)).rejects.toThrow("offline");
  timeline.pass(4);
  expect(await timeline.send(s.post)).toBe("same");
  expect(s.calls.map((c) => c.ids)).toEqual([[3], [3, 4]]);
});

test("a report that the server refuses is dropped", async () => {
  const timeline = opened();
  const no = server(() => new Refused("bad"));
  timeline.pass(3);
  expect(await timeline.send(no.post)).toBe("stale");
  expect(await timeline.send(no.post)).toBe("same");
  expect(no.calls).toHaveLength(1);
});

test("an answer to a report tells of news and of another device", async () => {
  const news = opened();
  news.pass(3);
  const more = server(() => marked(8, 9));
  expect(await news.send(more.post)).toBe("news");

  const stale = opened();
  stale.pass(3);
  const other = server(() => marked(12, 9, true));
  expect(await stale.send(other.post)).toBe("stale");
});

test("what has come is added at the end, unless another device has moved the reading position", () => {
  const timeline = opened(true);
  expect(timeline.append({ rev: 8, head: 6, cards: [card(6)], more: false })).toBeNull();
  expect(timeline.cards).toHaveLength(5);

  // An entry that arrived late has an early time and does not move what the page asks after.
  const late = { ...card(7), time: 900 };
  const added = timeline.append({ rev: 7, head: 7, cards: [late, card(6)], more: false });
  expect(added).toHaveLength(2);
  expect(timeline.cards.map((c) => c.id)).toEqual([1, 2, 3, 4, 5, 7, 6]);
  expect(timeline.after).toEqual({ time: 1006, id: 6, head: 7 });
  expect(timeline.moreLeft).toBe(false);
});

test("older seen cards come before the first one and move nothing else", async () => {
  const timeline = opened();
  timeline.pass(3);
  timeline.prepend({ cards: [card(8, -1), card(9, 0)], older: false });
  expect(timeline.cards.map((c) => c.id)).toEqual([8, 9, 1, 2, 3, 4, 5]);
  expect(timeline.unseenFrom).toBe(5);
  expect(timeline.before).toBeNull();

  const s = server(() => marked(8));
  timeline.pass(6);
  await timeline.send(s.post);
  expect(s.calls[0].ids).toEqual([3, 4]);
});
