import React from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { niceTicks, tagScale } from '../../tagScale'
import { ScaleBar } from './ScaleBar'

const ProgressBarWidget: React.FC<WidgetProps> = ({ instance, sensor, data }) => {
  const config = instance.config ?? {}
  const direction = config.direction ?? 'up'
  const vertical = direction === 'up' || direction === 'down'
  const inverted = direction === 'down' || direction === 'left'
  const s = tagScale(sensor, data, config.fillColor || undefined)
  const ticks = config.showTicks !== false ? niceTicks(s.min, s.max, 4) : []
  const at = (p: number) => `${(inverted ? 1 - p : p) * 100}%`
  const figure = (
    <div style={{ display: 'flex', alignItems: 'baseline', justifyContent: 'center', gap: 4, whiteSpace: 'nowrap', lineHeight: 1.15 }}>
      <span style={{ fontSize: 20, fontWeight: 700, letterSpacing: '-.03em' }}>{s.text}</span>
      <span style={{ fontSize: 12, color: 'var(--text-muted)' }}>{s.unit}</span>
    </div>
  )
  const label: React.CSSProperties = { position: 'absolute', fontSize: 12, lineHeight: 1, color: 'var(--text-muted)', whiteSpace: 'nowrap' }

  if (vertical) {
    const thick = Math.max(12, Math.min(32, instance.width * 0.24))
    return (
      <div style={{ width: '100%', height: '100%', display: 'flex', flexDirection: 'column', alignItems: 'center', gap: 8, padding: '8px 4px 4px', overflow: 'hidden' }}>
        <div style={{ flex: 1, minHeight: 0, display: 'flex', gap: 8 }}>
          <ScaleBar scale={s} vertical inverted={inverted} thick={thick} />
          {ticks.length > 0 && (
            <div style={{ position: 'relative', width: `${Math.max(...ticks.map(t => t.label.length)) * 0.62}em`, fontSize: 12 }}>
              {ticks.map(t => <span key={t.at} style={{ ...label, left: 0, bottom: at(t.at), transform: 'translateY(50%)' }}>{t.label}</span>)}
            </div>
          )}
        </div>
        {figure}
      </div>
    )
  }
  return (
    <div style={{ width: '100%', height: '100%', display: 'flex', flexDirection: 'column', justifyContent: 'center', gap: 5, padding: '4px 14px', overflow: 'hidden' }}>
      {figure}
      <ScaleBar scale={s} inverted={inverted} thick={14} />
      {ticks.length > 0 && (
        <div style={{ position: 'relative', height: 12 }}>
          {ticks.map(t => <span key={t.at} style={{ ...label, top: 0, left: at(t.at), transform: 'translateX(-50%)' }}>{t.label}</span>)}
        </div>
      )}
    </div>
  )
}

registerWidget({
  manifest: WIDGET_MANIFESTS.progress_bar,
  component: ProgressBarWidget,
})

export default ProgressBarWidget
