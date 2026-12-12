// Drawing parts: shape, text and image. Their property lists, enumerations,
// the palette presets and the geometry helpers (points) live here so the
// widgets, the Designer and the tests share one definition. The save format
// is documented in docs/screen-format.md; keep both in step.
//
// No React here.

import type { ConfigFieldDef, WidgetInstance } from './widgets/types'
import { formatValue } from './format.ts'

export const SHAPE_KINDS = ['rect', 'round_rect', 'ellipse', 'line', 'polyline', 'polygon'] as const
export type ShapeKind = (typeof SHAPE_KINDS)[number]
/** Shapes drawn from `config.points`. */
export const POINT_SHAPES: ShapeKind[] = ['line', 'polyline', 'polygon']
/** Shapes that have an inside to fill. */
export const CLOSED_SHAPES: ShapeKind[] = ['rect', 'round_rect', 'ellipse', 'polygon']

export const DASHES = ['solid', 'dash', 'dot', 'dash_dot', 'dash_dot_dot'] as const
export type Dash = (typeof DASHES)[number]

export const FILL_DIRECTIONS = ['up', 'down', 'left', 'right'] as const
export type FillDirection = (typeof FILL_DIRECTIONS)[number]

export const TEXT_ALIGNS = ['left', 'center', 'right'] as const
export const TEXT_VALIGNS = ['top', 'middle', 'bottom'] as const
export const FONT_WEIGHTS = ['normal', 'bold', '100', '200', '300', '400', '500', '600', '700', '800', '900'] as const
/** Families offered in the editor; any CSS family name is accepted in the file. */
export const FONT_FAMILIES = ['', 'Arial', 'Helvetica', 'Tahoma', 'Verdana', 'Segoe UI', 'Plus Jakarta Sans', 'Courier New', 'monospace', 'serif'] as const

export const IMAGE_FITS = ['stretch', 'contain', 'cover', 'none'] as const
export type ImageFit = (typeof IMAGE_FITS)[number]

export const BLINK_SPEEDS = ['slow', 'medium', 'fast'] as const
export type BlinkSpeed = (typeof BLINK_SPEEDS)[number]
/** Full on-off period per blink speed, in ms. */
export const BLINK_PERIOD_MS: Record<BlinkSpeed, number> = { slow: 2000, medium: 1000, fast: 500 }

const opts = (xs: readonly string[], label?: (x: string) => string) => xs.map(v => ({ value: v, label: label ? label(v) : v ? v.replace(/_/g, ' ') : 'Default' }))

/** Default look: the ISA-101 light stage (grey outlines, grey fills); colour is left for abnormal states. */
export const DEFAULT_STROKE = 'var(--hmi-stroke)'
export const DEFAULT_FILL = 'var(--hmi-body-mid)'
export const DEFAULT_TEXT = 'var(--hmi-stroke)'

const APPEAR = 'Appearance'
const FILL = 'Percent fill'

export const SHAPE_SCHEMA: ConfigFieldDef[] = [
  { key: 'shape', label: 'Shape', type: 'select', default: 'rect', options: opts(SHAPE_KINDS), section: APPEAR },
  { key: 'points', label: 'Points', type: 'points', default: [], section: APPEAR, hint: 'x,y pairs in the part\'s own pixels (line, polyline, polygon)' },
  { key: 'radius', label: 'Corner radius', type: 'number', default: 8, min: 0, section: APPEAR },
  { key: 'stroke', label: 'Line colour', type: 'color', default: DEFAULT_STROKE, section: APPEAR },
  { key: 'strokeWidth', label: 'Line width', type: 'number', default: 1, min: 0, max: 100, section: APPEAR },
  { key: 'dash', label: 'Line style', type: 'select', default: 'solid', options: opts(DASHES), section: APPEAR },
  { key: 'fill', label: 'Fill colour', type: 'color', default: DEFAULT_FILL, section: APPEAR, hint: '"none" for no fill' },
  { key: 'blinkStroke', label: 'Blink line colour', type: 'color', default: '', section: 'Animation', hint: 'While blinking, the line alternates with this colour (empty: the part flashes)' },
  { key: 'blinkFill', label: 'Blink fill colour', type: 'color', default: '', section: 'Animation', hint: 'While blinking, the fill alternates with this colour (empty: the part flashes)' },
  { key: 'fillPercent', label: 'Fill %', type: 'number', default: 100, min: 0, max: 100, section: FILL, hint: 'Bind to a level: 0-100 % of the inside is filled' },
  { key: 'fillDirection', label: 'Fill from', type: 'select', default: 'up', options: [
    { value: 'up', label: 'Bottom (fills up)' }, { value: 'down', label: 'Top (fills down)' },
    { value: 'right', label: 'Left (fills right)' }, { value: 'left', label: 'Right (fills left)' },
  ], section: FILL },
  { key: 'fillBackground', label: 'Unfilled colour', type: 'color', default: 'none', section: FILL },
  { key: 'rotation', label: 'Rotation °', type: 'number', default: 0, section: APPEAR },
]

export const TEXT_SCHEMA: ConfigFieldDef[] = [
  { key: 'text', label: 'Text', type: 'multiline', default: 'Text', section: APPEAR },
  { key: 'value', label: 'Value', type: 'any', default: '', section: 'Value display', hint: 'Bind to a tag or expression; shown through Format instead of Text when it has a value' },
  { key: 'format', label: 'Format', type: 'string', default: '%s', section: 'Value display', hint: 'printf style: %.1f, %d, %05.2f, %x, %s; %% for a percent sign' },
  { key: 'fontFamily', label: 'Font', type: 'select', default: '', options: opts(FONT_FAMILIES), section: APPEAR },
  { key: 'fontSize', label: 'Size', type: 'number', default: 16, min: 4, max: 400, section: APPEAR },
  { key: 'fontWeight', label: 'Weight', type: 'select', default: 'normal', options: opts(FONT_WEIGHTS), section: APPEAR },
  { key: 'italic', label: 'Italic', type: 'boolean', default: false, section: APPEAR },
  { key: 'underline', label: 'Underline', type: 'boolean', default: false, section: APPEAR },
  { key: 'align', label: 'Align', type: 'select', default: 'left', options: opts(TEXT_ALIGNS), section: APPEAR },
  { key: 'valign', label: 'Vertical', type: 'select', default: 'middle', options: opts(TEXT_VALIGNS), section: APPEAR },
  { key: 'wrap', label: 'Wrap', type: 'boolean', default: false, section: APPEAR },
  { key: 'color', label: 'Text colour', type: 'color', default: DEFAULT_TEXT, section: APPEAR },
  { key: 'background', label: 'Background', type: 'color', default: 'none', section: APPEAR },
  { key: 'blinkColor', label: 'Blink text colour', type: 'color', default: '', section: 'Animation', hint: 'While blinking, the text alternates with this colour (empty: the text flashes)' },
  { key: 'rotation', label: 'Rotation °', type: 'number', default: 0, section: APPEAR },
]

export const IMAGE_SCHEMA: ConfigFieldDef[] = [
  { key: 'image', label: 'Image', type: 'image', default: '', section: APPEAR, hint: 'Upload a bitmap to the project\'s images, or embed a data URL' },
  { key: 'fit', label: 'Scaling', type: 'select', default: 'stretch', options: [
    { value: 'stretch', label: 'Stretch to the box' }, { value: 'contain', label: 'Fit inside (keep aspect)' },
    { value: 'cover', label: 'Fill (keep aspect, crop)' }, { value: 'none', label: 'Original size' },
  ], section: APPEAR },
  { key: 'smooth', label: 'Smooth scaling', type: 'boolean', default: true, section: APPEAR, hint: 'Off: hard pixels, as on old screens' },
  { key: 'rotation', label: 'Rotation °', type: 'number', default: 0, section: APPEAR },
]

/** Animation properties every part has (any widget type). All of them can be bound. */
export const ANIMATION_PROPS: ConfigFieldDef[] = [
  { key: 'blink', label: 'Blink', type: 'boolean', default: false, section: 'Animation' },
  { key: 'blinkSpeed', label: 'Blink speed', type: 'select', default: 'medium', options: opts(BLINK_SPEEDS), section: 'Animation' },
  { key: 'disabled', label: 'Disabled', type: 'boolean', default: false, section: 'Animation', hint: 'Its click actions, slider and controls do nothing' },
  { key: 'offsetX', label: 'Move X (px)', type: 'number', default: 0, section: 'Animation' },
  { key: 'offsetY', label: 'Move Y (px)', type: 'number', default: 0, section: 'Animation' },
  { key: 'scaleX', label: 'Width ×', type: 'number', default: 1, min: 0, section: 'Animation' },
  { key: 'scaleY', label: 'Height ×', type: 'number', default: 1, min: 0, section: 'Animation' },
  { key: 'rotateBy', label: 'Rotate by °', type: 'number', default: 0, section: 'Animation' },
  { key: 'originX', label: 'Origin X (0-1)', type: 'number', default: 0.5, min: 0, max: 1, section: 'Animation', hint: 'Where size and rotation anchor: 0 left, 0.5 centre, 1 right' },
  { key: 'originY', label: 'Origin Y (0-1)', type: 'number', default: 0.5, min: 0, max: 1, section: 'Animation', hint: 'Where size and rotation anchor: 0 top, 0.5 centre, 1 bottom' },
]

export const PART_TYPES = new Set(['shape', 'text', 'image'])
export const isPart = (w: Pick<WidgetInstance, 'type'>) => PART_TYPES.has(w.type)

// ── Palette presets ──

export interface PartPreset { key: string; label: string; icon: string; type: 'shape' | 'text' | 'image'; width: number; height: number; config: Record<string, any> }

export const PART_PRESETS: PartPreset[] = [
  { key: 'shape:rect', label: 'Rectangle', icon: '▭', type: 'shape', width: 160, height: 100, config: { shape: 'rect' } },
  { key: 'shape:round_rect', label: 'Rounded rectangle', icon: '▢', type: 'shape', width: 160, height: 100, config: { shape: 'round_rect', radius: 12 } },
  { key: 'shape:ellipse', label: 'Ellipse', icon: '◯', type: 'shape', width: 120, height: 120, config: { shape: 'ellipse' } },
  { key: 'shape:line', label: 'Line', icon: '╱', type: 'shape', width: 200, height: 20, config: { shape: 'line', points: [[0, 10], [200, 10]], strokeWidth: 2 } },
  { key: 'shape:polyline', label: 'Polyline', icon: '⌇', type: 'shape', width: 200, height: 100, config: { shape: 'polyline', points: [[0, 100], [60, 20], [140, 80], [200, 0]], strokeWidth: 2 } },
  { key: 'shape:polygon', label: 'Polygon', icon: '⬠', type: 'shape', width: 160, height: 140, config: { shape: 'polygon', points: [[80, 0], [160, 55], [130, 140], [30, 140], [0, 55]] } },
  { key: 'text', label: 'Text', icon: 'A', type: 'text', width: 200, height: 40, config: { text: 'Text' } },
  { key: 'image', label: 'Image', icon: '🖼', type: 'image', width: 200, height: 150, config: {} },
]
export const PRESET_MAP: Record<string, PartPreset> = Object.fromEntries(PART_PRESETS.map(p => [p.key, p]))

// ── Points ──

export type Point = [number, number]

/** Valid points of a config (finite pairs only). */
export function pointsOf(config: Record<string, any> | undefined): Point[] {
  const ps = config?.points
  if (!Array.isArray(ps)) return []
  const out: Point[] = []
  for (const p of ps) if (Array.isArray(p) && p.length >= 2 && Number.isFinite(p[0]) && Number.isFinite(p[1])) out.push([p[0], p[1]])
  return out
}

/** "x,y x,y …" (also accepts ; or newlines between pairs). Null when malformed. */
export function parsePoints(text: string): Point[] | null {
  const parts = text.trim().split(/[\s;]+/).filter(Boolean)
  const out: Point[] = []
  for (const p of parts) {
    const m = /^(-?\d+(?:\.\d+)?),(-?\d+(?:\.\d+)?)$/.exec(p)
    if (!m) return null
    out.push([Number(m[1]), Number(m[2])])
  }
  return out
}

export const formatPoints = (ps: Point[]) => ps.map(([x, y]) => `${x},${y}`).join(' ')

const r2 = (v: number) => Math.round(v * 100) / 100

/** Points scaled from a box of `from` size to `to` (a resize keeps the drawing inside the box). */
export function scalePoints(ps: Point[], from: { width: number; height: number }, to: { width: number; height: number }): Point[] {
  const sx = from.width > 0 ? to.width / from.width : 1
  const sy = from.height > 0 ? to.height / from.height : 1
  return ps.map(([x, y]) => [r2(x * sx), r2(y * sy)])
}

/** Bounding box of points. */
export function pointsBounds(ps: Point[]): { x: number; y: number; width: number; height: number } | null {
  if (ps.length === 0) return null
  const xs = ps.map(p => p[0]), ys = ps.map(p => p[1])
  const x = Math.min(...xs), y = Math.min(...ys)
  return { x, y, width: Math.max(...xs) - x, height: Math.max(...ys) - y }
}

/**
 * Whether a resize of `w` to the given size must scale its points. A patch
 * that brings its own points (the converter, the points field) is taken as is.
 */
export const scalesPoints = (w: Pick<WidgetInstance, 'type' | 'config'>) => w.type === 'shape' && Array.isArray(w.config?.points)

// ── Strokes ──

/** SVG dash array for a line style, in multiples of the line width (GDI-like proportions). */
export function dashArray(dash: unknown, width: number): string | undefined {
  const u = Math.max(1, width)
  switch (dash) {
    case 'dash': return `${6 * u} ${3 * u}`
    case 'dot': return `${u} ${2 * u}`
    case 'dash_dot': return `${6 * u} ${2 * u} ${u} ${2 * u}`
    case 'dash_dot_dot': return `${6 * u} ${2 * u} ${u} ${2 * u} ${u} ${2 * u}`
    default: return undefined
  }
}

/** A colour value that draws nothing. */
export const isNone = (c: unknown) => c == null || c === '' || c === 'none' || c === 'transparent'

/** Percent fill clip box inside a w×h box. */
export function fillClip(pct: unknown, dir: unknown, w: number, h: number): { x: number; y: number; width: number; height: number } {
  const p = Math.max(0, Math.min(100, typeof pct === 'number' && Number.isFinite(pct) ? pct : 100)) / 100
  switch (dir) {
    case 'down': return { x: 0, y: 0, width: w, height: h * p }
    case 'right': return { x: 0, y: 0, width: w * p, height: h }
    case 'left': return { x: w * (1 - p), y: 0, width: w * p, height: h }
    default: return { x: 0, y: h * (1 - p), width: w, height: h * p }
  }
}

// ── Text ──

/** The text a text part shows: its (bound) value through the format when the value has one, else its text. */
export function displayText(c: Record<string, any>): string {
  const v = c.value
  if (v !== undefined && v !== null && v !== '') return formatValue(typeof c.format === 'string' && c.format ? c.format : '%s', v)
  return c.text == null ? '' : String(c.text)
}
