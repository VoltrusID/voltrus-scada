import React from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { shownValue, valueStyle } from '../../valueStyle'
import { niceTicks } from '../../tagScale'

const BarChartWidget: React.FC<WidgetProps> = ({ instance, sensors, currentValues }) => {
  const config = instance.config ?? {}
  const showValues = config.showValues !== false
  const bound = instance.sensorIds.length > 0
    ? sensors.filter(s => instance.sensorIds.includes(s.id))
    : sensors.filter(s => s.id === instance.sensorId)
  const shown = (bound.length > 0 ? bound : sensors).slice(0, config.maxBars ?? 8)

  if (shown.length === 0) {
    return <div style={{ width: '100%', height: '100%', display: 'grid', placeItems: 'center', color: 'var(--text-muted)', fontSize: 13 }}>Drop tags here</div>
  }

  // One scale for all, with zero on it, so the lengths compare.
  const min = Math.min(0, ...shown.map(s => s.min_val ?? 0)), max = Math.max(0, ...shown.map(s => s.max_val ?? 100))
  const at = (v: number) => Math.max(0, Math.min(1, (v - min) / (max - min || 1)))
  const zero = at(0)
  const ticks = niceTicks(min, max, 4)

  return (
    <div style={{ width: '100%', height: '100%', display: 'flex', gap: 8, padding: '18px 6px 4px', overflow: 'hidden', fontSize: 12, color: 'var(--text-muted)' }}>
      <div style={{ position: 'relative', width: `${Math.max(1, ...ticks.map(t => t.label.length)) * 0.62}em`, marginBottom: 22, flexShrink: 0 }}>
        {ticks.map(t => <span key={t.at} style={{ position: 'absolute', right: 0, bottom: `${t.at * 100}%`, transform: 'translateY(50%)', lineHeight: 1, whiteSpace: 'nowrap' }}>{t.label}</span>)}
      </div>
      <div style={{ flex: 1, minWidth: 0, display: 'flex', flexDirection: 'column' }}>
        <div style={{ position: 'relative', flex: 1, display: 'flex', gap: 10 }}>
          {ticks.map(t => <div key={t.at} style={{ position: 'absolute', left: 0, right: 0, borderTop: '1px solid var(--border)', bottom: `${t.at * 100}%` }} />)}
          {shown.map(s => {
            const data = currentValues[String(s.id)]
            const v = shownValue(data)
            const p = v === null ? zero : at(v), from = Math.min(zero, p), to = Math.max(zero, p)
            return (
              <div key={s.id} style={{ position: 'relative', flex: 1, minWidth: 0 }}>
                {v !== null && <div style={{ position: 'absolute', left: '50%', width: 'min(100%, 44px)', transform: 'translateX(-50%)', bottom: `${from * 100}%`, height: `${(to - from) * 100}%`, borderRadius: v < 0 ? '0 0 5px 5px' : '5px 5px 0 0', background: valueStyle(data).color ?? 'var(--series-1)', transition: 'height .3s ease, bottom .3s ease' }} />}
                {showValues && <span style={{ position: 'absolute', left: '50%', bottom: `${to * 100}%`, transform: 'translate(-50%, -3px)', fontSize: 13, fontWeight: 700, lineHeight: 1, color: 'var(--fg)', whiteSpace: 'nowrap' }}>{v === null ? '—' : v.toFixed(s.decimals ?? 1)}</span>}
              </div>
            )
          })}
        </div>
        <div style={{ display: 'flex', gap: 10, height: 22, alignItems: 'flex-end' }}>
          {shown.map(s => <span key={s.id} title={s.name} style={{ flex: 1, minWidth: 0, textAlign: 'center', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', lineHeight: 1.3 }}>{s.name}</span>)}
        </div>
      </div>
    </div>
  )
}

registerWidget({
  manifest: WIDGET_MANIFESTS.bar_chart,
  component: BarChartWidget,
})

export default BarChartWidget
