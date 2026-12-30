import React from 'react'
import { useTranslation } from 'react-i18next'
import { stateWord } from '../../alarmText'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { shownValue, valueStyle } from '../../valueStyle'

const BigNumberWidget: React.FC<WidgetProps> = ({ instance, sensor, data }) => {
  const { t } = useTranslation()
  const config = instance.config ?? {}
  const fontSize = config.fontSize ?? 48
  const showUnit = config.showUnit !== false
  const showName = config.showName !== false
  const decimals = config.decimals ?? sensor?.decimals ?? 1

  const value = shownValue(data)
  const unit = sensor?.unit ?? ''
  const vs = valueStyle(data)
  const statusColor = vs.color ?? 'var(--ok)'
  const showStatus = vs.state !== 'normal' && vs.state !== 'nodata'

  return (
    <div style={{
      width: '100%', height: '100%',
      display: 'flex', flexDirection: 'column',
      alignItems: 'center', justifyContent: 'center',
      padding: 8, boxSizing: 'border-box', overflow: 'hidden',
    }}>
      {showName && sensor?.name && (
        <div style={{
          fontSize: 13, fontWeight: 500, color: 'var(--text-dim)', marginBottom: 4,
          overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
          maxWidth: '100%',
        }}>
          {sensor.name}
        </div>
      )}
      <div style={{
        fontSize, fontWeight: 700, color: vs.state === 'normal' ? 'var(--fg)' : vs.color,
        lineHeight: 1.05, letterSpacing: '-.035em', whiteSpace: 'nowrap',
        display: 'flex', alignItems: 'baseline', gap: 4,
      }}>
        <span>{value != null ? value.toFixed(decimals) : '—'}</span>
        {showUnit && unit && (
          <span style={{ fontSize: Math.max(13, fontSize * 0.36), color: 'var(--text-muted)', fontWeight: 500, letterSpacing: 0 }}>
            {unit}
          </span>
        )}
      </div>
      {showStatus && (
        <div style={{
          marginTop: 6, padding: '2px 10px', borderRadius: 999,
          fontSize: 12, fontWeight: 600, color: statusColor,
          background: `color-mix(in srgb, ${statusColor} 12%, transparent)`,
        }}>
          {stateWord(t, vs.state)}
        </div>
      )}
    </div>
  )
}

registerWidget({ manifest: WIDGET_MANIFESTS.big_number, component: BigNumberWidget })
