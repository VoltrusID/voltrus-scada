import React from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { tagScale } from '../../tagScale'
import { Dial, DialFigure } from './Dial'

const DonutWidget: React.FC<WidgetProps> = ({ instance, sensor, data }) => {
  const config = instance.config ?? {}
  const width = Math.max(4, Math.min(30, Number(config.thickness ?? 14)))
  const s = tagScale(sensor, data, config.fillColor || 'var(--cyan)')
  const r = 88 - width / 2
  // A tag already in percent does not say it twice.
  const percent = config.showPercentage !== false && s.hasValue && s.unit.trim() !== '%'
  return (
    <div style={{ width: '100%', height: '100%', display: 'flex', flexDirection: 'column', alignItems: 'center', justifyContent: 'center' }}>
      <svg viewBox="0 0 200 200" style={{ width: '100%', flex: 1, minHeight: 0 }} preserveAspectRatio="xMidYMid meet">
        {/* A hair short of the full turn: an SVG arc back to its own start draws nothing. */}
        <Dial scale={s} cx={100} cy={100} r={r} width={width} start={90} sweep={359.9} ticks={false} />
        <DialFigure text={s.text} x={100} y={percent ? 106 : 112} size={42} room={2 * (r - width / 2) - 34} />
        <text x={100} y={percent ? 127 : 134} textAnchor="middle" fontSize={15} fill="var(--text-muted)">{s.unit}</text>
        {percent && <text x={100} y={146} textAnchor="middle" fontSize={13} fill="var(--text-muted)">{Math.round(s.pct * 100)}%</text>}
      </svg>
      {config.showName === true && sensor?.name && (
        <div style={{ maxWidth: '100%', fontSize: 13, fontWeight: 600, color: 'var(--text-dim)', textAlign: 'center', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{sensor.name}</div>
      )}
    </div>
  )
}

registerWidget({
  manifest: WIDGET_MANIFESTS.donut,
  component: DonutWidget,
})

export default DonutWidget
