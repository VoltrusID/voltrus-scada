// Work that follows a live reading but must not hold it up: the figure on the
// card is painted first, the trends are brought up to date later.
//
// A reading is painted at the browser's next frame. Right after a frame that is
// up to 17 ms away, so every frame the trends cause is a chance for a reading to
// wait. All of a round's work is therefore done at once and shown in one frame,
// twice a second, instead of in small pieces that each cause their own.

/** Time between two rounds: a trend moves on twice a second. */
export const FLUSH_EVERY_MS = 500
/** Least time from a reading to the work after it, so its frame goes first. */
export const AFTER_FRAME_MS = 20

/** `more`: this round has a part left. `later`: more came in, for the next round. */
export type FlushState = 'more' | 'later' | 'done'

/**
 * Runs `part` some time after `request` until its round is over, at most one
 * round per `every` ms. A round of several parts (a page with very many tags)
 * takes a frame's pause between them, so a reading can be painted.
 */
export function afterFrame(part: () => FlushState, every = FLUSH_EVERY_MS) {
  let timer: ReturnType<typeof setTimeout> | null = null
  let began = -Infinity
  const start = () => {
    timer = setTimeout(() => { began = performance.now(); step() }, Math.max(AFTER_FRAME_MS, began + every - performance.now()))
  }
  const step = () => {
    timer = null
    const state = part()
    if (state === 'more') timer = setTimeout(step, AFTER_FRAME_MS)
    else if (state === 'later') start()
  }
  return {
    request() { if (timer === null) start() },
    cancel() {
      if (timer !== null) clearTimeout(timer)
      timer = null
    },
  }
}
