// Click actions: what a part does when an operator clicks it at runtime.
// A part's `config.actions` is a list run in order on one click (a
// momentary write acts on press and release). Tags are named by project ref
// (`device/key`), screens by id, scripts by name, so actions survive export
// and import like bindings do. Format: docs/screen-format.md#actions.
//
// No React here: the runtime (scada2/ScreenHost.tsx) supplies the effects.

export type OpenAs = 'auto' | 'replace' | 'overlay' | 'popup'
export type WriteMode = 'set' | 'reset' | 'toggle' | 'momentary' | 'value'

export type Action =
  | { do: 'open'; screen: string; as?: OpenAs; x?: number; y?: number; /** A 3D screen: the area to look at (scene3d.ts). */ area?: string }
  | { do: 'close'; screen?: string }
  | { do: 'toggle'; screen: string; as?: OpenAs; x?: number; y?: number }
  | { do: 'write'; tag: string; mode: WriteMode; value?: number; confirm?: boolean }
  | { do: 'input'; tag: string; min?: number; max?: number; decimals?: number; prompt?: string }
  | { do: 'script'; script: string; prompt?: string; maxLength?: number; confirm?: boolean }

export const ACTION_KINDS = ['open', 'close', 'toggle', 'write', 'input', 'script'] as const
export const OPEN_AS: OpenAs[] = ['auto', 'replace', 'overlay', 'popup']
export const WRITE_MODES: WriteMode[] = ['set', 'reset', 'toggle', 'momentary', 'value']
export const MAX_ACTIONS = 16
export const MAX_TEXT_LENGTH = 1024

export const ACTION_LABELS: Record<Action['do'], string> = {
  open: 'Open screen', close: 'Close screen', toggle: 'Open or close screen',
  write: 'Write a value', input: 'Enter a number', script: 'Run a script',
}

/** The actions of a config; anything that is not a list of objects with a known `do` is dropped. */
export function actionsOf(config: Record<string, any> | undefined): Action[] {
  const a = config?.actions
  if (!Array.isArray(a)) return []
  return a.filter((x): x is Action => !!x && typeof x === 'object' && (ACTION_KINDS as readonly string[]).includes(x.do)).slice(0, MAX_ACTIONS)
}

export const hasActions = (config: Record<string, any> | undefined) => actionsOf(config).length > 0

/** Whether the actions write (need the operate permission). */
export const writes = (actions: Action[]) => actions.some(a => a.do === 'write' || a.do === 'input' || a.do === 'script')

/** A momentary write acts on press and release instead of on click. */
export const momentaryOf = (actions: Action[]) => actions.filter((a): a is Extract<Action, { do: 'write' }> => a.do === 'write' && a.mode === 'momentary')

/** Tag refs the actions name. */
export function actionRefs(config: Record<string, any> | undefined): string[] {
  const out = new Set<string>()
  for (const a of actionsOf(config)) if ((a.do === 'write' || a.do === 'input') && typeof a.tag === 'string' && a.tag) out.add(a.tag)
  const s = config?.slider
  if (s && typeof s === 'object' && typeof s.tag === 'string' && s.tag) out.add(s.tag)
  return [...out]
}

/** Problems of one action, for the editor. Empty means fine. */
export function actionErrors(a: Action, known: { tags: { has: (r: string) => boolean }; screens?: { has: (id: string) => boolean }; scripts?: { has: (n: string) => boolean } }): string[] {
  const errs: string[] = []
  switch (a.do) {
    case 'open': case 'toggle':
      if (!a.screen) errs.push('Pick a screen')
      else if (known.screens && !known.screens.has(a.screen)) errs.push(`Unknown screen ${a.screen}`)
      if (a.as && !OPEN_AS.includes(a.as)) errs.push(`Open as: ${a.as}?`)
      break
    case 'close':
      if (a.screen && known.screens && !known.screens.has(a.screen)) errs.push(`Unknown screen ${a.screen}`)
      break
    case 'write':
      if (!a.tag) errs.push('Pick a tag')
      else if (!known.tags.has(a.tag)) errs.push(`Unknown tag ${a.tag}`)
      if (!WRITE_MODES.includes(a.mode)) errs.push(`Mode: ${a.mode}?`)
      if (a.mode === 'value' && (typeof a.value !== 'number' || !Number.isFinite(a.value))) errs.push('Give the value to write')
      break
    case 'input':
      if (!a.tag) errs.push('Pick a tag')
      else if (!known.tags.has(a.tag)) errs.push(`Unknown tag ${a.tag}`)
      if (a.min != null && a.max != null && a.min > a.max) errs.push('Min is above max')
      break
    case 'script':
      if (!a.script) errs.push('Pick a script')
      else if (known.scripts && !known.scripts.has(a.script)) errs.push(`Unknown script ${a.script}`)
      break
  }
  return errs
}

/**
 * The value a write action writes, given the tag's current value. `pressed`
 * is the momentary phase: true on press, false on release. Null: nothing to
 * write (a toggle of a tag with no value yet).
 */
export function writeValue(a: Extract<Action, { do: 'write' }>, current: number | null, pressed = true): number | null {
  const on = typeof a.value === 'number' && Number.isFinite(a.value) ? a.value : 1
  switch (a.mode) {
    case 'set': return on
    case 'reset': return 0
    case 'value': return typeof a.value === 'number' && Number.isFinite(a.value) ? a.value : null
    case 'momentary': return pressed ? on : 0
    case 'toggle': return current == null ? null : current !== 0 ? 0 : on
  }
}

/** Check a number typed into an input action. Returns the value to write, or the problem. */
export function checkEntry(a: Extract<Action, { do: 'input' }>, text: string): { value: number } | { error: string } {
  const t = text.trim().replace(',', '.')
  if (!t) return { error: 'Type a number' }
  const v = Number(t)
  if (!Number.isFinite(v)) return { error: `"${text}" is not a number` }
  if (a.min != null && v < a.min) return { error: `At least ${a.min}` }
  if (a.max != null && v > a.max) return { error: `At most ${a.max}` }
  const d = a.decimals
  return { value: d != null && d >= 0 && d <= 10 ? Math.round(v * 10 ** d) / 10 ** d : v }
}

/** Rewrite the tag refs of actions and the slider (tag rename). Returns a new config, or the same one when nothing changed. */
export function renameActionRefs(config: Record<string, any>, f: (ref: string) => string | null): Record<string, any> {
  let changed = false
  const actions = Array.isArray(config.actions) ? config.actions.map((a: any) => {
    if (a && (a.do === 'write' || a.do === 'input') && typeof a.tag === 'string') {
      const n = f(a.tag)
      if (n && n !== a.tag) { changed = true; return { ...a, tag: n } }
    }
    return a
  }) : config.actions
  let slider = config.slider
  if (slider && typeof slider.tag === 'string') {
    const n = f(slider.tag)
    if (n && n !== slider.tag) { changed = true; slider = { ...slider, tag: n } }
  }
  return changed ? { ...config, actions, slider } : config
}

// ── Slider ──

export interface Slider {
  tag: string
  axis: 'x' | 'y'
  /** Tag value at the start position and at the end. */
  min: number
  max: number
  /** Pixels from the start to the end along the axis (negative: left or up). */
  travel: number
}

export function sliderOf(config: Record<string, any> | undefined): Slider | null {
  const s = config?.slider
  if (!s || typeof s !== 'object' || typeof s.tag !== 'string' || !s.tag) return null
  const n = (v: unknown, d: number) => (typeof v === 'number' && Number.isFinite(v) ? v : d)
  const min = n(s.min, 0), max = n(s.max, 100), travel = n(s.travel, 100)
  if (min === max || travel === 0) return null
  return { tag: s.tag, axis: s.axis === 'y' ? 'y' : 'x', min, max, travel }
}

/** Offset in px along the axis for a value (clamped to the travel). */
export function sliderOffset(s: Slider, value: number | null): number {
  if (value == null || !Number.isFinite(value)) return 0
  const f = Math.max(0, Math.min(1, (value - s.min) / (s.max - s.min)))
  return f * s.travel
}

/** Value for an offset in px along the axis (clamped to min..max). */
export function sliderValue(s: Slider, offset: number): number {
  const f = Math.max(0, Math.min(1, offset / s.travel))
  return s.min + f * (s.max - s.min)
}
