// When the cards' sparklines are drawn: never in the task of a live reading.

/** Minimum time between two redraws of one sparkline: 4 per second is smooth for a 300-point trend. */
export const SPARKLINE_MIN_MS = 250;
type DrawRef = { current: () => void };
const pendingDraws = new Map<DrawRef, { last: { current: number } }>();
let flushTimer: ReturnType<typeof setTimeout> | null = null;
let frameRequested = false;

function flushSparklines() {
  flushTimer = null;
  const now = performance.now();
  let wait = Infinity;
  for (const [ref, { last }] of pendingDraws) {
    const due = last.current + SPARKLINE_MIN_MS - now;
    if (due > 0) { wait = Math.min(wait, due); continue; }
    pendingDraws.delete(ref);
    last.current = now;
    ref.current();
  }
  if (pendingDraws.size > 0) flushTimer = setTimeout(() => { flushTimer = null; requestFlush(); }, wait);
}

/** Runs the pending draws in a task right after the next frame is painted, not before it. */
function requestFlush() {
  if (frameRequested) return;
  frameRequested = true;
  requestAnimationFrame(() => {
    frameRequested = false;
    if (flushTimer === null) flushTimer = setTimeout(flushSparklines, 0);
  });
}

export function scheduleSparkline(ref: DrawRef, last: { current: number }) {
  pendingDraws.set(ref, { last });
  if (flushTimer === null) requestFlush();
}

export function cancelSparkline(ref: DrawRef) {
  pendingDraws.delete(ref);
}

/** Draws what is due now, in the caller's frame: a round of live samples (useWSData). */
export function drawSparklinesNow() {
  if (pendingDraws.size === 0) return
  if (flushTimer !== null) clearTimeout(flushTimer)
  flushSparklines()
}
