import React from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { tagScale } from '../../tagScale'
import { ScaleBar } from './ScaleBar'

const BarWidget: React.FC<WidgetProps> = ({ instance, sensor, data }) => {
  const config = instance.config ?? {}
  const s = tagScale(sensor, data, config.fillColor || undefined)
  // Beside the bar when the widget is a strip, above it when there is room.
  const strip = instance.height < 44
  const figure = config.showValue !== false && (
    <div style={{ display: 'flex', alignItems: 'baseline', gap: 4, whiteSpace: 'nowrap', lineHeight: 1.1 }}>
      <span style={{ fontSize: strip ? 14 : Math.min(26, instance.height * 0.38), fontWeight: 700, letterSpacing: '-.03em' }}>{s.text}</span>
      <span style={{ fontSize: 12, color: 'var(--text-muted)' }}>{s.unit}</span>
    </div>
  )
  return (
    <div style={{ width: '100%', height: '100%', display: 'flex', flexDirection: strip ? 'row-reverse' : 'column', alignItems: strip ? 'center' : 'stretch', justifyContent: 'center', gap: strip ? 10 : 6, padding: '4px 8px', overflow: 'hidden' }}>
      {figure}
      <div style={{ flex: strip ? 1 : undefined, minWidth: 0 }}><ScaleBar scale={s} thick={Math.max(6, Math.min(14, instance.height * 0.22))} /></div>
    </div>
  )
}

registerWidget({
  manifest: WIDGET_MANIFESTS.bar,
  component: BarWidget,
})

export default BarWidget
