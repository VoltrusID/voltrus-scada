import React from 'react'
import { useTranslation } from 'react-i18next'
import { onOffWord } from '../../alarmText'
import { isOnOffTag } from '../../tagKind'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { valueStyle } from '../../valueStyle'

const DataTableWidget: React.FC<WidgetProps> = ({ instance, sensors, currentValues }) => {
  const { t } = useTranslation()
  const config = instance.config ?? {}
  const showStatus = config.showStatus !== false
  const compact = config.compact ?? false

  // Collect sensors: either from sensorIds or fall back to single sensorId
  const sensorIds: number[] = instance.sensorIds?.length
    ? instance.sensorIds
    : instance.sensorId != null
      ? [instance.sensorId]
      : sensors.slice(0, 6).map(s => s.id)

  const sensorMap = new Map(sensors.map(s => [s.id, s]))
  const rows = sensorIds
    .map(id => ({ sensor: sensorMap.get(id), data: currentValues[id] }))
    .filter(r => r.sensor)

  if (rows.length === 0) {
    return (
      <div style={{
        width: '100%', height: '100%', display: 'flex',
        alignItems: 'center', justifyContent: 'center',
        color: 'var(--muted)', fontSize: 12,
      }}>
        Drop tags to add rows
      </div>
    )
  }

  const cellPad = compact ? '4px 8px' : '7px 10px'
  const fontSize = compact ? 12 : 13

  const statusDot = (c: string) => ({ width: 6, height: 6, borderRadius: '50%', background: c, flexShrink: 0 })

  return (
    <div style={{
      width: '100%', height: '100%', overflow: 'auto',
      display: 'flex', flexDirection: 'column',
    }}>
      <table style={{
        width: '100%', borderCollapse: 'collapse',
        fontSize,
      }}>
        <thead>
          <tr>
            {showStatus && <th style={{ padding: cellPad, textAlign: 'left', borderBottom: '1px solid var(--border)', width: 16 }}></th>}
            <th style={{ padding: cellPad, textAlign: 'left', borderBottom: '1px solid var(--border)', color: 'var(--muted)', fontWeight: 500, fontSize: fontSize - 0.5 }}>Tag</th>
            <th style={{ padding: cellPad, textAlign: 'right', borderBottom: '1px solid var(--border)', color: 'var(--muted)', fontWeight: 500, fontSize: fontSize - 0.5 }}>Value</th>
          </tr>
        </thead>
        <tbody>
          {rows.map(({ sensor, data }) => {
            if (!sensor) return null
            const value = data?.value
            const vs = valueStyle(data)
            const decimals = sensor.decimals ?? 1
            const statusColor = vs.color ?? 'var(--fg)'

            return (
              <tr key={sensor.id}>
                {showStatus && (
                  <td style={{ padding: cellPad, borderBottom: '1px solid var(--border)' }}>
                    <div style={statusDot(vs.color ?? 'var(--ok)')} title={vs.title || undefined} />
                  </td>
                )}
                <td style={{
                  padding: cellPad, borderBottom: '1px solid var(--border)',
                  color: 'var(--fg)', whiteSpace: 'nowrap',
                  overflow: 'hidden', textOverflow: 'ellipsis', maxWidth: 220,
                }}>
                  {sensor.name}
                </td>
                <td style={{
                  padding: cellPad, borderBottom: '1px solid var(--border)',
                  textAlign: 'right', color: statusColor, fontWeight: 600,
                  whiteSpace: 'nowrap',
                }}>
                  {vs.marker && <span aria-label={vs.label} style={{ marginRight: 3 }}>{vs.marker}</span>}
                  {value === undefined ? '—' : isOnOffTag(sensor) ? onOffWord(t, sensor.name, value > 0.5) : value.toFixed(decimals)}
                  {sensor.unit ? <span style={{ color: 'var(--muted)', marginLeft: 3, fontSize: fontSize - 1 }}>{sensor.unit}</span> : null}
                </td>
              </tr>
            )
          })}
        </tbody>
      </table>
    </div>
  )
}

registerWidget({ manifest: WIDGET_MANIFESTS.data_table, component: DataTableWidget })
