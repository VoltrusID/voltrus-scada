import React from 'react'
import { useTranslation } from 'react-i18next'
import { onOffWord } from '../../alarmText'
import { isOnOffTag } from '../../tagKind'
import { alarmLevel } from '../../valueStyle'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'

const AnnunciatorWidget: React.FC<WidgetProps> = (props) => {
  const { instance, sensors, currentValues } = props
  const { t } = useTranslation()
  const config = instance.config ?? {}
  const maxItems = config.maxItems ?? 12

  const boundSensors = instance.sensorIds.length > 0
    ? sensors.filter(s => instance.sensorIds.includes(s.id))
    : instance.sensorId
      ? sensors.filter(s => s.id === instance.sensorId)
      : sensors

  const displaySensors = boundSensors.length > 0 ? boundSensors.slice(0, maxItems) : sensors.slice(0, maxItems)

  if (displaySensors.length === 0) {
    return (
      <div style={{
        width: '100%', height: '100%', display: 'flex', alignItems: 'center', justifyContent: 'center',
        color: 'var(--muted)', fontSize: 11,
      }}>
        Drop tags here
      </div>
    )
  }

  const items = displaySensors.map(s => {
    const d = currentValues[String(s.id)]
    const level = alarmLevel(d?.status)
    const severity = level === 'crit' || level === 'warn' ? level : null
    return {
      sensor: s,
      value: d?.value,
      isAlarm: severity !== null,
      severity,
    }
  })

  const severityColor = (s: 'crit' | 'warn' | null) =>
    s === 'crit' ? 'var(--hmi-fault)' : s === 'warn' ? 'var(--hmi-warn)' : 'var(--border)'

  // Annunciator windows: quiet when normal, filled and (critical) flashing when in alarm.
  return (
    <div style={{
      width: '100%', height: '100%', overflow: 'auto', display: 'grid',
      gridTemplateColumns: 'repeat(auto-fill, minmax(150px, 1fr))', gap: 6, alignContent: 'start',
    }}>
      {items.map((item, i) => {
        const color = severityColor(item.severity)
        return (
          <div key={i} className={item.severity === 'crit' ? 'hmi-blink' : undefined} style={{
            display: 'flex', flexDirection: 'column', justifyContent: 'center', gap: 2, minHeight: 40,
            padding: '6px 10px', borderRadius: 8, border: `1px solid ${color}`,
            background: item.isAlarm ? `color-mix(in srgb, ${color} 20%, transparent)` : 'var(--card)',
            transition: 'border-color 0.3s ease, background-color 0.3s ease',
          }}>
            <div style={{
              fontSize: 12, fontWeight: 600, lineHeight: 1.25, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
              color: item.isAlarm ? 'var(--fg)' : 'var(--text-dim)',
            }}>
              {item.sensor.name}
            </div>
            <div style={{ display: 'flex', justifyContent: 'space-between', gap: 6, fontSize: 12.5, fontWeight: 600 }}>
              <span style={{ color: item.isAlarm ? 'var(--fg)' : 'var(--text-muted)' }}>
                {item.value === undefined ? '—' : isOnOffTag(item.sensor) ? onOffWord(t, item.sensor.name, item.value > 0.5) : `${item.value.toFixed(item.sensor.decimals ?? 1)} ${item.sensor.unit ?? ''}`}
              </span>
              {item.isAlarm && <span style={{ fontSize: 11.5, fontWeight: 700, color }}>{t(item.severity === 'crit' ? 'alarms.critical' : 'alarms.warning')}</span>}
            </div>
          </div>
        )
      })}
    </div>
  )
}

registerWidget({
  manifest: WIDGET_MANIFESTS.annunciator,
  component: AnnunciatorWidget,
})

export default AnnunciatorWidget
