import React, { useCallback } from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'

const ToggleWidget: React.FC<WidgetProps> = (props) => {
  const { instance, sensor, data, onWriteValue } = props
  const config = instance.config ?? {}
  const onThreshold = config.onThreshold ?? 0.5
  const onValue = config.onValue ?? 1
  const offValue = config.offValue ?? 0
  const onLabel = config.onLabel ?? 'ON'
  const offLabel = config.offLabel ?? 'OFF'

  const value = data?.value
  const hasData = value !== undefined && value !== null
  const isOn = hasData && value > onThreshold

  const handleToggle = useCallback(() => {
    if (!onWriteValue) return
    onWriteValue(isOn ? offValue : onValue)
  }, [onWriteValue, isOn, onValue, offValue])

  return (
    <div style={{
      display: 'flex', flexDirection: 'column',
      alignItems: 'center', justifyContent: 'center',
      width: '100%', height: '100%',
      gap: 6, overflow: 'hidden',
    }}>
      <span style={{ fontSize: 12.5, fontWeight: 500, color: 'var(--text-dim)', whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis', maxWidth: '100%' }}>
        {sensor?.name ?? ''}
      </span>
      <button
        role="switch"
        aria-checked={isOn}
        aria-label={sensor?.name ?? 'Toggle'}
        onClick={handleToggle}
        disabled={!onWriteValue}
        style={{
          position: 'relative',
          width: 56,
          height: 30,
          borderRadius: 15,
          border: 'none',
          backgroundColor: isOn ? 'var(--ok)' : 'var(--segment-off)',
          cursor: onWriteValue ? 'pointer' : 'default',
          transition: 'background-color 0.3s ease',
          padding: 0,
          minHeight: 0,
        }}
      >
        <div style={{
          position: 'absolute',
          top: 3,
          left: isOn ? 29 : 3,
          width: 24,
          height: 24,
          borderRadius: '50%',
          backgroundColor: isOn ? 'var(--on-accent)' : 'var(--text-dim)',
          transition: 'left 0.3s ease',
        }} />
      </button>
      <div style={{
        fontSize: 13,
        fontWeight: 600,
        color: hasData ? (isOn ? 'var(--ok)' : 'var(--muted)') : 'var(--muted)',
        transition: 'color 0.3s ease',
      }}>
        {hasData ? (isOn ? onLabel : offLabel) : '--'}
      </div>
    </div>
  )
}

registerWidget({
  manifest: WIDGET_MANIFESTS.toggle,
  component: ToggleWidget,
})

export default ToggleWidget
