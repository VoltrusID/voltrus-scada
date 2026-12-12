import React, { useId } from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { BLINK_PERIOD_MS, DEFAULT_FILL, DEFAULT_STROKE, CLOSED_SHAPES, dashArray, fillClip, isNone, pointsOf, type ShapeKind } from '../parts'

/**
 * A drawn shape: rectangle, rounded rectangle, ellipse, line, polyline or
 * polygon, in the part's own pixels (the box is the coordinate system). Every
 * property can be bound; `fillPercent` fills part of the inside from one side.
 */
const ShapeWidget: React.FC<WidgetProps> = ({ instance }) => {
  const c = instance.config ?? {}
  const w = Math.max(0, instance.width), h = Math.max(0, instance.height)
  const kind: ShapeKind = c.shape ?? 'rect'
  const sw = typeof c.strokeWidth === 'number' && c.strokeWidth >= 0 ? c.strokeWidth : 1
  const stroke = isNone(c.stroke) || sw === 0 ? 'none' : (c.stroke ?? DEFAULT_STROKE)
  const closed = CLOSED_SHAPES.includes(kind)
  const fill = !closed || isNone(c.fill ?? DEFAULT_FILL) ? 'none' : (c.fill ?? DEFAULT_FILL)
  const clipId = useId().replace(/:/g, '')
  const pct = typeof c.fillPercent === 'number' ? c.fillPercent : 100
  const partial = closed && pct < 100
  const blinking = c.blink === true
  const period = `${BLINK_PERIOD_MS[c.blinkSpeed as keyof typeof BLINK_PERIOD_MS] ?? 1000}ms`

  const geometry = (paint: { fill: string; stroke: string; className?: string; style?: React.CSSProperties }) => {
    const common = {
      fill: paint.fill, stroke: paint.stroke, strokeWidth: paint.stroke === 'none' ? undefined : sw,
      strokeDasharray: dashArray(c.dash, sw), strokeLinejoin: 'round' as const, strokeLinecap: (c.dash && c.dash !== 'solid' ? 'butt' : 'round') as 'butt' | 'round',
      className: paint.className, style: paint.style,
    }
    // Closed outlines stay inside the box: the line is drawn half a width in.
    const i = stroke === 'none' ? 0 : sw / 2
    switch (kind) {
      case 'ellipse':
        return <ellipse cx={w / 2} cy={h / 2} rx={Math.max(0, w / 2 - i)} ry={Math.max(0, h / 2 - i)} {...common} />
      case 'round_rect': case 'rect': {
        const r = kind === 'round_rect' ? Math.max(0, Number(c.radius ?? 8)) : 0
        const ry = kind === 'round_rect' && typeof c.radiusY === 'number' ? Math.max(0, c.radiusY) : r
        return <rect x={i} y={i} width={Math.max(0, w - 2 * i)} height={Math.max(0, h - 2 * i)} rx={r} ry={ry} {...common} />
      }
      case 'line': case 'polyline': {
        const ps = pointsOf(c)
        const pts = (kind === 'line' ? ps.slice(0, 2) : ps).map(p => p.join(',')).join(' ')
        return <polyline points={pts} {...common} fill="none" />
      }
      case 'polygon':
        return <polygon points={pointsOf(c).map(p => p.join(',')).join(' ')} {...common} />
      default:
        return null
    }
  }

  // Blinking with colours: the paint alternates (the shell flashes parts without blink colours).
  const blinkStyle = (prop: 'fill' | 'stroke', alt: unknown): React.CSSProperties | undefined => {
    if (!blinking || alt == null || alt === '') return undefined
    return { [`--vt-blink-${prop}` as any]: alt as string, animationDuration: period }
  }
  const fillBlink = blinkStyle('fill', c.blinkFill)
  const strokeBlink = blinkStyle('stroke', c.blinkStroke)
  const cls = [fillBlink ? 'vt-blink-fill' : '', strokeBlink ? 'vt-blink-stroke' : ''].filter(Boolean).join(' ') || undefined
  const style = fillBlink || strokeBlink ? { ...fillBlink, ...strokeBlink } : undefined

  const clip = partial ? fillClip(pct, c.fillDirection, w, h) : null
  return (
    <svg width="100%" height="100%" viewBox={`0 0 ${w || 1} ${h || 1}`} preserveAspectRatio="none" style={{ display: 'block', overflow: 'visible' }}
      data-testid="part-shape" data-shape={kind}>
      {clip ? (
        <>
          <defs><clipPath id={clipId}><rect {...clip} /></clipPath></defs>
          {geometry({ fill: isNone(c.fillBackground ?? 'none') ? 'none' : c.fillBackground, stroke: 'none' })}
          <g clipPath={`url(#${clipId})`}>{geometry({ fill, stroke: 'none', className: fillBlink ? 'vt-blink-fill' : undefined, style: fillBlink })}</g>
          {geometry({ fill: 'none', stroke, className: strokeBlink ? 'vt-blink-stroke' : undefined, style: strokeBlink })}
        </>
      ) : geometry({ fill, stroke, className: cls, style })}
    </svg>
  )
}

registerWidget({ manifest: WIDGET_MANIFESTS.shape, component: ShapeWidget })

export default ShapeWidget
