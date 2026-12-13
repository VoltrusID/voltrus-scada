import React, { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react'
import type { SensorConfig, SensorData } from '../types'
import { useScadaConnections, useScadaEquipment } from '../queries/scada'
import { loadLayoutFromAPI } from './engine/layout'
import { screenSettings, stageWidgets, type ScreenKind } from './screen'
import { actionsOf, checkEntry, writeValue, type Action, type OpenAs } from './actions'
import { Dialog } from '../components/Dialog'
import { toast } from '../components/Toast'
import { wsWriteTagResult } from '../api/websocket'
import { writeTag } from '../api/commands'
import { fetchOk } from '../queries/fetch'
import { isSignatureCancelled } from '../signature/logic'
import { sharedRefIndex } from '../designer/bindings'
import WidgetShell from './widgets/WidgetShell'
import { ConnectionLayer } from './connections/ConnectionLayer'
import { useTrackedCurrentValues } from '../store/dashboardStore'
import type { WidgetInstance } from './widgets/types'
import { FrameContext, HostContext, useScreenHost, type ScreenHostApi } from './screenContext'
import { openTrend } from '../trend/TrendPopup'

// The runtime side of screens and click actions: which overlay and popup
// screens are open over the main screen, opening and closing them, and the
// effects of a part's actions (writes, number entry, scripts). One host per
// 2D view; parts reach it through context, so a part inside a popup acts
// like one on the main screen. Format: docs/screen-format.md.

export interface OpenedScreen {
  /** Unique per opening, so the same screen opened twice gets a fresh popup. */
  key: number
  id: string
  kind: Exclude<ScreenKind, 'replace'>
  /** Where to open, in the main stage's units; undefined: the screen's own position. */
  x?: number
  y?: number
}


const btn = (primary = false): React.CSSProperties => ({
  padding: '7px 16px', borderRadius: 6, cursor: 'pointer', fontSize: 13, fontWeight: primary ? 600 : undefined,
  border: `1px solid ${primary ? 'var(--cyan)' : 'var(--border)'}`, background: 'transparent', color: primary ? 'var(--cyan)' : 'var(--fg)',
})

type Entry = { title: string; action: Extract<Action, { do: 'input' }> | Extract<Action, { do: 'script' }>; resolve: (text: string | null) => void }
type Ask = { title: string; message: string; resolve: (ok: boolean) => void }

interface ProviderProps {
  /** The main screen's id (switching it closes every overlay and popup). */
  screen: string
  sensors: SensorConfig[]
  canOperate: boolean
  /** Navigate to a replace screen; `area` names the place in a 3D screen to look at. */
  onNavigate?: (id: string, opts?: { area?: string }) => void
  preview?: boolean
  children: React.ReactNode
}

/** Write as the operator through the live connection (REST when it is down), with the usual write policy, signature and toasts. */
export async function operatorWrite(sensorId: number, value: number): Promise<boolean> {
  try {
    const outcome = await wsWriteTagResult(sensorId, value)
    if (outcome === null) await writeTag(sensorId, value)
    if (outcome === 'queued') toast.info('Command queued, the device has not answered yet')
    return true
  } catch (err: any) {
    if (!isSignatureCancelled(err)) toast.error(err?.message || 'Write failed')
    return false
  }
}

export function ScreenHostProvider({ screen, sensors, canOperate, onNavigate, preview = false, children }: ProviderProps) {
  const [opened, setOpened] = useState<OpenedScreen[]>([])
  const [entry, setEntry] = useState<Entry | null>(null)
  const [ask, setAsk] = useState<Ask | null>(null)
  const seq = useRef(0)
  const latest = useRef({ opened, sensors, canOperate, onNavigate, preview, screen })
  latest.current = { opened, sensors, canOperate, onNavigate, preview, screen }

  // A new main screen closes everything opened over the old one.
  useEffect(() => { setOpened([]) }, [screen])

  const refId = useCallback((ref: string) => sharedRefIndex(latest.current.sensors).get(ref), [])

  const open = useCallback((id: string, as: OpenAs = 'auto', at?: { x?: number; y?: number; area?: string }) => {
    if (!id) return
    if (as === 'replace') {
      if (latest.current.preview) { toast.info(`Opens screen "${id}" (not in the preview)`); return }
      latest.current.onNavigate?.(id, at?.area ? { area: at.area } : undefined)
      return
    }
    const key = ++seq.current
    // `auto` is resolved by the popup once the screen's rows are in (its own kind).
    setOpened(cur => [...cur.filter(o => o.id !== id), { key, id, kind: as === 'overlay' ? 'overlay' : 'popup', x: at?.x, y: at?.y, ...(as === 'auto' ? { auto: true } : {}) } as OpenedScreen])
  }, [])

  const close = useCallback((id?: string, from?: string | null) => {
    const target = id || from
    if (!target) return
    setOpened(cur => cur.filter(o => o.id !== target))
  }, [])

  const isOpen = useCallback((id: string) => latest.current.opened.some(o => o.id === id), [])

  const toggle = useCallback((id: string, as?: OpenAs, at?: { x?: number; y?: number }) => {
    if (latest.current.opened.some(o => o.id === id)) close(id)
    else open(id, as, at)
  }, [open, close])

  const confirmed = (title: string, message: string) => new Promise<boolean>(resolve => setAsk({ title, message, resolve }))
  const entered = (title: string, action: Entry['action']) => new Promise<string | null>(resolve => setEntry({ title, action, resolve }))

  const needOperate = () => {
    if (latest.current.canOperate) return true
    toast.error('Your role cannot operate the plant')
    return false
  }

  const writeRef = useCallback(async (ref: string, value: number) => {
    const id = refId(ref)
    if (id == null) { toast.error(`Unknown tag ${ref}`); return false }
    return operatorWrite(id, value)
  }, [refId])

  const run = useCallback((w: WidgetInstance, read: (ref: string) => number | null, from: string | null) => {
    const actions = actionsOf(w.config)
    const title = String(w.config?.label || w.name || '')
    void (async () => {
      for (const a of actions) {
        switch (a.do) {
          case 'open': open(a.screen, a.as, { x: a.x, y: a.y, area: a.area }); break
          case 'toggle': toggle(a.screen, a.as, { x: a.x, y: a.y }); break
          case 'close': close(a.screen, from); break
          case 'write': {
            if (a.mode === 'momentary') break // press and release, below
            if (!needOperate()) return
            const v = writeValue(a, read(a.tag))
            if (v == null) { toast.error(`${a.tag} has no value to toggle yet`); return }
            if (a.confirm && !(await confirmed(title || 'Write', `Write ${v} to ${a.tag}?`))) return
            if (!(await writeRef(a.tag, v))) return
            break
          }
          case 'input': {
            if (!needOperate()) return
            const text = await entered(a.prompt || title || a.tag, a)
            if (text == null) return
            const r = checkEntry(a, text)
            if ('error' in r) { toast.error(r.error); return }
            if (!(await writeRef(a.tag, r.value))) return
            break
          }
          case 'script': {
            if (!needOperate()) return
            let text: string | null = null
            if (a.prompt) {
              text = await entered(a.prompt, a)
              if (text == null) return
            }
            if (a.confirm && !(await confirmed(title || 'Run', `Run ${a.script}?`))) return
            if (latest.current.preview) { toast.info(`Runs script "${a.script}" (scripts run from the published screen, not the preview)`); break }
            const screenId = from ?? latest.current.screen
            const index = actionsOf(w.config).indexOf(a)
            try {
              const res = await fetchOk(`/api/v1/screens/${encodeURIComponent(screenId)}/actions/run`, {
                method: 'POST', headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ widget: w.id, action: index, ...(text != null ? { text } : {}) }),
              })
              const body = await res.json().catch(() => ({}))
              if (body && body.success === false) { toast.error(`${a.script}: ${body.error || 'failed'}`); return }
            } catch (err: any) {
              toast.error(`${a.script}: ${err?.message || 'failed'}`)
              return
            }
            break
          }
        }
      }
    })()
  }, [open, toggle, close, writeRef]) // eslint-disable-line react-hooks/exhaustive-deps

  const momentary = useCallback((w: WidgetInstance, pressed: boolean) => {
    for (const a of actionsOf(w.config)) {
      if (a.do !== 'write' || a.mode !== 'momentary') continue
      if (pressed && !needOperate()) return
      if (!latest.current.canOperate) return
      const v = writeValue(a, null, pressed)
      if (v != null) void writeRef(a.tag, v)
    }
  }, [writeRef]) // eslint-disable-line react-hooks/exhaustive-deps

  const write = useCallback((ref: string, value: number) => {
    if (!needOperate()) return
    void writeRef(ref, value)
  }, [writeRef]) // eslint-disable-line react-hooks/exhaustive-deps

  const refIndex = sharedRefIndex(sensors)
  const api = useMemo<ScreenHostApi>(() => ({ open, close, toggle, isOpen, run, momentary, write, canOperate, preview, refIndex }),
    [open, close, toggle, isOpen, run, momentary, write, canOperate, preview, refIndex])

  return (
    <HostContext.Provider value={api}>
      <OpenedContext.Provider value={{ opened, setOpened }}>
        {children}
      </OpenedContext.Provider>
      {entry && <EntryDialog entry={entry} onDone={text => { entry.resolve(text); setEntry(null) }} />}
      {ask && (
        <Dialog title={ask.title} onClose={() => { ask.resolve(false); setAsk(null) }}>
          <div style={{ fontSize: 13, marginBottom: 16 }}>{ask.message}</div>
          <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
            <button type="button" style={btn()} onClick={() => { ask.resolve(false); setAsk(null) }}>Cancel</button>
            <button type="button" style={btn(true)} data-testid="screen-action-confirm" autoFocus onClick={() => { ask.resolve(true); setAsk(null) }}>Confirm</button>
          </div>
        </Dialog>
      )}
    </HostContext.Provider>
  )
}

const OpenedContext = createContext<{ opened: OpenedScreen[]; setOpened: React.Dispatch<React.SetStateAction<OpenedScreen[]>> } | null>(null)

function EntryDialog({ entry, onDone }: { entry: Entry; onDone: (text: string | null) => void }) {
  const a = entry.action
  const numeric = a.do === 'input'
  const [text, setText] = useState('')
  const check = numeric ? (text.trim() ? checkEntry(a, text) : null) : null
  const error = check && 'error' in check ? check.error : null
  const limits = numeric ? [a.min != null ? `min ${a.min}` : '', a.max != null ? `max ${a.max}` : ''].filter(Boolean).join(' · ') : ''
  const maxLength = !numeric ? Math.min(a.maxLength ?? 1024, 1024) : undefined
  const submit = () => { if (numeric && (!text.trim() || error)) return; onDone(text) }
  return (
    <Dialog title={entry.title} onClose={() => onDone(null)}>
      <form onSubmit={e => { e.preventDefault(); submit() }}>
        <input autoFocus value={text} onChange={e => setText(e.target.value)} inputMode={numeric ? 'decimal' : 'text'} maxLength={maxLength}
          aria-label={entry.title} data-testid="screen-action-entry"
          style={{ width: '100%', boxSizing: 'border-box', height: 36, padding: '0 10px', fontSize: 16, borderRadius: 6, border: `1px solid ${error ? 'var(--crit)' : 'var(--border)'}`, background: 'var(--input-bg)', color: 'var(--fg)' }} />
        <div style={{ minHeight: 18, marginTop: 6, fontSize: 12, color: error ? 'var(--crit)' : 'var(--text-muted)' }}>{error ?? limits}</div>
        <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8, marginTop: 8 }}>
          <button type="button" style={btn()} onClick={() => onDone(null)}>Cancel</button>
          <button type="submit" style={{ ...btn(true), opacity: numeric && (!text.trim() || !!error) ? 0.5 : 1 }} data-testid="screen-action-entry-ok" disabled={numeric && (!text.trim() || !!error)}>{numeric ? 'Write' : 'OK'}</button>
        </div>
      </form>
    </Dialog>
  )
}

// ── Overlay and popup screens ──

const TITLE_H = 28

/**
 * The open overlay and popup screens, drawn inside the main stage (so they
 * scale with it), overlays below popups, each in opening order. A modal popup
 * puts a backdrop over everything under it.
 */
export function PopupLayer({ sensors, stage, scale }: { sensors: SensorConfig[]; stage: { w: number; h: number }; scale: number }) {
  const ctx = useContext(OpenedContext)
  if (!ctx || ctx.opened.length === 0) return null
  return (
    <>
      {ctx.opened.map((o, i) => (
        <PopupScreen key={o.key} opened={o} z={100 + i * 2} sensors={sensors} stage={stage} scale={scale}
          onResolveKind={kind => ctx.setOpened(cur => cur.map(x => (x.key === o.key ? { ...x, kind, auto: undefined } as OpenedScreen : x)))} />
      ))}
    </>
  )
}

function PopupScreen({ opened, z, sensors, stage, scale, onResolveKind }: {
  opened: OpenedScreen & { auto?: boolean }; z: number; sensors: SensorConfig[]; stage: { w: number; h: number }; scale: number
  onResolveKind: (k: Exclude<ScreenKind, 'replace'>) => void
}) {
  const host = useScreenHost()!
  const equipment = useScadaEquipment(opened.id, true, { published: true })
  const connections = useScadaConnections(opened.id, true, { published: true })
  const layout = useMemo(() => (equipment.data && connections.data ? loadLayoutFromAPI(equipment.data, connections.data) : null), [equipment.data, connections.data])
  const settings = layout ? screenSettings(layout.widgets) : null

  // `auto`: the screen's own kind decides (a replace screen navigates instead).
  useEffect(() => {
    if (!settings || !opened.auto) return
    if (settings.kind === 'replace') {
      host.close(opened.id)
      host.open(opened.id, 'replace')
    } else onResolveKind(settings.kind)
  }, [settings?.kind, opened.auto]) // eslint-disable-line react-hooks/exhaustive-deps

  if (equipment.isError || connections.isError) {
    return <PopupFrame z={z} x={stage.w / 2 - 160} y={stage.h / 2 - 40} w={320} h={80} title={opened.id} modal={false} onClose={() => host.close(opened.id)}>
      <div style={{ padding: 12, fontSize: 13, color: 'var(--crit)' }}>Screen "{opened.id}" could not be loaded.</div>
    </PopupFrame>
  }
  if (!layout || !settings || opened.auto) return null
  const x = opened.x ?? settings.x
  const y = opened.y ?? settings.y
  const modal = opened.kind === 'popup' && settings.modal
  return (
    <PopupFrame z={z} x={x} y={y} w={settings.width} h={settings.height} title={settings.title || opened.id}
      titleBar={settings.titleBar} modal={modal} background={settings.background} testId={`screen-popup-${opened.id}`}
      closeOnOutside={opened.kind === 'popup' && settings.closeOnOutside && !modal}
      onClose={() => host.close(opened.id)}>
      <FrameContext.Provider value={opened.id}>
        <PopupStage widgets={layout.widgets} connections={layout.connections} sensors={sensors} scale={scale} />
      </FrameContext.Provider>
    </PopupFrame>
  )
}

function PopupFrame({ z, x, y, w, h, title, titleBar = true, modal, background, closeOnOutside, onClose, testId, children }: {
  z: number; x: number; y: number; w: number; h: number; title: string; titleBar?: boolean; modal: boolean; background?: string
  closeOnOutside?: boolean; onClose: () => void; testId?: string; children: React.ReactNode
}) {
  const top = titleBar ? TITLE_H : 0
  return (
    <>
      {(modal || closeOnOutside) && (
        <div data-testid={modal ? 'screen-popup-backdrop' : undefined} onPointerDown={e => { e.stopPropagation(); if (closeOnOutside) onClose() }}
          style={{ position: 'absolute', left: -10000, top: -10000, width: 30000, height: 30000, zIndex: z, background: modal ? 'rgba(0,0,0,.28)' : 'transparent' }} />
      )}
      <div role="dialog" aria-label={title} data-testid={testId} onPointerDown={e => e.stopPropagation()} onClick={e => e.stopPropagation()}
        style={{
          position: 'absolute', left: x, top: y - top, width: w, height: h + top, zIndex: z + 1, display: 'flex', flexDirection: 'column',
          boxShadow: '0 6px 24px rgba(0,0,0,.35)', border: '1px solid var(--hmi-stroke)', background: background || 'var(--hmi-stage)',
        }}>
        {titleBar && (
          <div style={{ height: TITLE_H, flexShrink: 0, display: 'flex', alignItems: 'center', gap: 8, padding: '0 4px 0 10px', background: 'var(--card)', borderBottom: '1px solid var(--border)', fontSize: 13, fontWeight: 600 }}>
            <span style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{title}</span>
            <button type="button" aria-label={`Close ${title}`} data-testid="screen-popup-close" onClick={onClose}
              style={{ width: 24, height: 22, border: 'none', background: 'none', color: 'var(--fg)', cursor: 'pointer', fontSize: 16, lineHeight: 1 }}>×</button>
          </div>
        )}
        <div style={{ position: 'relative', flex: 1, overflow: 'hidden' }}>{children}</div>
      </div>
    </>
  )
}

const noop = () => {}
// Operator controls keep their own clicks; other bound widgets open the trend popup (as on the main screen).
const OWN_CLICKS = new Set(['slider', 'number_input', 'toggle', 'push_button', 'pid_faceplate', 'annunciator', 'data_table', 'area', 'label', 'pipe', 'shape', 'text', 'image'])

/**
 * The parts of an overlay or popup screen, at their design size (the main
 * stage's scale applies). Faceplates open from the main screen only; a bound
 * value here opens its trend.
 */
function PopupStage({ widgets, connections, sensors, scale }: { widgets: WidgetInstance[]; connections: import('./widgets/types').ConnectionInstance[]; sensors: SensorConfig[]; scale: number }) {
  const values = useTrackedCurrentValues()
  const host = useScreenHost()
  const parts = stageWidgets(widgets)
  const sensorMap = useMemo(() => new Map(sensors.map(s => [s.id, s])), [sensors])
  const onSelect = (id: string) => {
    const w = parts.find(x => x.id === id)
    if (w && w.sensorId != null && !OWN_CLICKS.has(w.type)) openTrend(w.sensorId)
  }
  return (
    <>
      <ConnectionLayer widgets={parts} sensors={sensors} connections={connections} editMode={false} selectedId={null} />
      {parts.map(w => (
        <WidgetShell key={w.id} instance={w} sensor={w.sensorId != null ? sensorMap.get(w.sensorId) : undefined}
          data={w.sensorId != null ? (values as Record<string, SensorData>)[String(w.sensorId)] : undefined}
          sensors={sensors} currentValues={values} editMode={false} selected={false} scale={scale}
          onSelect={onSelect} onMove={noop} onResize={noop}
          activatable={w.sensorId != null && !OWN_CLICKS.has(w.type)}
          onWriteValue={host?.canOperate && w.sensorId != null ? v => { void operatorWrite(w.sensorId!, v) } : undefined} />
      ))}
    </>
  )
}
