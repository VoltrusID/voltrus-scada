import React from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { shownValue } from '../../valueStyle'
import { SERIES_COLORS } from '../../tagScale'

const R = 38, TURN = 2 * Math.PI * R

/** Shares of a whole as a ring, with the names and shares beside it (or below, when the widget is upright). */
const PieChartWidget: React.FC<WidgetProps> = ({ instance, sensors, currentValues }) => {
  const bound = instance.sensorIds.length > 0
    ? sensors.filter(s => instance.sensorIds.includes(s.id))
    : sensors.filter(s => s.id === instance.sensorId)
  const shown = (bound.length > 0 ? bound : sensors).slice(0, instance.config?.maxSlices ?? 8)

  if (shown.length === 0) {
    return <div style={{ width: '100%', height: '100%', display: 'grid', placeItems: 'center', color: 'var(--text-muted)', fontSize: 13 }}>Drop tags here</div>
  }

  const values = shown.map(s => Math.max(0, shownValue(currentValues[String(s.id)]) ?? 0))
  const total = values.reduce((a, b) => a + b, 0)
  const several = values.filter(v => v > 0).length > 1
  let before = 0
  const slices = shown.map((s, i) => {
    const share = total > 0 ? values[i] / total : 0
    const slice = { id: s.id, name: s.name, share, from: before, color: SERIES_COLORS[i % SERIES_COLORS.length] }
    before += share
    return slice
  })
  const wide = instance.width >= instance.height * 1.15

  return (
    <div style={{ width: '100%', height: '100%', display: 'flex', flexDirection: wide ? 'row' : 'column', alignItems: 'center', gap: 12, padding: 6, overflow: 'hidden' }}>
      <svg viewBox="0 0 100 100" style={wide ? { height: '100%', maxWidth: '50%', flexShrink: 0 } : { flex: 1, minHeight: 0, maxWidth: '100%' }} preserveAspectRatio="xMidYMid meet">
        <circle cx={50} cy={50} r={R} fill="none" stroke="var(--surface)" strokeWidth={18} />
        {slices.filter(s => s.share > 0).map(s => (
          <circle key={s.id} cx={50} cy={50} r={R} fill="none" stroke={s.color} strokeWidth={18} transform="rotate(-90 50 50)"
            // A hairline between neighbours; a slice too thin for it stays visible.
            strokeDasharray={`${Math.max(0.6, s.share * TURN - (several ? 1.2 : 0))} ${TURN}`} strokeDashoffset={-s.from * TURN} />
        ))}
      </svg>
      <div style={{ flex: wide ? 1 : undefined, minWidth: 0, width: wide ? undefined : '100%', display: 'flex', flexDirection: 'column', gap: 5, fontSize: 13 }}>
        {slices.map(s => (
          <div key={s.id} style={{ display: 'flex', alignItems: 'center', gap: 8, lineHeight: 1.2 }}>
            <span style={{ width: 10, height: 10, borderRadius: 3, flexShrink: 0, background: s.color }} />
            <span title={s.name} style={{ flex: 1, minWidth: 0, color: 'var(--text-dim)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{s.name}</span>
            <b style={{ fontWeight: 700 }}>{total > 0 ? `${Math.round(s.share * 100)}%` : '—'}</b>
          </div>
        ))}
      </div>
    </div>
  )
}

registerWidget({
  manifest: WIDGET_MANIFESTS.pie_chart,
  component: PieChartWidget,
})

export default PieChartWidget
