import React from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'

/** Titled process-area frame. Sits behind equipment (send to back) to group a stage of the process. */
const AreaWidget: React.FC<WidgetProps> = ({ instance }) => {
  const title: string = instance.config?.title ?? 'Process Area'
  const subtitle: string = instance.config?.subtitle ?? ''
  return (
    <div style={{ width: '100%', height: '100%', boxSizing: 'border-box', position: 'relative', background: 'var(--hmi-area)', border: '1px solid var(--border)', borderRadius: 12 }}>
      <div style={{ position: 'absolute', top: 8, left: 14, right: 14, display: 'flex', alignItems: 'baseline', gap: 8, whiteSpace: 'nowrap', overflow: 'hidden', userSelect: 'none', lineHeight: 1.2 }}>
        <span style={{ fontSize: 16, fontWeight: 700, letterSpacing: '-.01em', color: 'var(--fg)' }}>{title}</span>
        {subtitle && <span style={{ fontSize: 13, color: 'var(--text-muted)' }}>{subtitle}</span>}
      </div>
    </div>
  )
}

registerWidget({ manifest: WIDGET_MANIFESTS.area, component: AreaWidget })

export default AreaWidget
