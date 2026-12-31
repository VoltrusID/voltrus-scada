import React from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { shownValue, valueStyle } from '../../valueStyle'
import { isOnOffTag } from '../../tagKind'

const StatusLightWidget: React.FC<WidgetProps> = ({ instance, sensor, data }) => {
  const onThreshold = instance.config?.onThreshold ?? 0.5
  const value = shownValue(data)
  const vs = valueStyle(data)
  // Alarm and quality first. An on/off tag is lit when it is on; any other is lit while it reads normally.
  const digital = sensor?.source_type === 'digital' || (sensor !== undefined && isOnOffTag(sensor))
  const lit = vs.color !== undefined ? value !== null : digital ? value !== null && value > onThreshold : value !== null
  const color = vs.color ?? (lit ? 'var(--ok)' : 'var(--text-muted)')
  const size = Math.min(instance.width, instance.height) * 0.6
  return (
    <div style={{ width: '100%', height: '100%', display: 'flex', alignItems: 'center', justifyContent: 'center' }}>
      <div style={{
        width: size, height: size, borderRadius: '50%', boxSizing: 'border-box',
        // Lit is filled with a soft rim, unlit is hollow: told apart without colour.
        border: `${Math.max(2, size * 0.1)}px solid ${lit ? `color-mix(in srgb, ${color} 35%, transparent)` : color}`,
        background: lit ? color : 'transparent', backgroundClip: 'padding-box',
        transition: 'background-color .3s ease, border-color .3s ease',
      }} />
    </div>
  )
}

registerWidget({
  manifest: WIDGET_MANIFESTS.status_light,
  component: StatusLightWidget,
})

export default StatusLightWidget
