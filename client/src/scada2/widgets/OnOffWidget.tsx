import React from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { shownValue } from '../../valueStyle'

/** A state, not a control: a lamp and its word, so nobody tries to flip it. */
const OnOffWidget: React.FC<WidgetProps> = ({ instance, data }) => {
  const config = instance.config ?? {}
  const value = shownValue(data)
  const isOn = value !== null && value > (config.onThreshold ?? 0.5)
  const color = isOn ? 'var(--ok)' : 'var(--text-muted)'
  return (
    <div style={{ width: '100%', height: '100%', display: 'flex', alignItems: 'center', justifyContent: 'center', overflow: 'hidden' }}>
      <div style={{
        display: 'flex', alignItems: 'center', gap: 8, maxWidth: '100%', padding: '6px 14px', borderRadius: 999,
        fontSize: 14, fontWeight: 600, color: isOn ? 'var(--ok)' : 'var(--text-dim)',
        background: isOn ? 'color-mix(in srgb, var(--ok) 14%, transparent)' : 'var(--surface)',
      }}>
        <span style={{ width: 10, height: 10, borderRadius: '50%', flexShrink: 0, boxSizing: 'border-box', border: `2px solid ${color}`, background: isOn ? color : 'transparent' }} />
        <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{value === null ? '—' : isOn ? config.onLabel ?? 'ON' : config.offLabel ?? 'OFF'}</span>
      </div>
    </div>
  )
}

registerWidget({
  manifest: WIDGET_MANIFESTS.on_off,
  component: OnOffWidget,
})

export default OnOffWidget
