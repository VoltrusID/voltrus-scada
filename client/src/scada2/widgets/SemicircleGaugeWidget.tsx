import React from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { tagScale } from '../../tagScale'
import { Dial, DialFigure, ScaleEnds } from './Dial'

const SemicircleGaugeWidget: React.FC<WidgetProps> = ({ instance, sensor, data }) => {
  const config = instance.config ?? {}
  const width = Math.max(4, Math.min(30, Number(config.thickness ?? 14)))
  const s = tagScale(sensor, data)
  const r = 87 - width / 2, y = 94
  return (
    <svg viewBox="0 0 200 118" style={{ width: '100%', height: '100%', display: 'block' }} preserveAspectRatio="xMidYMid meet">
      <Dial scale={s} cx={100} cy={y} r={r} width={width} start={180} sweep={180} ticks={config.showTicks !== false} />
      <DialFigure text={s.text} x={100} y={y - 6} size={38} room={2 * (r - width / 2) - 30} />
      <text x={100} y={y + 13} textAnchor="middle" fontSize={13} fill="var(--text-muted)">{s.unit}</text>
      <ScaleEnds scale={s} x1={100 - r} x2={100 + r} y={y + width / 2 + 13} />
    </svg>
  )
}

registerWidget({
  manifest: WIDGET_MANIFESTS.semicircle_gauge,
  component: SemicircleGaugeWidget,
})

export default SemicircleGaugeWidget
