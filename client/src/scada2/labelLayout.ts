// Value labels of a 3D screen, laid out in screen space so they never overlap.
// Each label wants to sit centred on its anchor (over its model). When that
// spot is taken by a label of higher priority, it moves to the nearest free
// spot around the anchor (above first, then beside, then below) and the view
// draws a leader line back to the anchor. A label with no free spot within
// reach is hidden until its model is hovered or selected. Pure: no three.js,
// no DOM, so it is tested on its own (tests/labelLayout.test.ts).

export interface LabelIn {
  id: string
  /** Anchor on screen (px from the canvas's top left). */
  x: number
  y: number
  /** Label size (px). */
  w: number
  h: number
  /** Higher is placed first. */
  priority: number
  /** Always shown (hovered or selected model): may overlap when no spot is free. */
  pinned?: boolean
  /** Offset it had last frame, kept while still free so labels do not hop about. */
  prev?: Offset | null
}

export interface Offset { dx: number; dy: number }
export interface Rect { x0: number; y0: number; x1: number; y1: number }
export interface Placed extends Offset { shown: boolean }

export interface LayoutOptions {
  /** Canvas size: labels stay inside it. */
  width: number
  height: number
  /** Areas covered by panels over the canvas. */
  reserved?: Rect[]
  /** Space kept between labels (px). */
  gap?: number
  /** Rows a label may climb above its anchor. */
  rows?: number
}

const cache = new Map<string, Offset[]>()

/** Candidate offsets for one label, nearest first; the first is always the anchor itself. Cached per size (do not mutate). */
export function candidates(w: number, h: number, gap = 4, rows = 3): readonly Offset[] {
  const key = `${w}|${h}|${gap}|${rows}`
  let c = cache.get(key)
  if (!c) {
    if (cache.size > 500) cache.clear()
    c = build(w, h, gap, rows)
    cache.set(key, c)
  }
  return c
}

function build(w: number, h: number, gap: number, rows: number): Offset[] {
  const out: (Offset & { cost: number })[] = []
  const sx = w / 2 + gap / 2, fx = w + gap, sy = h + gap
  const add = (dx: number, dy: number, weight = 1) => out.push({ dx, dy, cost: Math.hypot(dx, dy) * weight })
  for (let k = 1; k <= rows; k++) for (const dx of [0, -sx, sx]) add(dx, -sy * k)
  for (const dx of [-fx, fx]) { add(dx, 0, 1.05); add(dx, -sy, 1.05) }
  for (const dx of [0, -sx, sx]) add(dx, sy, 1.6)
  out.sort((a, b) => a.cost - b.cost)
  return [{ dx: 0, dy: 0 }, ...out.map(({ dx, dy }) => ({ dx, dy }))]
}

const rectOf = (l: LabelIn, o: Offset, pad: number): Rect => ({
  x0: l.x + o.dx - l.w / 2 - pad, y0: l.y + o.dy - l.h / 2 - pad,
  x1: l.x + o.dx + l.w / 2 + pad, y1: l.y + o.dy + l.h / 2 + pad,
})
const hits = (a: Rect, b: Rect) => a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
const same = (a: Offset, b: Offset) => Math.abs(a.dx - b.dx) < 0.5 && Math.abs(a.dy - b.dy) < 0.5

/**
 * Places labels greedily by priority (pinned first, ties by id so the order is
 * stable). Returns an offset from the anchor for every label, and whether it
 * is shown.
 */
export function placeLabels(labels: LabelIn[], opts: LayoutOptions): Map<string, Placed> {
  const gap = opts.gap ?? 4
  const pad = gap / 2
  const taken: Rect[] = [...(opts.reserved ?? [])]
  const inView = (r: Rect) => r.x0 >= -pad && r.y0 >= -pad && r.x1 <= opts.width + pad && r.y1 <= opts.height + pad
  const free = (r: Rect) => inView(r) && !taken.some(t => hits(r, t))
  const order = [...labels].sort((a, b) =>
    Number(!!b.pinned) - Number(!!a.pinned) || b.priority - a.priority || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))
  const out = new Map<string, Placed>()
  for (const l of order) {
    const cands = candidates(l.w, l.h, gap, opts.rows ?? 3)
    // The anchor itself, then last frame's spot, then the rest nearest first.
    let pick: Offset | null = null
    if (free(rectOf(l, cands[0], pad))) pick = cands[0]
    else if (l.prev && free(rectOf(l, l.prev, pad))) pick = l.prev
    else for (let i = 1; i < cands.length; i++) {
      if (free(rectOf(l, cands[i], pad))) { pick = cands[i]; break }
    }
    if (!pick && l.pinned) pick = cands[0]
    if (pick) {
      taken.push(rectOf(l, pick, pad))
      out.set(l.id, { dx: pick.dx, dy: pick.dy, shown: true })
    } else {
      out.set(l.id, { dx: 0, dy: 0, shown: false })
    }
  }
  return out
}

/** Where a leader line from the anchor (0, 0) meets a label at offset `o`: the nearest point of its box; null when the box covers the anchor. */
export function leaderEnd(o: Offset, w: number, h: number): Offset | null {
  const dx = Math.min(Math.max(0, o.dx - w / 2), o.dx + w / 2)
  const dy = Math.min(Math.max(0, o.dy - h / 2), o.dy + h / 2)
  return Math.hypot(dx, dy) < 3 ? null : { dx, dy }
}
