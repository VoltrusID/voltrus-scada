// 3D screens: a screen whose settings row says `view: "3d"` is a 3D plant
// layout. Its other rows are not drawn on a 2D stage; each is one thing in the
// 3D scene, in metres on the plant floor:
//
//   model3d  a piece of equipment (procedural model, see MODEL_KINDS)
//   pipe3d   a pipe run through 3D points, animated while it flows
//   area3d   a floor area: a painted pad, a camera preset and a link to its 2D screen
//   kpi3d    a key figure shown over the scene
//
// The rows travel like every other screen row (versions, publish, project
// file, tag renames), and use the same `config.bindings` and `config.actions`
// as 2D parts, so a model opens the same faceplate popup as its 2D drawing.
// Format: docs/screen-format.md#3d-screens.
//
// No React here.

import { applyBindings, bindingRefs, bindingsOf, type PropType } from '../designer/bindings.ts'
import { formatValue } from './format.ts'

export const SCREEN_VIEWS = ['2d', '3d']
export const SCENE_ROW_TYPES = ['model3d', 'pipe3d', 'area3d', 'kpi3d']
export const MODEL_KINDS = ['tank', 'crystalliser', 'vessel_h', 'silo', 'column', 'filter_press', 'leaf_filter', 'heat_exchanger', 'plate_exchanger', 'pump', 'compressor', 'condenser', 'cooling_tower', 'boiler', 'filler', 'cabinet', 'box']
export const MODEL_STATES = ['running', 'stopped', 'fault', 'idle', 'stale']
export const TANK_BOTTOMS = ['flat', 'dish', 'cone']
export const MAX_PIPE_POINTS = 64

export type ModelKind = (typeof MODEL_KINDS)[number]
export type ModelState = 'running' | 'stopped' | 'fault' | 'idle' | 'stale'
export type Vec3 = [number, number, number]

export interface Camera { pos: Vec3; target: Vec3 }

/** Rows as the client loads them (WidgetInstance-like). */
export interface SceneRow {
  id: string
  type: string
  sensorId: number | null
  sensorIds: number[]
  x: number
  y: number
  width: number
  height: number
  config: Record<string, any>
}

export interface SceneModel {
  id: string
  row: SceneRow
  kind: ModelKind
  /** Footprint centre on the floor (x east, z south) and size, in metres. */
  x: number
  z: number
  w: number
  d: number
  h: number
  /** Base elevation (m): equipment on a platform or a rack. */
  elev: number
  /** Turn about the vertical axis, radians. */
  rot: number
}

export interface ScenePipe { id: string; row: SceneRow; points: Vec3[]; size: number; color: string }
export interface SceneArea { id: string; row: SceneRow; title: string; subtitle: string; x: number; z: number; w: number; d: number; camera: Camera; screen: string }
export interface SceneKpi { id: string; row: SceneRow }

export interface Scene {
  title: string
  camera: Camera
  models: SceneModel[]
  pipes: ScenePipe[]
  areas: SceneArea[]
  kpis: SceneKpi[]
  /** Value labels show within this distance of the camera (m). */
  labelRange: number
  /** The 2D screen of the whole plant, when there is one. */
  screen: string
  bounds: { cx: number; cz: number; sx: number; sz: number; top: number }
}

const SCREEN_ROW = '__screen'
const isScreenRow = (r: { id: string; type: string }) => r.type === 'screen' || r.id === SCREEN_ROW
const num = (v: unknown, d: number) => (typeof v === 'number' && Number.isFinite(v) ? v : d)
const str = (v: unknown, d = '') => (typeof v === 'string' ? v : d)

/** Whether a layout (its rows) is a 3D screen. */
export function isSceneLayout(rows: { id: string; type: string; config?: Record<string, any> }[]): boolean {
  return rows.some(r => isScreenRow(r) && r.config?.view === '3d')
}

/** A 2D screen's link to its place in a 3D screen (`__screen` config `scene3d`). */
export function sceneLink(rows: { id: string; type: string; config?: Record<string, any> }[]): { screen: string; area: string } | null {
  const c = rows.find(isScreenRow)?.config?.scene3d
  if (!c || typeof c !== 'object' || typeof c.screen !== 'string' || !c.screen) return null
  return { screen: c.screen, area: str(c.area) }
}

const vec3 = (v: unknown): Vec3 | null =>
  Array.isArray(v) && v.length === 3 && v.every(x => typeof x === 'number' && Number.isFinite(x)) ? [v[0], v[1], v[2]] : null

export function cameraOf(v: unknown): Camera | null {
  if (!v || typeof v !== 'object') return null
  const c = v as Record<string, unknown>
  const pos = vec3(c.pos), target = vec3(c.target)
  return pos && target ? { pos, target } : null
}

/** Height a model gets when its row gives none (m). */
export function defaultHeight(kind: string, w: number, d: number): number {
  const s = Math.min(w, d)
  switch (kind) {
    case 'tank': case 'crystalliser': return Math.max(2, s * 1.9)
    case 'silo': return Math.max(4, s * 3)
    case 'column': return Math.max(8, s * 6)
    case 'leaf_filter': return Math.max(2.5, s * 2.2)
    case 'vessel_h': return Math.max(1, s * 1.05)
    case 'filter_press': return Math.max(1.6, d * 1.1)
    case 'heat_exchanger': return Math.max(0.8, s * 1.1)
    case 'plate_exchanger': return Math.max(1.4, s * 1.6)
    case 'pump': return Math.max(0.6, s * 0.8)
    case 'compressor': return Math.max(1.2, s * 0.9)
    case 'condenser': return Math.max(2.5, s * 1.1)
    case 'cooling_tower': return Math.max(3, s * 1.2)
    case 'boiler': return Math.max(2.5, s * 1.2)
    case 'filler': return 2.2
    case 'cabinet': return 2.1
    default: return Math.max(1, s)
  }
}

/** A camera that frames a floor rectangle from the south, looking a little down. */
export function frameCamera(cx: number, cz: number, sx: number, sz: number, top = 4): Camera {
  const dist = Math.max(sx * 0.95, sz * 1.5, top * 2.2, 10)
  return { pos: [cx + dist * 0.28, dist * 0.62 + top * 0.3, cz + dist * 0.92], target: [cx, Math.min(top * 0.3, 3), cz] }
}

/** The scene of a 3D screen's rows. Rows of unknown types are skipped. */
export function sceneOf(rows: SceneRow[], fallbackTitle = '3D plant'): Scene {
  const screen = rows.find(isScreenRow)
  const models: SceneModel[] = []
  const pipes: ScenePipe[] = []
  const areas: SceneArea[] = []
  const kpis: SceneKpi[] = []
  for (const r of rows) {
    if (isScreenRow(r)) continue
    const c = r.config ?? {}
    if (r.type === 'model3d') {
      const kind = (MODEL_KINDS as string[]).includes(c.model) ? c.model as ModelKind : 'box'
      const w = Math.max(0.1, num(r.width, 1)), d = Math.max(0.1, num(r.height, 1))
      models.push({
        id: r.id, row: r, kind, x: num(r.x, 0), z: num(r.y, 0), w, d,
        h: Math.max(0.1, num(c.h, defaultHeight(kind, w, d))), elev: num(c.elev, 0), rot: (num(c.rot, 0) * Math.PI) / 180,
      })
    } else if (r.type === 'pipe3d') {
      const pts = Array.isArray(c.points) ? c.points.map(vec3).filter((p: Vec3 | null): p is Vec3 => p != null).slice(0, MAX_PIPE_POINTS) : []
      if (pts.length >= 2) pipes.push({ id: r.id, row: r, points: pts, size: Math.max(0.02, num(c.size, 0.15)), color: str(c.color, '#4f86c6') })
    } else if (r.type === 'area3d') {
      const x = num(r.x, 0), z = num(r.y, 0), w = Math.max(1, num(r.width, 10)), d = Math.max(1, num(r.height, 10))
      areas.push({
        id: r.id, row: r, title: str(c.title, r.id), subtitle: str(c.subtitle), x, z, w, d,
        camera: cameraOf(c.camera) ?? frameCamera(x, z, w, d), screen: str(c.screen),
      })
    } else if (r.type === 'kpi3d') {
      kpis.push({ id: r.id, row: r })
    }
  }
  let x0 = Infinity, x1 = -Infinity, z0 = Infinity, z1 = -Infinity, top = 0
  for (const m of models) {
    x0 = Math.min(x0, m.x - m.w / 2); x1 = Math.max(x1, m.x + m.w / 2)
    z0 = Math.min(z0, m.z - m.d / 2); z1 = Math.max(z1, m.z + m.d / 2)
    top = Math.max(top, m.elev + m.h)
  }
  for (const a of areas) {
    x0 = Math.min(x0, a.x - a.w / 2); x1 = Math.max(x1, a.x + a.w / 2)
    z0 = Math.min(z0, a.z - a.d / 2); z1 = Math.max(z1, a.z + a.d / 2)
  }
  const bounds = Number.isFinite(x0) ? { cx: (x0 + x1) / 2, cz: (z0 + z1) / 2, sx: x1 - x0, sz: z1 - z0, top } : { cx: 0, cz: 0, sx: 20, sz: 20, top: 4 }
  const sc = screen?.config ?? {}
  return {
    title: str(sc.title, fallbackTitle) || fallbackTitle,
    camera: cameraOf(sc.camera) ?? frameCamera(bounds.cx, bounds.cz, bounds.sx, bounds.sz, bounds.top),
    models, pipes, areas, kpis, bounds,
    labelRange: Math.max(5, num(sc.labelRange, Math.max(60, Math.max(bounds.sx, bounds.sz) * 1.6))),
    screen: str(sc.screen),
  }
}

// ── Live state ──

/** Property types of 3D rows, for bindings. */
export const SCENE_PROP_TYPES: Record<string, PropType> = {
  label: 'string', state: 'string', alarm: 'string', level: 'number', color: 'color',
  value: 'any', value2: 'any', flow: 'boolean', visible: 'boolean', open: 'number', speed: 'number',
}

export interface ModelLive {
  state: ModelState
  /** 0..1, or null for no level. */
  level: number | null
  alarm: 'crit' | 'warn' | null
  label: string
  value: string
  value2: string
  /** Product colour of the contents. */
  color: string
  /** 0..1: how far a moving part is open (filter press plates, a valve). */
  open: number
  visible: boolean
}

export type StatusOf = (sensorId: number) => string | undefined

const show = (v: unknown, fmt: unknown): string => {
  if (v == null || v === '') return ''
  if (typeof fmt === 'string' && fmt) return formatValue(fmt, v as any)
  if (typeof v === 'number') return String(Math.round(v * 100) / 100)
  return String(v)
}

/**
 * What a model shows now. `read` gives tag values by ref; `statusOf` the live
 * alarm status of the row's own tags (`sensors`), so a model is highlighted
 * when any of its tags is in alarm, without an alarm binding.
 */
export function modelLive(row: SceneRow, read: (ref: string) => number | null, statusOf?: StatusOf): ModelLive {
  const c = applyBindings(row.config ?? {}, read, SCENE_PROP_TYPES)
  let state: ModelState = (MODEL_STATES as string[]).includes(c.state) ? c.state : 'idle'
  // A bound state whose tags have no value yet is unknown (stale), not stopped.
  const sb = bindingsOf(row.config).state
  if (sb && bindingRefs({ bindings: { state: sb } }).some(r => read(r) == null)) state = 'stale'
  let alarm: ModelLive['alarm'] = c.alarm === 'crit' || c.alarm === 'warn' ? c.alarm : null
  if (!alarm && statusOf) {
    for (const id of row.sensorIds ?? []) {
      const s = statusOf(id)
      if (s === 'crit') { alarm = 'crit'; break }
      if (s === 'warn') alarm = 'warn'
    }
  }
  const lv = typeof c.level === 'number' && Number.isFinite(c.level) ? Math.max(0, Math.min(1, c.level / 100)) : null
  return {
    state, alarm, level: lv,
    label: str(c.label),
    value: show(c.value, c.format),
    value2: show(c.value2, c.format2),
    color: str(c.color, '#c9ab5a') || '#c9ab5a',
    open: Math.max(0, Math.min(1, num(c.open, 0))),
    visible: c.visible !== false,
  }
}

/** Whether a pipe shows flow now (fixed `flow: true`, or its bound value), and the colour of what flows. */
export function pipeLive(row: SceneRow, read: (ref: string) => number | null): { flow: boolean; color: string } {
  const c = applyBindings(row.config ?? {}, read, SCENE_PROP_TYPES)
  return { flow: c.flow === true, color: str(c.color, '#4f86c6') || '#4f86c6' }
}

/** A key figure's label and text now. */
export function kpiLive(row: SceneRow, read: (ref: string) => number | null): { label: string; value: string; unit: string } {
  const c = applyBindings(row.config ?? {}, read, SCENE_PROP_TYPES)
  return { label: str(c.label, row.id), value: show(c.value, c.format) || '----', unit: str(c.unit) }
}

// ── Checks (keep equal to src/screen_parts.rs) ──

/** Problems in a 3D row's config, for imports and the editor. Empty means fine. */
export function sceneRowErrors(type: string, config: Record<string, any>): string[] {
  const errs: string[] = []
  if (type === 'model3d') {
    if (config.model != null && !(MODEL_KINDS as string[]).includes(config.model)) errs.push(`model: ${config.model} is not one of ${MODEL_KINDS.join(', ')}`)
    if (config.bottom != null && !TANK_BOTTOMS.includes(config.bottom)) errs.push(`bottom: ${config.bottom} is not one of ${TANK_BOTTOMS.join(', ')}`)
    for (const k of ['h', 'elev', 'rot', 'count']) if (config[k] != null && !(typeof config[k] === 'number' && Number.isFinite(config[k]))) errs.push(`${k} must be a number`)
  } else if (type === 'pipe3d') {
    const p = config.points
    if (!Array.isArray(p) || p.length < 2) errs.push('points: a pipe needs at least 2 points [x, y, z]')
    else if (p.length > MAX_PIPE_POINTS) errs.push(`points: more than ${MAX_PIPE_POINTS}`)
    else if (!p.every(x => vec3(x))) errs.push('points: a point is [x, y, z] with three numbers')
  } else if (type === 'area3d') {
    if (config.camera != null && !cameraOf(config.camera)) errs.push('camera: { pos: [x, y, z], target: [x, y, z] }')
  }
  return errs
}
