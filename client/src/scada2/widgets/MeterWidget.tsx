import React from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { scaleFigure, tagScale } from '../../tagScale'
import { ScaleBar } from './ScaleBar'

const MeterWidget: React.FC<WidgetProps> = ({ instance, sensor, data }) => {
  const config = instance.config ?? {}
  const s = tagScale(sensor, data, config.fillColor || undefined)
  const figure = Math.max(16, Math.min(40, instance.height * 0.34))
  return (
    <div style={{ width: '100%', height: '100%', display: 'flex', flexDirection: 'column', justifyContent: 'center', gap: 6, padding: '4px 8px', overflow: 'hidden' }}>
      <div style={{ display: 'flex', alignItems: 'baseline', gap: 5, lineHeight: 1.1 }}>
        <span style={{ fontSize: figure, fontWeight: 700, letterSpacing: '-.035em' }}>{s.text}</span>
        <span style={{ fontSize: Math.max(12, figure * 0.42), color: 'var(--text-muted)' }}>{s.unit}</span>
      </div>
      <ScaleBar scale={s} />
      {config.showTicks !== false && (
        <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 12, lineHeight: 1, color: 'var(--text-muted)' }}>
          <span>{scaleFigure(s.min)}</span><span>{scaleFigure(s.max)}</span>
        </div>
      )}
    </div>
  )
}

registerWidget({
  manifest: WIDGET_MANIFESTS.meter,
  component: MeterWidget,
})

export default MeterWidget
