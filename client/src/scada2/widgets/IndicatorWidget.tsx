import React from 'react'
import { useTranslation } from 'react-i18next'
import { stateWord } from '../../alarmText'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { valueStyle as styleOfValue } from '../../valueStyle'

const IndicatorWidget: React.FC<WidgetProps> = (props) => {
  const { instance, sensor, data } = props
  const { t } = useTranslation()
  const config = instance.config ?? {}
  const fontSize = config.fontSize ?? 28
  const showUnit = config.showUnit !== false
  const showStatus = config.showStatus !== false

  const decimals = sensor?.decimals ?? 1
  const value = data?.value
  const unit = sensor?.unit ?? ''
  const vs = styleOfValue(data)

  const hasValue = value !== undefined && value !== null

  const displayValue = hasValue ? value.toFixed(decimals) : '—'

  const statusColor = vs.color ?? 'var(--ok)'
  const statusLabel = vs.state === 'normal' ? t('tagState.ok') : stateWord(t, vs.state)

  const containerStyle: React.CSSProperties = {
    display: 'flex',
    flexDirection: 'column',
    alignItems: 'center',
    justifyContent: 'center',
    width: '100%',
    height: '100%',
    padding: 8,
    boxSizing: 'border-box',
    overflow: 'hidden',
  }

  const valueStyle: React.CSSProperties = {
    fontSize,
    fontWeight: 700,
    letterSpacing: '-.035em',
    color: vs.color ?? 'var(--fg)',
    lineHeight: 1.15,
    whiteSpace: 'nowrap',
    overflow: 'hidden',
    textOverflow: 'ellipsis',
    maxWidth: '100%',
  }

  const unitStyle: React.CSSProperties = {
    fontSize: Math.max(12, fontSize * 0.4),
    color: 'var(--muted)',
    marginTop: 2,
    whiteSpace: 'nowrap',
  }

  const badgeStyle: React.CSSProperties = {
    display: 'inline-block',
    padding: '2px 10px',
    borderRadius: 999,
    fontSize: 12,
    fontWeight: 600,
    color: statusColor,
    background: `color-mix(in srgb, ${statusColor} 14%, transparent)`,
    marginTop: 4,
  }

  return (
    <div style={containerStyle}>
      <div style={valueStyle}>{displayValue}</div>
      {showUnit && unit && <div style={unitStyle}>{unit}</div>}
      {showStatus && hasValue && <span style={badgeStyle}>{statusLabel}</span>}
    </div>
  )
}

registerWidget({
  manifest: WIDGET_MANIFESTS.indicator,
  component: IndicatorWidget,
})

export default IndicatorWidget
