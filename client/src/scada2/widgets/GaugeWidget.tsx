import React from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { tagScale } from '../../tagScale'
import { Dial, DialFigure, ScaleEnds } from './Dial'

const GaugeWidget: React.FC<WidgetProps> = ({ instance, sensor, data }) => {
  const config = instance.config ?? {}
  const showLabels = config.showLabels !== false
  const s = tagScale(sensor, data, config.arcColor || undefined)
  return (
    <div style={{ width: '100%', height: '100%', display: 'flex', flexDirection: 'column', alignItems: 'center', justifyContent: 'center', overflow: 'hidden' }}>
      <svg viewBox="0 0 200 176" style={{ width: '100%', flex: 1, minHeight: 0 }} preserveAspectRatio="xMidYMid meet">
        <Dial scale={s} cx={100} cy={96} r={80} width={13} start={225} sweep={270} ticks={showLabels} />
        <DialFigure text={s.text} x={100} y={107} size={42} room={118} />
        <text x={100} y={129} textAnchor="middle" fontSize={15} fill="var(--text-muted)">{s.unit}</text>
        {showLabels && <ScaleEnds scale={s} x1={43} x2={157} y={172} />}
      </svg>
      {showLabels && sensor?.name && (
        <div style={{ maxWidth: '100%', fontSize: 13, fontWeight: 600, color: 'var(--text-dim)', textAlign: 'center', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{sensor.name}</div>
      )}
    </div>
  )
}

registerWidget({
  manifest: WIDGET_MANIFESTS.gauge,
  component: GaugeWidget,
})

export default GaugeWidget
