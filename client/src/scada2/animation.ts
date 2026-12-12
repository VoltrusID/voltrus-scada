// Animation properties every part has (parts.ts ANIMATION_PROPS), turned
// into what the runtime draws: a CSS transform for move / size / rotate
// offsets, and how the part blinks. Bound values arrive already evaluated
// (WidgetShell applies the bindings first). No React here.

import { BLINK_PERIOD_MS, type BlinkSpeed } from './parts.ts'

const n = (v: unknown, d: number) => (typeof v === 'number' && Number.isFinite(v) ? v : d)

export interface Motion {
  /** CSS transform, or undefined when the part sits as designed. */
  transform?: string
  transformOrigin?: string
}

/**
 * The transform of a part: move by (offsetX + dx, offsetY + dy) px, scale by
 * (scaleX, scaleY) and rotate by rotateBy degrees around (originX, originY)
 * of its box (fractions, default the centre). `dx`/`dy` come from a slider.
 */
export function motionOf(c: Record<string, any> | undefined, dx = 0, dy = 0): Motion {
  const ox = n(c?.offsetX, 0) + dx
  const oy = n(c?.offsetY, 0) + dy
  const sx = Math.max(0, n(c?.scaleX, 1))
  const sy = Math.max(0, n(c?.scaleY, 1))
  const r = n(c?.rotateBy, 0)
  const parts: string[] = []
  if (ox || oy) parts.push(`translate(${ox}px, ${oy}px)`)
  if (r) parts.push(`rotate(${r}deg)`)
  if (sx !== 1 || sy !== 1) parts.push(`scale(${sx}, ${sy})`)
  if (parts.length === 0) return {}
  const fx = Math.max(0, Math.min(1, n(c?.originX, 0.5)))
  const fy = Math.max(0, Math.min(1, n(c?.originY, 0.5)))
  return { transform: parts.join(' '), transformOrigin: `${fx * 100}% ${fy * 100}%` }
}

/**
 * How a part blinks now: not at all, by flashing (hidden half the period), or
 * by alternating colours (a shape or text that has blink colours draws that
 * itself).
 */
export function blinkOf(type: string, c: Record<string, any> | undefined): 'none' | 'flash' | 'colours' {
  if (c?.blink !== true) return 'none'
  if (type === 'shape' && (c.blinkFill || c.blinkStroke)) return 'colours'
  if (type === 'text' && c.blinkColor) return 'colours'
  return 'flash'
}

export const blinkPeriod = (c: Record<string, any> | undefined) => BLINK_PERIOD_MS[c?.blinkSpeed as BlinkSpeed] ?? BLINK_PERIOD_MS.medium

/** Static rotation of a drawing part (`config.rotation`, degrees). Symbols rotate themselves. */
export const partRotation = (type: string, c: Record<string, any> | undefined) =>
  type === 'shape' || type === 'text' || type === 'image' ? n(c?.rotation, 0) : 0
