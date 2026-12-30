import { useId } from 'react'
import { useTranslation } from 'react-i18next'
import { SYMBOLS } from './scada2/hmi/symbols'
import type { SensorConfig, SensorData } from './types'
import { onOffKind } from './tagKind'
import { onOffWord } from './alarmText'
import { shownValue, valueStyle } from './valueStyle'

/** The picture, name and state word of an on/off tag. */
export function OnOffState({ sensor, data }: { sensor: SensorConfig; data: SensorData | undefined }) {
  const { t } = useTranslation()
  const uid = 's' + useId().replace(/[^a-zA-Z0-9]/g, '')
  const { symbol, words } = onOffKind(sensor.name)
  const def = symbol ? SYMBOLS.find(d => d.key === symbol) : undefined
  const value = shownValue(data)
  const on = value === null ? null : value > 0.5
  const vs = valueStyle(data)
  // Alarm and quality colours win; otherwise on is the running colour, except for a fault bit.
  const color = vs.color ?? (words === 'tripped' ? (on ? 'var(--crit)' : 'var(--text-muted)') : on ? 'var(--hmi-run)' : 'var(--text-muted)')
  const word = on === null ? t(vs.state === 'offline' ? 'tagState.offline' : 'tagState.noData') : onOffWord(t, sensor.name, on)
  return (
    <div className="vt-state">
      {def ? (
        <svg viewBox={`0 0 ${def.viewBox[0]} ${def.viewBox[1]}`} width={64} height={56} preserveAspectRatio="xMidYMid meet" style={{ overflow: 'visible', flexShrink: 1, minHeight: 24 }} aria-hidden>
          {def.render({ uid, state: on === null ? 'stale' : on ? 'running' : 'stopped', level: null, value: '', unit: '', runState: 'idle', config: {} })}
        </svg>
      ) : (
        <span aria-hidden style={{ width: 22, height: 22, margin: '16px 0', borderRadius: '50%', flexShrink: 0, border: `3px solid ${color}`, background: on ? color : 'transparent' }} />
      )}
      <div className="name" title={sensor.name}>{sensor.name}</div>
      <div className="word" style={{ color }}>{word}{vs.state === 'bad' || vs.state === 'uncertain' ? ` ${vs.marker}` : ''}</div>
    </div>
  )
}
