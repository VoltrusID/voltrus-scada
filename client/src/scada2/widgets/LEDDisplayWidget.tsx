import React from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { shownValue } from '../../valueStyle'
import { LED_DIGIT_H, LED_SEGMENTS, ledLayout, ledSegmentLines } from './ledSegments'

const LEDDisplayWidget: React.FC<WidgetProps> = ({ instance, sensor, data }) => {
  const config = instance.config ?? {}
  const color = config.color ?? 'var(--cyan)'
  const unit = sensor?.unit ?? ''
  const value = shownValue(data)
  const text = value !== null ? value.toFixed(sensor?.decimals ?? 1) : '--'
  const { at, width } = ledLayout(text)

  return (
    <div style={{
      width: '100%', height: '100%', display: 'flex', flexDirection: 'column', alignItems: 'center', justifyContent: 'center',
      gap: 2, padding: '6px 10px', background: 'var(--code-bg)', borderRadius: 10,
    }}>
      <svg viewBox={`-4 -3 ${width + (unit ? unit.length * 8 + 6 : 0)} ${LED_DIGIT_H + 6}`} style={{ width: '100%', flex: 1, minHeight: 0 }} preserveAspectRatio="xMidYMid meet" role="img" aria-label={`${text} ${unit}`.trim()}>
        {[...text].map((char, i) => char === '.'
          ? <circle key={i} cx={at[i] + 2} cy={LED_DIGIT_H - 1} r={2.4} fill={color} />
          : ledSegmentLines(at[i]).map((l, k) => {
            const lit = LED_SEGMENTS[char]?.[k] === '1'
            return <line key={`${i}.${k}`} {...l} stroke={lit ? color : 'var(--surface)'} strokeWidth={3} strokeLinecap="round" opacity={lit ? 1 : 0.55} />
          }))}
        {unit && <text x={width} y={LED_DIGIT_H} fontSize={12} fill="var(--text-muted)">{unit}</text>}
      </svg>
      {config.showName !== false && sensor?.name && (
        <div style={{ maxWidth: '100%', fontSize: 12.5, fontWeight: 500, color: 'var(--text-dim)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{sensor.name}</div>
      )}
    </div>
  )
}

registerWidget({
  manifest: WIDGET_MANIFESTS.led_display,
  component: LEDDisplayWidget,
})

export default LEDDisplayWidget
