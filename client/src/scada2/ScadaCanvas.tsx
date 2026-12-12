import React, { memo, useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import type { ScadaLayoutState } from './engine/widgetState'
import WidgetShell from './widgets/WidgetShell'
import type { SensorConfig, SensorData } from '../types'
import { useTrackedCurrentValues } from '../store/dashboardStore'
import { DEFAULT_STAGE, screenSettings, stageScale, stageWidgets } from './screen'

type ShellProps = React.ComponentProps<typeof WidgetShell>

/**
 * One widget fed from the live store. Each widget subscribes on its own and
 * re-renders only when a tag it shows changes, so a live update repaints the
 * affected symbols instead of the whole screen.
 */
const LiveWidgetShell = memo(function LiveWidgetShell(props: Omit<ShellProps, 'data' | 'currentValues'>) {
  const values = useTrackedCurrentValues()
  const { sensorId } = props.instance
  return <WidgetShell {...props} data={sensorId != null ? values[String(sensorId)] : undefined} currentValues={values} />
})

/**
 * Screens are authored on a stage of their design size (screen settings,
 * scada2/screen.ts; 1920 × 1080 by default) and scaled to the viewport, so
 * they look the same on every monitor.
 */
export const STAGE_W = DEFAULT_STAGE.width
export const STAGE_H = DEFAULT_STAGE.height
export const GRID = 10

export type DropPayload =
  | { kind: 'symbol'; key: string }
  | { kind: 'widget'; type: string }
  | { kind: 'sensor'; id: number }

export const DND_SYMBOL = 'application/x-voltrus-symbol'
export const DND_WIDGET = 'application/x-voltrus-widget'
export const DND_TAG = 'application/x-voltrus-tag'

interface Props {
  layout: ScadaLayoutState
  sensors: SensorConfig[]
  /** Fixed values (previews). Omitted: each widget follows the live store. */
  currentValues?: Record<string, SensorData>
  editMode: boolean
  selectedId: string | null
  zoom: 'fit' | number
  showGrid: boolean
  cursor?: string
  locked?: boolean
  onScaleChange?: (scale: number) => void
  onSelectWidget: (id: string) => void
  onMoveWidget: (id: string, x: number, y: number) => void
  onResizeWidget: (id: string, x: number, y: number, width: number, height: number) => void
  onDrop: (payload: DropPayload, x: number, y: number) => void
  onClickEmpty: () => void
  onPointerMove?: (x: number, y: number) => void
  onWriteValue?: (widgetId: string, sensorId: number, value: number) => void
  /** Run mode: which widgets open something when activated (keyboard-focusable). */
  isActivatable?: (w: ScadaLayoutState['widgets'][number]) => boolean
  children?: React.ReactNode // connection layer overlay
  /** Drawn over the parts, in stage units (open overlay and popup screens). */
  overlay?: (stage: { w: number; h: number }, scale: number) => React.ReactNode
}

const snap = (v: number) => Math.round(v / GRID) * GRID

export const ScadaCanvas: React.FC<Props> = ({
  layout, sensors, currentValues, editMode, selectedId, zoom, showGrid, cursor, locked, onScaleChange,
  onSelectWidget, onMoveWidget, onResizeWidget, onDrop, onClickEmpty, onPointerMove, onWriteValue, isActivatable, children, overlay,
}) => {
  const screen = screenSettings(layout.widgets)
  const W = screen.width, H = screen.height
  const viewportRef = useRef<HTMLDivElement>(null)
  const stageRef = useRef<HTMLDivElement>(null)
  const [vp, setVp] = useState({ w: 0, h: 0 })

  useLayoutEffect(() => {
    const el = viewportRef.current
    if (!el) return
    const ro = new ResizeObserver(([e]) => setVp({ w: e.contentRect.width, h: e.contentRect.height }))
    ro.observe(el)
    return () => ro.disconnect()
  }, [])

  const pad = editMode ? 48 : 0
  // Run mode follows the screen's scale setting; editing always fits with the aspect kept.
  const fitted = vp.w > 0 ? stageScale(editMode ? 'fit' : screen.scale, vp.w, vp.h, W, H, pad) : { sx: 1, sy: 1 }
  const sx = zoom === 'fit' ? Math.max(0.1, fitted.sx) : zoom
  const sy = zoom === 'fit' ? Math.max(0.1, fitted.sy) : zoom
  const scale = Math.min(sx, sy)

  useEffect(() => { onScaleChange?.(scale) }, [scale, onScaleChange])

  const toStage = useCallback((clientX: number, clientY: number) => {
    const r = stageRef.current!.getBoundingClientRect()
    return { x: (clientX - r.left) / sx, y: (clientY - r.top) / sy }
  }, [sx, sy])

  const handleDrop = useCallback((e: React.DragEvent) => {
    e.preventDefault()
    const { x, y } = toStage(e.clientX, e.clientY)
    const sym = e.dataTransfer.getData(DND_SYMBOL)
    const wt = e.dataTransfer.getData(DND_WIDGET)
    const sid = parseInt(e.dataTransfer.getData(DND_TAG), 10)
    if (sym) onDrop({ kind: 'symbol', key: sym }, snap(x), snap(y))
    else if (wt) onDrop({ kind: 'widget', type: wt }, snap(x), snap(y))
    else if (!isNaN(sid)) onDrop({ kind: 'sensor', id: sid }, snap(x), snap(y))
  }, [onDrop, toStage])

  const sensorMap = new Map(sensors.map(s => [s.id, s]))
  const sw = W * sx
  const sh = H * sy
  const parts = stageWidgets(layout.widgets)

  return (
    <div
      ref={viewportRef}
      style={{
        position: 'absolute', inset: 0, overflow: zoom === 'fit' && (editMode || screen.scale !== 'none') ? 'hidden' : 'auto',
        background: editMode ? 'var(--bg)' : 'var(--hmi-stage)',
      }}
    >
      <div style={{ minWidth: '100%', minHeight: '100%', width: sw + pad, height: sh + pad, display: 'grid', placeItems: 'center' }}>
        <div style={{ width: sw, height: sh, position: 'relative' }}>
          <div
            ref={stageRef}
            onDrop={handleDrop}
            onDragOver={e => { e.preventDefault(); e.dataTransfer.dropEffect = 'copy' }}
            onMouseDown={e => { if (e.target === stageRef.current) onClickEmpty() }}
            onMouseMove={onPointerMove ? e => { const p = toStage(e.clientX, e.clientY); onPointerMove(p.x, p.y) } : undefined}
            style={{
              position: 'absolute', left: 0, top: 0, width: W, height: H,
              transform: `scale(${sx}, ${sy})`, transformOrigin: '0 0',
              background: screen.background || 'var(--hmi-stage)',
              backgroundImage: editMode && showGrid
                ? 'radial-gradient(circle, color-mix(in srgb, var(--hmi-stroke) 28%, transparent) 1px, transparent 1.2px)'
                : undefined,
              backgroundSize: `${GRID * 2}px ${GRID * 2}px`,
              boxShadow: editMode ? '0 0 0 1px var(--border), 0 12px 40px rgba(0,0,0,.35)' : undefined,
              cursor,
            }}
          >
            {children}
            {parts.map(w => {
              const shared = {
                instance: w,
                sensor: w.sensorId != null ? sensorMap.get(w.sensorId) : undefined,
                sensors,
                editMode,
                selected: selectedId === w.id,
                scale,
                locked,
                onSelect: onSelectWidget,
                onMove: onMoveWidget,
                onResize: onResizeWidget,
                activatable: !editMode && !!isActivatable?.(w),
                onWriteValue: onWriteValue && w.sensorId != null
                  ? (value: number) => onWriteValue(w.id, w.sensorId!, value)
                  : undefined,
              }
              return currentValues
                ? <WidgetShell key={w.id} {...shared} data={w.sensorId != null ? currentValues[String(w.sensorId)] : undefined} currentValues={currentValues} />
                : <LiveWidgetShell key={w.id} {...shared} />
            })}
            {overlay?.({ w: W, h: H }, scale)}
          </div>
        </div>
      </div>
    </div>
  )
}
