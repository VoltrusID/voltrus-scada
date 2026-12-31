import { useCallback, useMemo, useRef, useState } from 'react'
import { Rnd } from 'react-rnd'
import type { SensorConfig, SensorData } from '../../types'
import type { WidgetInstance } from './types'
import { getWidgetComponent } from './registry'
import { ScreenWidgetView, WidgetErrorBoundary, WidgetPlaceholder } from '../../components/ScreenWidgetView'
import { framesWidget, valueStyle } from '../../valueStyle'
import { applyBindings, hasBindings, liveReader, sharedRefIndex } from '../../designer/bindings'
import { propTypesOf } from '../../designer/props'
import { useTrackedCurrentValues } from '../../store/dashboardStore'
import { actionsOf, momentaryOf, sliderOf, sliderOffset, sliderValue } from '../actions'
import { blinkOf, blinkPeriod, motionOf, partRotation } from '../animation'
import { useScreenFrame, useScreenHost } from '../screenContext'

interface WidgetShellProps {
  instance: WidgetInstance
  sensor: SensorConfig | undefined
  data: SensorData | undefined
  sensors: SensorConfig[]
  currentValues: Record<string, SensorData>
  editMode: boolean
  selected: boolean
  scale: number
  /** Connect tool active: clicks pick endpoints instead of dragging. */
  locked?: boolean
  onSelect: (id: string) => void
  onMove: (id: string, x: number, y: number) => void
  onResize: (id: string, x: number, y: number, width: number, height: number) => void
  onWriteValue?: (value: number) => void
  /** In run mode, activating the widget does something (opens its faceplate): make it a keyboard button. */
  activatable?: boolean
}

// Widgets that show no value of their own get no alarm or quality frame.
const UNFRAMED = new Set(['area', 'label', 'pipe', 'shape', 'text', 'image'])

// SVG symbols draw strokes right at their edge, so they must not be clipped.
const UNCLIPPED = new Set(['area', 'symbol', 'pump', 'motor', 'valve', 'tank_level', 'horizontal_tank', 'pipe', 'shape', 'text'])

const handle: React.CSSProperties = {
  width: 8, height: 8, background: 'var(--card)', border: '1.5px solid var(--cyan)', borderRadius: 2,
}
const corner = (pos: React.CSSProperties): React.CSSProperties => ({ ...handle, ...pos })
const HANDLES = {
  topLeft: corner({ left: -4, top: -4 }),
  topRight: corner({ right: -4, top: -4 }),
  bottomLeft: corner({ left: -4, bottom: -4 }),
  bottomRight: corner({ right: -4, bottom: -4 }),
}

/**
 * The instance with its property bindings (Designer) applied to the live
 * values. Same object when nothing is bound. Never throws: a binding that
 * cannot be evaluated leaves its property at the fixed value.
 */
export function useBoundInstance(instance: WidgetInstance, sensors: SensorConfig[], currentValues: Record<string, SensorData>, active: boolean): WidgetInstance {
  // At runtime the screen host knows every tag: a binding may name a tag the screen does not list.
  const host = useScreenHost()
  if (!active || !hasBindings(instance.config)) return instance
  let config: Record<string, any>
  try {
    // One ref index per sensors array, shared by every widget on the screen.
    config = applyBindings(instance.config, liveReader(host?.refIndex ?? sharedRefIndex(sensors), currentValues), propTypesOf(instance))
  } catch {
    return instance
  }
  return config === instance.config ? instance : { ...instance, config }
}

/** Renders `children` with the widget's bindings applied to the live values (faceplate titles follow a bound label). */
export function LiveBound({ instance, sensors, children }: { instance: WidgetInstance; sensors: SensorConfig[]; children: (bound: WidgetInstance) => React.ReactNode }) {
  const values = useTrackedCurrentValues()
  return <>{children(useBoundInstance(instance, sensors, values, true))}</>
}

/** Where a widget that failed to draw was: a placeholder of its size, so the rest of the screen keeps running. */
function BrokenWidget({ instance }: { instance: WidgetInstance }) {
  return (
    <div data-testid="widget-failed" style={{ position: 'absolute', left: instance.x, top: instance.y, width: instance.width, height: instance.height }}>
      <WidgetPlaceholder text="This widget failed to draw" detail={instance.type} />
    </div>
  )
}

/**
 * One widget on the 2D stage. Everything that runs for it (bindings, the
 * widget's own drawing) is inside its own error boundary, so one bad widget
 * shows a placeholder instead of taking the screen down.
 */
export default function WidgetShell(props: WidgetShellProps) {
  return (
    <WidgetErrorBoundary type={props.instance.type} resetKey={props.instance} fallback={<BrokenWidget instance={props.instance} />}>
      <WidgetShellInner {...props} />
    </WidgetErrorBoundary>
  )
}

function WidgetShellInner({
  instance: saved, sensor, data, sensors, currentValues,
  editMode, selected, scale, locked, onSelect, onMove, onResize, onWriteValue, activatable = false,
}: WidgetShellProps) {
  const [hover, setHover] = useState(false)
  // Bindings drive the drawing at runtime; the editor shows and edits the saved values.
  const instance = useBoundInstance(saved, sensors, currentValues, !editMode)
  const hidden = !editMode && instance.config?.visible === false
  const opacity = !editMode && typeof instance.config?.opacity === 'number' ? Math.max(0, Math.min(1, instance.config.opacity)) : undefined
  const host = useScreenHost()
  const frame = useScreenFrame()
  const cfg = instance.config
  const disabled = !editMode && cfg?.disabled === true
  const actions = useMemo(() => (editMode ? [] : actionsOf(cfg)), [editMode, cfg])
  const momentary = actions.length > 0 && momentaryOf(actions).length > 0
  const slider = !editMode && !disabled ? sliderOf(cfg) : null
  const read = useMemo(() => liveReader(host?.refIndex ?? sharedRefIndex(sensors), currentValues), [host?.refIndex, sensors, currentValues])
  // A slider follows its tag; while dragged it follows the pointer until the write lands.
  const [dragOffset, setDragOffset] = useState<number | null>(null)
  const sliderAt = slider ? (dragOffset ?? sliderOffset(slider, read(slider.tag))) : 0
  const motion = editMode ? {} : motionOf(cfg, slider?.axis === 'x' ? sliderAt : 0, slider?.axis === 'y' ? sliderAt : 0)
  const turn = partRotation(instance.type, cfg)
  const transform = [motion.transform, turn ? `rotate(${turn}deg)` : ''].filter(Boolean).join(' ') || undefined
  const blink = editMode ? 'none' : blinkOf(instance.type, cfg)
  const clickable = !disabled && actions.length > 0 && !!host
  const passThrough = (instance.type === 'shape' || instance.type === 'text' || instance.type === 'image') && !clickable && !sliderOf(cfg) && actions.length === 0
  const sliderStart = useRef<{ px: number; at: number } | null>(null)
  const onSliderDown = (e: React.PointerEvent) => {
    if (!slider || !host) return
    e.stopPropagation()
    if (!host.canOperate) return
    ;(e.currentTarget as HTMLElement).setPointerCapture?.(e.pointerId)
    sliderStart.current = { px: slider.axis === 'x' ? e.clientX : e.clientY, at: sliderAt }
    setDragOffset(sliderAt)
  }
  const onSliderMove = (e: React.PointerEvent) => {
    const st = sliderStart.current
    if (!slider || !st) return
    const d = ((slider.axis === 'x' ? e.clientX : e.clientY) - st.px) / (scale || 1)
    const lo = Math.min(0, slider.travel), hi = Math.max(0, slider.travel)
    setDragOffset(Math.max(lo, Math.min(hi, st.at + d)))
  }
  const onSliderUp = () => {
    if (!slider || !sliderStart.current) return
    sliderStart.current = null
    const v = sliderValue(slider, dragOffset ?? 0)
    host?.write(slider.tag, Math.round(v * 1000) / 1000)
    // Keep the dragged position a moment so the part does not jump back before the new value arrives.
    setTimeout(() => setDragOffset(null), 1500)
  }

  // A click selects; only a real pointer drag moves. Selecting opens the inspector and can rescale
  // the stage mid-click, which react-rnd would otherwise report as a drag to a bogus position.
  const dragged = useRef(false)
  const handleDragStop = useCallback(
    (_e: unknown, d: { x: number; y: number }) => {
      const moved = dragged.current
      dragged.current = false
      if (moved && (d.x !== instance.x || d.y !== instance.y)) onMove(instance.id, Math.round(d.x), Math.round(d.y))
    },
    [onMove, instance.id, instance.x, instance.y],
  )

  const handleResizeStop = useCallback(
    (_e: MouseEvent | TouchEvent, _dir: string, ref: HTMLElement, _delta: unknown, position: { x: number; y: number }) => {
      onResize(instance.id, Math.round(position.x), Math.round(position.y), Math.round(ref.offsetWidth), Math.round(ref.offsetHeight))
    },
    [onResize, instance.id],
  )

  // Types core does not know are add-on widgets (or ones this build lacks, drawn as a placeholder).
  const WidgetComponent = getWidgetComponent(instance.type)

  // Every bound value shows its alarm state and quality the same way, with no
  // widget setting: a frame in the state colour and a marker (valueStyle.ts).
  const vs = sensor && !UNFRAMED.has(instance.type) ? valueStyle(data) : null
  const framed = !editMode && vs && framesWidget(vs) ? vs : null

  // At runtime `selected` marks the equipment whose faceplate is open.
  const outline = !editMode ? (selected ? '1.5px solid var(--cyan)' : framed ? `2px ${framed.state === 'uncertain' || framed.state === 'offline' ? 'dashed' : 'solid'} ${framed.color}` : 'none')
    : selected ? '1.5px solid var(--cyan)'
    : hover ? '1px dashed color-mix(in srgb, var(--cyan) 60%, transparent)'
    : '1px dashed transparent'

  return (
    <Rnd
      position={{ x: instance.x, y: instance.y }}
      size={{ width: instance.width, height: instance.height }}
      scale={scale}
      disableDragging={!editMode || locked}
      enableResizing={editMode && selected && !locked}
      onDragStart={() => { dragged.current = false }}
      onDrag={() => { dragged.current = true }}
      onDragStop={handleDragStop}
      onResizeStop={handleResizeStop}
      minWidth={editMode ? 16 : 1}
      minHeight={editMode ? 10 : 1}
      bounds="parent"
      dragGrid={[10, 10]}
      resizeGrid={[10, 10]}
      resizeHandleStyles={selected ? HANDLES : undefined}
      // A drawing part that does nothing on a click lets clicks through to what is under it
      // (the label on a button shape, a frame drawn over controls).
      // Hidden by visibility, not display: react-rnd measures its offset from the parent when it
      // mounts, and a part mounted with display none (a bound visible that starts false) showed up
      // far from its place once it became visible.
      style={{ display: 'flex', visibility: hidden ? 'hidden' : undefined, zIndex: selected ? 5 : 2, opacity, pointerEvents: (!editMode && passThrough) || hidden ? 'none' : undefined }}
    >
      <div
        onMouseDown={editMode ? () => onSelect(instance.id) : undefined}
        onClick={editMode ? undefined : clickable ? (e: React.MouseEvent) => { e.stopPropagation(); if (!momentary || actions.some(a => !(a.do === 'write' && a.mode === 'momentary'))) host!.run(instance, read, frame) } : disabled ? undefined : () => onSelect(instance.id)}
        {...(clickable && momentary ? {
          onPointerDown: () => host!.momentary(instance, true),
          onPointerUp: () => host!.momentary(instance, false),
          onPointerCancel: () => host!.momentary(instance, false),
        } : {})}
        {...(slider ? { onPointerDown: onSliderDown, onPointerMove: onSliderMove, onPointerUp: onSliderUp, onPointerCancel: onSliderUp } : {})}
        {...(!editMode && clickable ? {
          role: 'button',
          tabIndex: 0,
          'aria-label': String(cfg?.label || instance.name || instance.type),
          'aria-disabled': disabled || undefined,
          onKeyDown: (e: React.KeyboardEvent) => {
            if (e.target !== e.currentTarget || (e.key !== 'Enter' && e.key !== ' ')) return
            e.preventDefault()
            host!.run(instance, read, frame)
          },
        } : {})}
        {...(!editMode && !clickable && !disabled && activatable ? {
          role: 'button',
          tabIndex: 0,
          'aria-label': `${sensor?.name ?? instance.type}: open faceplate or trend`,
          'aria-pressed': selected,
          onKeyDown: (e: React.KeyboardEvent) => {
            if (e.target !== e.currentTarget || (e.key !== 'Enter' && e.key !== ' ')) return
            e.preventDefault()
            onSelect(instance.id)
          },
        } : {})}
        onMouseEnter={() => setHover(true)}
        onMouseLeave={() => setHover(false)}
        title={framed ? `${sensor?.name ?? ''}: ${framed.title || framed.label}` : undefined}
        className={blink === 'flash' ? 'vt-blink' : undefined}
        data-disabled={disabled || undefined}
        style={{
          position: 'relative',
          width: '100%', height: '100%', display: 'flex', flexDirection: 'column',
          outline, outlineOffset: 2,
          cursor: editMode ? 'move' : disabled ? 'not-allowed' : clickable ? 'pointer' : slider ? (slider.axis === 'x' ? 'ew-resize' : 'ns-resize') : 'default',
          transform, transformOrigin: motion.transformOrigin,
          touchAction: slider ? 'none' : undefined,
          ...(blink === 'flash' ? { animationDuration: `${blinkPeriod(cfg)}ms` } : {}),
          background: instance.type === 'data_table' ? 'var(--card)' : 'transparent',
          borderRadius: instance.type === 'data_table' || framed ? 10 : 0,
        }}
      >
        {framed && framed.marker && (
          <span aria-label={framed.label} role="img" style={{
            position: 'absolute', top: -7, right: -7, zIndex: 3, minWidth: 14, height: 14, padding: '0 3px', borderRadius: 7,
            display: 'flex', alignItems: 'center', justifyContent: 'center', fontSize: 10, fontWeight: 800, lineHeight: 1,
            background: 'var(--card)', color: framed.color, border: `1.5px solid ${framed.color}`, pointerEvents: 'none',
          }}>{framed.marker}</span>
        )}
        <div style={{ flex: 1, minHeight: 0, overflow: UNCLIPPED.has(instance.type) ? 'visible' : 'hidden', pointerEvents: editMode || disabled || clickable || slider ? 'none' : undefined }}>
          {WidgetComponent ? (
            <WidgetComponent
              instance={instance}
              sensor={sensor}
              data={data}
              sensors={sensors}
              currentValues={currentValues}
              editMode={editMode}
              selected={selected}
              onWriteValue={onWriteValue}
            />
          ) : (
            <ScreenWidgetView
              type={instance.type}
              config={instance.config ?? {}}
              surface="scada"
              width={instance.width}
              height={instance.height}
              editMode={editMode}
              sensors={sensors}
              values={currentValues}
            />
          )}
        </div>
      </div>
    </Rnd>
  )
}
