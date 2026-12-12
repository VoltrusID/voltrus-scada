import React, { useEffect, useMemo, useRef, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import type { Screen, SensorConfig } from '../types'
import type { WidgetInstance } from '../scada2/widgets/types'
import { NumberInput } from '../scada2/ScadaInspector'
import {
  ACTION_KINDS, ACTION_LABELS, OPEN_AS, WRITE_MODES, actionErrors, actionsOf, sliderOf, type Action,
} from '../scada2/actions'
import { SCREEN_KINDS, SCREEN_SCALES, type ScreenSettings } from '../scada2/screen'
import { formatPoints, parsePoints, pointsOf } from '../scada2/parts'
import { imageSrc } from '../scada2/widgets/ImageWidget'
import { listScripts } from '../api/scripts'
import { fetchJson, fetchOk } from '../queries/fetch'
import { toast } from '../components/Toast'
import { refsById } from './bindings'
import type { Patch } from './model'
import { D, GridSection, PropRow, SmallBtn, input, mono } from './ui'

// Property editors for the screen parts (docs/screen-format.md): the screen
// settings, click actions, the slider, points and images.

// ── Screen settings ──

const SIZES: [number, number][] = [[1920, 1080], [1920, 1200], [1680, 1050], [1366, 768], [1280, 1024], [1280, 720], [1024, 768], [800, 600], [640, 480], [400, 300]]

export function ScreenSettingsSection({ s, onChange }: { s: ScreenSettings; onChange: (next: Partial<ScreenSettings>, coalesce?: string) => void }) {
  const preset = SIZES.find(([w, h]) => w === s.width && h === s.height)
  const over = s.kind !== 'replace'
  return (
    <GridSection title="Screen settings">
      <PropRow label="Kind" testId="designer-screen-kind" title="Replace: fills the window. Overlay: opens over the current screen. Popup: opens on top of everything, optionally modal.">
        <select value={s.kind} style={input} aria-label="Screen kind" onChange={e => onChange({ kind: e.target.value as ScreenSettings['kind'] })}>
          {SCREEN_KINDS.map(k => <option key={k} value={k}>{k === 'replace' ? 'Replace (full screen)' : k === 'overlay' ? 'Overlay' : 'Popup'}</option>)}
        </select>
      </PropRow>
      <PropRow label="Design size" testId="designer-screen-size">
        <select value={preset ? `${preset[0]}x${preset[1]}` : ''} style={input} aria-label="Design size"
          onChange={e => { const [w, h] = e.target.value.split('x').map(Number); if (w && h) onChange({ width: w, height: h }) }}>
          {!preset && <option value="">{s.width} × {s.height}</option>}
          {SIZES.map(([w, h]) => <option key={`${w}x${h}`} value={`${w}x${h}`}>{w} × {h}</option>)}
        </select>
      </PropRow>
      <PropRow label="Width"><NumberInput value={s.width} step={10} onCommit={v => onChange({ width: Math.round(v) })} /></PropRow>
      <PropRow label="Height"><NumberInput value={s.height} step={10} onCommit={v => onChange({ height: Math.round(v) })} /></PropRow>
      {s.kind === 'replace' && (
        <PropRow label="Scaling" title="How the screen fills the window at runtime">
          <select value={s.scale} style={input} aria-label="Scaling" onChange={e => onChange({ scale: e.target.value as ScreenSettings['scale'] })}>
            {SCREEN_SCALES.map(k => <option key={k} value={k}>{k === 'fit' ? 'Fit (keep aspect)' : k === 'stretch' ? 'Stretch to the window' : 'None (1:1, scroll)'}</option>)}
          </select>
        </PropRow>
      )}
      {over && (
        <>
          <PropRow label="Opens at X" title="Position over the screen it opens on, in that screen's units"><NumberInput value={s.x} step={10} onCommit={v => onChange({ x: Math.round(v) })} /></PropRow>
          <PropRow label="Opens at Y"><NumberInput value={s.y} step={10} onCommit={v => onChange({ y: Math.round(v) })} /></PropRow>
          <PropRow label="Title bar" title="A title bar with a close button">
            <input type="checkbox" checked={s.titleBar} onChange={e => onChange({ titleBar: e.target.checked })} aria-label="Title bar" />
          </PropRow>
          {s.titleBar && (
            <PropRow label="Title"><input value={s.title} placeholder="Screen name" style={input} onChange={e => onChange({ title: e.target.value }, 'screen:title')} aria-label="Title" /></PropRow>
          )}
        </>
      )}
      {s.kind === 'popup' && (
        <>
          <PropRow label="Modal" title="Nothing under the popup takes clicks until it closes">
            <input type="checkbox" checked={s.modal} onChange={e => onChange({ modal: e.target.checked })} aria-label="Modal" data-testid="designer-screen-modal" />
          </PropRow>
          {!s.modal && (
            <PropRow label="Click outside closes">
              <input type="checkbox" checked={s.closeOnOutside} onChange={e => onChange({ closeOnOutside: e.target.checked })} aria-label="Click outside closes" />
            </PropRow>
          )}
        </>
      )}
      <PropRow label="Background" title="Stage colour; empty: the theme's">
        <div style={{ display: 'flex', gap: 4, alignItems: 'center', width: '100%' }}>
          <input type="color" value={/^#[0-9a-f]{6}$/i.test(s.background) ? s.background : '#dfe2e6'} onChange={e => onChange({ background: e.target.value }, 'screen:bg')}
            style={{ width: 22, height: 20, border: 'none', background: 'none', padding: 0, cursor: 'pointer', flexShrink: 0 }} aria-label="Background colour" />
          <input value={s.background} placeholder="Theme" style={input} onChange={e => onChange({ background: e.target.value }, 'screen:bg')} />
        </div>
      </PropRow>
    </GridSection>
  )
}

// ── Click actions ──

function useScripts(enabled: boolean) {
  return useQuery({ queryKey: ['scripts', 'names'], queryFn: listScripts, enabled, staleTime: 30_000 })
}

/** Tag picker by project ref (actions name tags the way bindings do). */
function RefPicker({ sensors, value, onChange }: { sensors: SensorConfig[]; value: string; onChange: (ref: string) => void }) {
  const refs = useMemo(() => refsById(sensors), [sensors])
  const opts = useMemo(() => [...refs.entries()].map(([id, ref]) => ({ id, ref, s: sensors.find(x => x.id === id) })).sort((a, b) => a.ref.localeCompare(b.ref)), [refs, sensors])
  return (
    <select value={value} style={input} aria-label="Tag" onChange={e => onChange(e.target.value)}>
      <option value="">Pick a tag</option>
      {value && !opts.some(o => o.ref === value) && <option value={value}>{value} (unknown)</option>}
      {opts.map(o => <option key={o.id} value={o.ref}>{o.ref}{o.s?.name && o.s.name !== o.s.key ? ` · ${o.s.name}` : ''}</option>)}
    </select>
  )
}

const optNum = (v: number | undefined) => (v == null ? '' : String(v))
const toOptNum = (t: string) => (t.trim() === '' || !Number.isFinite(Number(t)) ? undefined : Number(t))

function OptNumber({ value, onChange, placeholder, label }: { value: number | undefined; onChange: (v: number | undefined) => void; placeholder?: string; label: string }) {
  const [text, setText] = useState(optNum(value))
  useEffect(() => { setText(optNum(value)) }, [value])
  return <input value={text} placeholder={placeholder} aria-label={label} style={input} inputMode="decimal"
    onChange={e => setText(e.target.value)} onBlur={() => onChange(toOptNum(text))} onKeyDown={e => { if (e.key === 'Enter') onChange(toOptNum(text)) }} />
}

function defaultAction(kind: Action['do'], screens: Screen[]): Action {
  switch (kind) {
    case 'open': return { do: 'open', screen: screens[0]?.id ?? '', as: 'auto' }
    case 'toggle': return { do: 'toggle', screen: screens[0]?.id ?? '', as: 'popup' }
    case 'close': return { do: 'close' }
    case 'write': return { do: 'write', tag: '', mode: 'set', value: 1 }
    case 'input': return { do: 'input', tag: '' }
    case 'script': return { do: 'script', script: '' }
  }
}

export function ActionsSection({ w, sensors, screens, screenId, onPatch }: {
  w: WidgetInstance; sensors: SensorConfig[]; screens: Screen[]; screenId: string; onPatch: (p: Record<string, Patch>, coalesce?: string) => void
}) {
  const actions = actionsOf(w.config)
  const needsScripts = actions.some(a => a.do === 'script')
  const scripts = useScripts(needsScripts)
  const refs = useMemo(() => new Set(refsById(sensors).values()), [sensors])
  const screenIds = useMemo(() => new Set(screens.map(s => s.id)), [screens])
  const scriptNames = useMemo(() => (scripts.data ? new Set(scripts.data.map(s => s.name)) : undefined), [scripts.data])
  const set = (next: Action[], coalesce?: string) => onPatch({ [w.id]: { config: { actions: next.length ? next : undefined } } }, coalesce)
  const upd = (i: number, a: Action, coalesce?: string) => set(actions.map((x, j) => (j === i ? a : x)), coalesce)
  const [adding, setAdding] = useState<Action['do']>('open')
  const others = screens.filter(s => s.id !== screenId)
  return (
    <GridSection title={`Click actions${actions.length ? ` (${actions.length})` : ''}`}>
      <div data-testid="designer-actions" style={{ padding: '4px 6px 6px 10px', display: 'flex', flexDirection: 'column', gap: 6 }}>
        {actions.length === 0 && <div style={{ fontSize: D.small, color: 'var(--text-muted)' }}>Nothing happens on a click. Add what an operator's click does: open a screen, write a value, run a script.</div>}
        {actions.map((a, i) => {
          const errs = actionErrors(a, { tags: refs, screens: screenIds, scripts: scriptNames })
          const key = `${w.id}:action${i}`
          return (
            <div key={i} data-testid={`designer-action-${i}`} style={{ border: `1px solid ${errs.length ? 'color-mix(in srgb, var(--crit) 50%, transparent)' : D.line}`, borderRadius: 3, padding: 6, display: 'flex', flexDirection: 'column', gap: 4 }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 4 }}>
                <span style={{ ...mono, color: 'var(--text-muted)' }}>{i + 1}.</span>
                <span style={{ flex: 1, fontSize: D.font, fontWeight: 600 }}>{ACTION_LABELS[a.do]}</span>
                <SmallBtn title="Earlier" disabled={i === 0} onClick={() => { const n = [...actions]; [n[i - 1], n[i]] = [n[i], n[i - 1]]; set(n) }}>↑</SmallBtn>
                <SmallBtn title="Remove" danger onClick={() => set(actions.filter((_, j) => j !== i))}>×</SmallBtn>
              </div>
              {(a.do === 'open' || a.do === 'toggle') && (
                <>
                  <Row label="Screen">
                    <select value={a.screen} style={input} aria-label="Screen" onChange={e => upd(i, { ...a, screen: e.target.value })}>
                      <option value="">Pick a screen</option>
                      {a.screen && !screenIds.has(a.screen) && <option value={a.screen}>{a.screen} (unknown)</option>}
                      {others.map(s => <option key={s.id} value={s.id}>{s.name}</option>)}
                    </select>
                  </Row>
                  <Row label="Open as">
                    <select value={a.as ?? 'auto'} style={input} aria-label="Open as" onChange={e => upd(i, { ...a, as: e.target.value as typeof a.as })}>
                      {OPEN_AS.map(k => <option key={k} value={k}>{k === 'auto' ? 'Its own kind' : k}</option>)}
                    </select>
                  </Row>
                  {a.as !== 'replace' && (
                    <Row label="At X, Y" title="Empty: where the screen's own settings put it">
                      <OptNumber value={a.x} label="X" placeholder="own" onChange={v => upd(i, { ...a, x: v })} />
                      <OptNumber value={a.y} label="Y" placeholder="own" onChange={v => upd(i, { ...a, y: v })} />
                    </Row>
                  )}
                </>
              )}
              {a.do === 'close' && (
                <Row label="Screen">
                  <select value={a.screen ?? ''} style={input} aria-label="Screen" onChange={e => upd(i, { do: 'close', ...(e.target.value ? { screen: e.target.value } : {}) })}>
                    <option value="">The popup this part is in</option>
                    {screens.map(s => <option key={s.id} value={s.id}>{s.name}</option>)}
                  </select>
                </Row>
              )}
              {(a.do === 'write' || a.do === 'input') && (
                <Row label="Tag"><RefPicker sensors={sensors} value={a.tag} onChange={ref => upd(i, { ...a, tag: ref })} /></Row>
              )}
              {a.do === 'write' && (
                <>
                  <Row label="Write">
                    <select value={a.mode} style={input} aria-label="Write mode" onChange={e => upd(i, { ...a, mode: e.target.value as typeof a.mode })}>
                      {WRITE_MODES.map(m => <option key={m} value={m}>{m === 'set' ? 'Set (1 or value)' : m === 'reset' ? 'Reset (0)' : m === 'toggle' ? 'Toggle' : m === 'momentary' ? 'Momentary (while pressed)' : 'A value'}</option>)}
                    </select>
                  </Row>
                  {a.mode !== 'reset' && (
                    <Row label={a.mode === 'value' ? 'Value' : 'On value'}><OptNumber value={a.value} label="Value" placeholder="1" onChange={v => upd(i, { ...a, value: v })} /></Row>
                  )}
                  {a.mode !== 'momentary' && (
                    <Row label="Confirm"><input type="checkbox" checked={!!a.confirm} aria-label="Confirm first" onChange={e => upd(i, { ...a, confirm: e.target.checked || undefined })} /></Row>
                  )}
                </>
              )}
              {a.do === 'input' && (
                <>
                  <Row label="Min, max">
                    <OptNumber value={a.min} label="Min" placeholder="min" onChange={v => upd(i, { ...a, min: v })} />
                    <OptNumber value={a.max} label="Max" placeholder="max" onChange={v => upd(i, { ...a, max: v })} />
                  </Row>
                  <Row label="Decimals"><OptNumber value={a.decimals} label="Decimals" placeholder="any" onChange={v => upd(i, { ...a, decimals: v })} /></Row>
                  <Row label="Prompt"><input value={a.prompt ?? ''} style={input} aria-label="Prompt" onChange={e => upd(i, { ...a, prompt: e.target.value || undefined }, `${key}:prompt`)} /></Row>
                </>
              )}
              {a.do === 'script' && (
                <>
                  <Row label="Script">
                    <select value={a.script} style={input} aria-label="Script" onChange={e => upd(i, { ...a, script: e.target.value })}>
                      <option value="">Pick a script</option>
                      {a.script && !scriptNames?.has(a.script) && <option value={a.script}>{a.script}</option>}
                      {(scripts.data ?? []).map(s => <option key={s.id} value={s.name}>{s.name}</option>)}
                    </select>
                  </Row>
                  <Row label="Ask for text" title="The operator types a text first; the script gets it as input.text">
                    <input value={a.prompt ?? ''} placeholder="No text entry" style={input} aria-label="Text prompt" onChange={e => upd(i, { ...a, prompt: e.target.value || undefined }, `${key}:prompt`)} />
                  </Row>
                  {a.prompt && <Row label="Max length"><OptNumber value={a.maxLength} label="Max length" placeholder="1024" onChange={v => upd(i, { ...a, maxLength: v })} /></Row>}
                  <Row label="Confirm"><input type="checkbox" checked={!!a.confirm} aria-label="Confirm first" onChange={e => upd(i, { ...a, confirm: e.target.checked || undefined })} /></Row>
                </>
              )}
              {errs.length > 0 && <div style={{ fontSize: D.small, color: 'var(--crit)' }}>{errs.join(' · ')}</div>}
            </div>
          )
        })}
        <div style={{ display: 'flex', gap: 4 }}>
          <select value={adding} style={input} aria-label="Action to add" onChange={e => setAdding(e.target.value as Action['do'])}>
            {ACTION_KINDS.map(k => <option key={k} value={k}>{ACTION_LABELS[k]}</option>)}
          </select>
          <SmallBtn testId="designer-action-add" onClick={() => set([...actions, defaultAction(adding, others)])}>+ Add</SmallBtn>
        </div>
        {actions.some(a => a.do === 'write' || a.do === 'input' || a.do === 'script') && (
          <div style={{ fontSize: 10, color: 'var(--text-muted)', lineHeight: 1.4 }}>Writes and scripts need the operate permission and go through each tag's write policy, like every other write.</div>
        )}
      </div>
    </GridSection>
  )
}

function Row({ label, title, children }: { label: string; title?: string; children: React.ReactNode }) {
  return (
    <div title={title} style={{ display: 'grid', gridTemplateColumns: '30% 1fr', gap: 4, alignItems: 'center' }}>
      <span style={{ fontSize: D.small, color: 'var(--text-dim)' }}>{label}</span>
      <div style={{ display: 'flex', gap: 4, minWidth: 0 }}>{children}</div>
    </div>
  )
}

// ── Slider ──

export function SliderSection({ w, sensors, onPatch }: { w: WidgetInstance; sensors: SensorConfig[]; onPatch: (p: Record<string, Patch>, coalesce?: string) => void }) {
  const raw = w.config?.slider as Record<string, any> | undefined
  const on = !!raw
  const s = { tag: '', axis: 'x', min: 0, max: 100, travel: 100, ...(raw ?? {}) }
  const set = (next: Record<string, any> | undefined) => onPatch({ [w.id]: { config: { slider: next } } })
  const valid = sliderOf(w.config) != null
  return (
    <GridSection title={`Slider${on ? '' : ' (off)'}`}>
      <PropRow label="Drag to write" title="At runtime the operator drags the part along one axis; its position follows the tag and the release writes it">
        <input type="checkbox" checked={on} aria-label="Slider" data-testid="designer-slider"
          onChange={e => set(e.target.checked ? { tag: '', axis: 'x', min: 0, max: 100, travel: 100 } : undefined)} />
      </PropRow>
      {on && (
        <>
          <PropRow label="Tag"><RefPicker sensors={sensors} value={s.tag} onChange={ref => set({ ...s, tag: ref })} /></PropRow>
          <PropRow label="Direction">
            <select value={s.axis} style={input} aria-label="Direction" onChange={e => set({ ...s, axis: e.target.value })}>
              <option value="x">Horizontal</option><option value="y">Vertical</option>
            </select>
          </PropRow>
          <PropRow label="Value at start"><NumberInput value={Number(s.min)} step="any" onCommit={v => set({ ...s, min: v })} /></PropRow>
          <PropRow label="Value at end"><NumberInput value={Number(s.max)} step="any" onCommit={v => set({ ...s, max: v })} /></PropRow>
          <PropRow label="Travel (px)" title="Distance from start to end; negative: left or up"><NumberInput value={Number(s.travel)} step={10} onCommit={v => set({ ...s, travel: Math.round(v) })} /></PropRow>
          {!valid && <div style={{ padding: '2px 10px 6px', fontSize: D.small, color: 'var(--crit)' }}>Pick a tag; start and end values must differ and the travel must not be 0.</div>}
        </>
      )}
    </GridSection>
  )
}

// ── Points ──

export function PointsField({ value, onChange }: { value: unknown; onChange: (v: [number, number][]) => void }) {
  const cur = formatPoints(pointsOf({ points: value }))
  const [text, setText] = useState(cur)
  useEffect(() => { setText(cur) }, [cur])
  const parsed = parsePoints(text)
  const commit = () => { if (parsed && formatPoints(parsed) !== cur) onChange(parsed) }
  return (
    <textarea value={text} rows={2} spellCheck={false} aria-label="Points" data-testid="designer-points"
      onChange={e => setText(e.target.value)} onBlur={commit} onKeyDown={e => { if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); commit() } }}
      style={{ ...input, height: 'auto', padding: '3px 6px', resize: 'vertical', ...mono, outline: parsed ? undefined : '1px solid var(--crit)' }} />
  )
}

// ── Images ──

export interface ImageInfo { id: string; name: string; mime: string; size: number; width?: number | null; height?: number | null }

export function useImages(enabled = true) {
  return useQuery({ queryKey: ['screen-images'], queryFn: () => fetchJson<{ items: ImageInfo[] }>('/api/v1/images').then(r => r.items), enabled, staleTime: 30_000 })
}

export const MAX_IMAGE_BYTES = 8 * 1024 * 1024

export async function uploadImage(file: File): Promise<ImageInfo> {
  if (file.size > MAX_IMAGE_BYTES) throw new Error(`${file.name} is larger than 8 MB`)
  const res = await fetchOk(`/api/v1/images?name=${encodeURIComponent(file.name)}`, {
    method: 'POST', headers: { 'Content-Type': file.type || 'application/octet-stream' }, body: file,
  })
  return res.json()
}

export function ImageField({ value, onChange, onSized }: { value: unknown; onChange: (v: string) => void; onSized?: (w: number, h: number) => void }) {
  const images = useImages()
  const qc = useQueryClient()
  const fileRef = useRef<HTMLInputElement>(null)
  const [busy, setBusy] = useState(false)
  const v = typeof value === 'string' ? value : ''
  const embedded = v.startsWith('data:')
  const pick = async (f: File | undefined) => {
    if (!f) return
    setBusy(true)
    try {
      const info = await uploadImage(f)
      await qc.invalidateQueries({ queryKey: ['screen-images'] })
      onChange(info.id)
      if (info.width && info.height) onSized?.(info.width, info.height)
    } catch (e: any) {
      toast.error(`Image not uploaded: ${e?.message || 'request failed'}`)
    } finally {
      setBusy(false)
      if (fileRef.current) fileRef.current.value = ''
    }
  }
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 3, width: '100%' }}>
      <div style={{ display: 'flex', gap: 4 }}>
        <select value={embedded ? '__embedded' : v} style={input} aria-label="Image" data-testid="designer-image-select" onChange={e => { if (e.target.value !== '__embedded') onChange(e.target.value) }}>
          <option value="">No image</option>
          {embedded && <option value="__embedded">Embedded ({Math.round(v.length * 0.75 / 1024)} KB)</option>}
          {v && !embedded && !images.data?.some(i => i.id === v) && <option value={v}>{v.slice(0, 12)}…</option>}
          {(images.data ?? []).map(i => <option key={i.id} value={i.id}>{i.name || i.id.slice(0, 12)} · {i.width ?? '?'}×{i.height ?? '?'}</option>)}
        </select>
        <SmallBtn testId="designer-image-upload" disabled={busy} onClick={() => fileRef.current?.click()}>{busy ? '…' : 'Upload'}</SmallBtn>
        <input ref={fileRef} type="file" accept="image/png,image/jpeg,image/gif,image/bmp,image/webp" style={{ display: 'none' }} onChange={e => void pick(e.target.files?.[0])} />
      </div>
      {imageSrc(v) && <img src={imageSrc(v)!} alt="" style={{ maxWidth: '100%', maxHeight: 60, objectFit: 'contain', alignSelf: 'flex-start', border: `1px solid ${D.line}` }} />}
    </div>
  )
}
