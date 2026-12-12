// Screen settings: the kind of screen (replace, overlay, popup), its design
// size, where a popup opens and how it closes. They travel as one extra row of
// the screen's 2D layout, `equipment_type: "screen"` with the fixed id
// `__screen`, so they are versioned, published, diffed, exported and edited
// together with the parts (docs/screen-format.md). A screen without the row is
// a replace screen of 1920 × 1080, as every screen was before.
//
// No React here.

import type { WidgetInstance } from './widgets/types'

export const SCREEN_ROW_ID = '__screen'
export const SCREEN_ROW_TYPE = 'screen'

export type ScreenKind = 'replace' | 'overlay' | 'popup'
export type ScreenScale = 'fit' | 'stretch' | 'none'

export const SCREEN_KINDS: ScreenKind[] = ['replace', 'overlay', 'popup']
export const SCREEN_SCALES: ScreenScale[] = ['fit', 'stretch', 'none']

export interface ScreenSettings {
  kind: ScreenKind
  /** Where an overlay or popup opens, in the stage units of the screen it opens over. */
  x: number
  y: number
  /** Design size: the stage the parts are drawn on. */
  width: number
  height: number
  /** Popup: a backdrop stops clicks on everything under it until it closes. */
  modal: boolean
  /** Overlay and popup: a title bar with a close button. */
  titleBar: boolean
  /** Title bar text; empty: the screen's name. */
  title: string
  /** Popup: a click outside it closes it (not with `modal`). */
  closeOnOutside: boolean
  /** Stage colour; empty: the theme's stage colour. */
  background: string
  /** How a replace screen fills the window: keep its aspect (`fit`), fill it (`stretch`), or 1:1 (`none`). */
  scale: ScreenScale
}

/** Overlays and popups open from actions over a main screen; they are not screen tabs. */
export const isPopupKind = (kind: string | undefined) => kind === 'overlay' || kind === 'popup'

export const DEFAULT_STAGE = { width: 1920, height: 1080 }
export const MIN_STAGE = 40
export const MAX_STAGE = 7680

export const DEFAULT_SCREEN: ScreenSettings = {
  kind: 'replace', x: 0, y: 0, width: DEFAULT_STAGE.width, height: DEFAULT_STAGE.height,
  modal: false, titleBar: true, title: '', closeOnOutside: false, background: '', scale: 'fit',
}

export const isScreenRow = (w: Pick<WidgetInstance, 'id' | 'type'>) => w.type === SCREEN_ROW_TYPE || w.id === SCREEN_ROW_ID

/** The parts drawn on the stage: every row except the screen settings. */
export function stageWidgets<T extends Pick<WidgetInstance, 'id' | 'type'>>(widgets: T[]): T[] {
  return widgets.some(isScreenRow) ? widgets.filter(w => !isScreenRow(w)) : widgets
}

const num = (v: unknown, d: number) => (typeof v === 'number' && Number.isFinite(v) ? v : d)
const clampSize = (v: number) => Math.max(MIN_STAGE, Math.min(MAX_STAGE, Math.round(v)))

/** Settings from a screen row (or the defaults when there is none). Unknown values fall back to the default. */
export function settingsOfRow(row: Pick<WidgetInstance, 'x' | 'y' | 'width' | 'height' | 'config'> | undefined): ScreenSettings {
  if (!row) return DEFAULT_SCREEN
  const c = row.config ?? {}
  const kind: ScreenKind = SCREEN_KINDS.includes(c.kind) ? c.kind : 'replace'
  return {
    kind,
    x: Math.round(num(row.x, 0)),
    y: Math.round(num(row.y, 0)),
    width: clampSize(num(row.width, DEFAULT_STAGE.width)),
    height: clampSize(num(row.height, DEFAULT_STAGE.height)),
    modal: c.modal === true,
    titleBar: c.titleBar !== false,
    title: typeof c.title === 'string' ? c.title : '',
    closeOnOutside: c.closeOnOutside === true,
    background: typeof c.background === 'string' ? c.background : '',
    scale: SCREEN_SCALES.includes(c.scale) ? c.scale : 'fit',
  }
}

export function screenSettings(widgets: WidgetInstance[]): ScreenSettings {
  return settingsOfRow(widgets.find(isScreenRow))
}

/** Design size of a layout. */
export function stageSize(widgets: WidgetInstance[]): { w: number; h: number } {
  const s = screenSettings(widgets)
  return { w: s.width, h: s.height }
}

/** The row that stores `s`. Defaults are left out of the config, so the row stays short. */
export function screenRow(s: ScreenSettings): WidgetInstance {
  const config: Record<string, any> = { kind: s.kind }
  if (s.modal) config.modal = true
  if (!s.titleBar) config.titleBar = false
  if (s.title) config.title = s.title
  if (s.closeOnOutside) config.closeOnOutside = true
  if (s.background) config.background = s.background
  if (s.scale !== 'fit') config.scale = s.scale
  return {
    id: SCREEN_ROW_ID, type: SCREEN_ROW_TYPE as WidgetInstance['type'], sensorId: null, sensorIds: [],
    x: s.x, y: s.y, width: clampSize(s.width), height: clampSize(s.height), config,
  }
}

/** Whether settings equal the defaults (a screen then needs no row). */
export const isDefaultScreen = (s: ScreenSettings) => JSON.stringify(screenRow(s)) === JSON.stringify(screenRow(DEFAULT_SCREEN))

/** Stage scale for a viewport: `fit` keeps the aspect, `stretch` gives separate x and y factors, `none` is 1. */
export function stageScale(mode: ScreenScale, vw: number, vh: number, sw: number, sh: number, pad = 0): { sx: number; sy: number } {
  if (vw <= 0 || vh <= 0) return { sx: 1, sy: 1 }
  if (mode === 'none') return { sx: 1, sy: 1 }
  const fx = Math.max(0.05, (vw - pad) / sw)
  const fy = Math.max(0.05, (vh - pad) / sh)
  if (mode === 'stretch') return { sx: fx, sy: fy }
  const f = Math.min(fx, fy)
  return { sx: f, sy: f }
}
