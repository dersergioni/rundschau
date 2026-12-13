let turn: Promise<void> = Promise.resolve();

/**
 * Runs `job` after the jobs given before it. Calls to the server that build
 * on each other go this way, one at a time and in order, also across views:
 * a view that opens asks after the reports of the view before it.
 */
export function inTurn(job: () => Promise<void>): void {
  turn = turn.then(job).catch((e) => console.error(e));
}
