import React, { useRef, useEffect } from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { useChartDataMap } from '../../store/dashboardStore'
import { gapsAfter, normalSilenceMs, splitAtGaps } from '../../trendGaps'
import { SERIES_COLORS } from '../../tagScale'
import { useTheme } from '../../ThemeContext'
import { sharedWindow } from '../../trend/trendModel'

const MultiTrendWidget: React.FC<WidgetProps> = (props) => {
  const { instance, sensors } = props
  const config = instance.config ?? {}
  const maxTags = config.maxTags ?? 4
  const pointsCount = config.pointsCount ?? 60

  const canvasRef = useRef<HTMLCanvasElement>(null)

  const boundSensors = instance.sensorIds.length > 0
    ? sensors.filter(s => instance.sensorIds.includes(s.id))
    : instance.sensorId
      ? sensors.filter(s => s.id === instance.sensorId)
      : sensors.slice(0, maxTags)

  const displaySensors = boundSensors.length > 0 ? boundSensors.slice(0, maxTags) : sensors.slice(0, maxTags)

  const palette = SERIES_COLORS

  // The store keeps each tag's live series with its sample times, backfilled from history on load.
  const chartData = useChartDataMap(displaySensors.map(s => s.id))

  const resolveColor = (color: string): string => {
    if (color.startsWith('var(')) {
      const varName = color.slice(4, -1)
      if (typeof window !== 'undefined') {
        return getComputedStyle(document.documentElement).getPropertyValue(varName).trim() || '#22d3ee'
      }
      return '#22d3ee'
    }
    return color
  }

  const { resolvedTheme } = useTheme()

  useEffect(() => {
    const canvas = canvasRef.current
    if (!canvas) return
    const ctx = canvas.getContext('2d')
    if (!ctx) return

    const dpr = window.devicePixelRatio || 1
    const rect = canvas.getBoundingClientRect()
    const w = rect.width
    const h = rect.height
    if (w === 0 || h === 0) return

    canvas.width = w * dpr
    canvas.height = h * dpr
    ctx.scale(dpr, dpr)
    ctx.clearRect(0, 0, w, h)

    const resolvedBorder = resolveColor('var(--border)')
    const resolvedMuted = resolveColor('var(--muted)')

    const pad = { top: 8, right: 8, bottom: 24, left: 38 }
    const plotW = w - pad.left - pad.right
    const plotH = h - pad.top - pad.bottom

    // One time axis for all tags, so what happened together is drawn together.
    const { t0, t1, series } = sharedWindow(chartData, pointsCount)
    const span = t1 - t0 || 1

    let yMin = Infinity
    let yMax = -Infinity
    for (const points of series) {
      for (const { value: v } of points) {
        if (v < yMin) yMin = v
        if (v > yMax) yMax = v
      }
    }

    // Grid lines
    ctx.font = "11px 'Plus Jakarta Sans', system-ui, sans-serif"
    ctx.textAlign = 'right'
    ctx.textBaseline = 'middle'
    if (yMin !== Infinity) {
      const yRange = yMax - yMin || 1
      yMin -= yRange * 0.05
      yMax += yRange * 0.05
      const totalRange = yMax - yMin || 1

      for (let i = 0; i <= 4; i++) {
        const p = i / 4
        const y = pad.top + plotH * (1 - p)
        const val = yMin + totalRange * p
        ctx.strokeStyle = resolvedBorder
        ctx.lineWidth = 0.5
        ctx.beginPath()
        ctx.moveTo(pad.left, y)
        ctx.lineTo(pad.left + plotW, y)
        ctx.stroke()
        ctx.setLineDash([])
        ctx.fillStyle = resolvedMuted
        ctx.fillText(val.toFixed(val % 1 === 0 ? 0 : 1), pad.left - 4, y)
      }
    }

    if (yMin === Infinity && displaySensors.length === 0) return
    if (yMin === Infinity) {
      ctx.strokeStyle = resolvedMuted
      ctx.lineWidth = 1
      ctx.setLineDash([4, 4])
      ctx.beginPath()
      ctx.moveTo(pad.left, h / 2)
      ctx.lineTo(pad.left + plotW, h / 2)
      ctx.stroke()
      ctx.setLineDash([])
      return
    }

    const totalRange = yMax - yMin || 1

    // Smooth curve helper
    const drawSmoothLine = (pts: { x: number; y: number }[]) => {
      ctx.beginPath()
      ctx.moveTo(pts[0].x, pts[0].y)
      if (pts.length <= 2) {
        // A sample on its own is a dot (round caps).
        ctx.lineTo(pts[pts.length - 1].x, pts[pts.length - 1].y)
        return
      }
      for (let i = 0; i < pts.length - 1; i++) {
        const p0 = pts[Math.max(0, i - 1)]
        const p1 = pts[i]
        const p2 = pts[i + 1]
        const p3 = pts[Math.min(pts.length - 1, i + 2)]
        const tension = 0.3
        // Kept between the two points: with uneven times the curve would loop back.
        const cp1x = Math.min(p2.x, p1.x + (p2.x - p0.x) * tension)
        const cp1y = p1.y + (p2.y - p0.y) * tension
        const cp2x = Math.max(p1.x, p2.x - (p3.x - p1.x) * tension)
        const cp2y = p2.y - (p3.y - p1.y) * tension
        ctx.bezierCurveTo(cp1x, cp1y, cp2x, cp2y, p2.x, p2.y)
      }
    }

    for (let si = 0; si < displaySensors.length; si++) {
      const sensor = displaySensors[si]
      const buf = series[si]
      if (buf.length < 2) continue

      const color = resolveColor(palette[si % palette.length])

      const points = buf.map(p => ({
        x: pad.left + ((p.ts - t0) / span) * plotW,
        y: pad.top + plotH - ((p.value - yMin) / totalRange) * plotH,
      }))
      // Left open where the tag has no data.
      const parts = splitAtGaps(points, gapsAfter(buf.map(p => p.ts), normalSilenceMs(sensor)))

      // Gradient fill
      const gradient = ctx.createLinearGradient(0, pad.top, 0, pad.top + plotH)
      gradient.addColorStop(0, color + '14')
      gradient.addColorStop(1, color + '00')

      ctx.fillStyle = gradient
      ctx.strokeStyle = color
      ctx.lineWidth = 2
      ctx.lineJoin = 'round'
      ctx.lineCap = 'round'
      for (const part of parts) {
        drawSmoothLine(part)
        ctx.lineTo(part[part.length - 1].x, pad.top + plotH)
        ctx.lineTo(part[0].x, pad.top + plotH)
        ctx.closePath()
        ctx.fill()

        drawSmoothLine(part)
        ctx.stroke()
      }

      const last = points[points.length - 1]
      ctx.beginPath()
      ctx.arc(last.x, last.y, 3, 0, Math.PI * 2)
      ctx.fillStyle = color
      ctx.fill()
    }

    // Legend at bottom
    const legendY = h - 8
    let legendX = pad.left
    ctx.font = "11px 'Plus Jakarta Sans', system-ui, sans-serif"
    ctx.textAlign = 'left'
    ctx.textBaseline = 'middle'
    for (let si = 0; si < displaySensors.length; si++) {
      const color = resolveColor(palette[si % palette.length])
      // Every name gets the same share of the width, so the last one is not cut off.
      const room = plotW / displaySensors.length - 22
      const full = displaySensors[si].name
      let name = full
      while (name.length > 2 && ctx.measureText(name + (name === full ? '' : '…')).width > room) name = name.slice(0, -1)
      if (name !== full) name += '…'

      ctx.fillStyle = color
      ctx.beginPath()
      ctx.arc(legendX + 4, legendY, 3, 0, Math.PI * 2)
      ctx.fill()
      legendX += 10
      ctx.fillStyle = resolvedMuted
      ctx.fillText(name, legendX, legendY)
      legendX += ctx.measureText(name).width + 12
    }
  }, [chartData, displaySensors, pointsCount, resolvedTheme])

  return (
    <div style={{ width: '100%', height: '100%', position: 'relative', overflow: 'hidden' }}>
      {displaySensors.length === 0 ? (
        <div style={{
          position: 'absolute', inset: 0, display: 'flex',
          alignItems: 'center', justifyContent: 'center',
          color: 'var(--muted)', fontSize: 11,
        }}>
          Drop tags here
        </div>
      ) : null}
      <canvas ref={canvasRef} style={{ width: '100%', height: '100%', display: 'block' }} />
    </div>
  )
}

registerWidget({
  manifest: WIDGET_MANIFESTS.multi_trend,
  component: MultiTrendWidget,
})

export default MultiTrendWidget
