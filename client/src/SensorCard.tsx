import React, { useMemo, useState, useEffect, useRef } from 'react'
import { useTranslation } from 'react-i18next'
import { SensorConfig, SensorData, SOURCE_CATEGORY } from './types'
import { Chart } from './Chart'
import { valueStyle, framesWidget, shownValue } from './valueStyle'
import { normalSilenceMs } from './trendGaps'
import { openTrend } from './trend/TrendPopup'
import { parseConfig } from './styles'
import { isOnOffTag } from './tagKind'
import { OnOffState } from './OnOffState'
import { formatAlarmLimit } from './alarmFormat'
import { useSensorDisplayValue, useChartData } from './store/dashboardStore'
import { useRemoveSensorFromScreen } from './queries'
import { useInView } from './hooks/useInView'

const STATE_KEYS = { warn: 'alarms.warning', crit: 'alarms.critical', offline: 'tagState.offline', nodata: 'tagState.noData', bad: 'tagState.bad', uncertain: 'tagState.uncertain' } as const

/** The live value is a button: it opens the trend popup for the tag. */
const valueButton = (color: string | undefined): React.CSSProperties => ({
  color, font: 'inherit', letterSpacing: 'inherit', minHeight: 0, minWidth: 0, background: 'none', border: 'none', padding: 0, cursor: 'pointer', textAlign: 'left',
})

const useIsSmallScreen = () => {
  const [small, setSmall] = useState(window.innerWidth <= 480)
  useEffect(() => {
    const mq = window.matchMedia('(max-width: 480px)')
    const handler = (e: MediaQueryListEvent) => setSmall(e.matches)
    mq.addEventListener('change', handler)
    return () => mq.removeEventListener('change', handler)
  }, [])
  return small
}

interface Props {
  sensor: SensorConfig
  editMode: boolean
  activeScreen: string
  editingId: number | null
  shortcut: string | undefined
  loadSensorsForScreen: () => void
  setEditingId: (id: number | null) => void
  showDragHandle?: boolean
  selected?: boolean
  mode: 'live' | 'history' | 'system' | 'flows' | 'tags' | 'assets' | 'scripts'
  onClick?: (e: React.MouseEvent) => void
}

export const SensorCard = React.memo(function SensorCard({
  sensor: s, editMode, activeScreen, editingId,
  shortcut, loadSensorsForScreen, setEditingId,
  showDragHandle, selected, mode, onClick,
}: Props) {
  // Off-screen cards hold their last reading instead of re-rendering on every
  // update; scrolling one into view catches it up.
  const rootRef = useRef<HTMLDivElement>(null)
  const offScreen = !useInView(rootRef)
  // The card re-renders when the shown reading changes; the trend below follows every sample on its own.
  const cv = useSensorDisplayValue(s.id, offScreen)
  const isSmall = useIsSmallScreen()
  const { t } = useTranslation()
  const removeSensorMut = useRemoveSensorFromScreen()

  const handleRemove = (e: React.MouseEvent) => {
    e.stopPropagation()
    removeSensorMut.mutate({ screenId: activeScreen, sensorId: s.id })
  }

  // Alarm state and quality, the same way as every other bound value (valueStyle.ts).
  const vs = valueStyle(cv);
  const ct = s.chart_type || 'sparkline';
  const hideStatus = ct === 'image' || ct === 'text';

  // No reading yet shows a dash, never a stand-in number.
  const formattedValue = vs.state === 'offline' ? 'OFFLINE' : cv && Number.isFinite(cv.value) ? cv.value.toFixed(s.decimals) : '—';
  // A value that is not good stays visible for context, in the quality colour, with a marker.
  const qLabel = vs.title;
  const cardAriaLabel = `${s.name}: ${formattedValue} ${s.unit || ''}${vs.label ? ` (${vs.title || vs.label})` : ''}`;
  const qualityMark = vs.marker && vs.state !== 'offline'
    ? <span title={vs.title} aria-hidden="true" style={{ fontSize: '0.5em', marginLeft: 4, verticalAlign: 'super', color: vs.color }}>{vs.marker}</span>
    : null;
  const frame = framesWidget(vs) && vs.state !== 'offline' ? vs.color : undefined;

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      onClick?.(e as unknown as React.MouseEvent);
    }
  };

  const chip = SOURCE_CATEGORY[s.source_type]
  const chips = !hideStatus && (
    <>
      {/* Where the value comes from is only worth a word when it is not a real device. */}
      {(cv?.simulated || (chip && chip.tag !== 'REAL')) && (
        <span className="vt-chip" title={chip?.label} style={{ background: 'var(--surface)', color: cv?.simulated ? 'var(--warn)' : 'var(--text-dim)' }}>{cv?.simulated ? 'SIM' : chip.tag}</span>
      )}
      {vs.label && <span className="vt-chip" title={vs.title} style={{ background: vs.tint ?? 'var(--surface)', color: vs.color }}>{t(STATE_KEYS[vs.state as keyof typeof STATE_KEYS])}</span>}
    </>
  )
  const removeButton = editMode && activeScreen !== 'all' && (
    <button className="vt-btn sm" style={{ color: 'var(--crit)' }} aria-label={`Remove ${s.name} from screen`} onClick={handleRemove}>{t('common.remove')}</button>
  )
  const handle = showDragHandle && editMode && (
    <span className="drag-handle" style={{ display: 'inline-flex', padding: '4px 2px', color: 'var(--text-muted)' }}>
      <svg width="8" height="12" viewBox="0 0 8 12" fill="currentColor" aria-hidden>
        {[2, 6, 10].map(y => [2, 6].map(x => <circle key={`${x}${y}`} cx={x} cy={y} r="1.2" />))}
      </svg>
    </span>
  )
  const onOff = mode !== 'history' && isOnOffTag(s)
  // The limit an alarming value crossed, as the alarm list words it.
  const crossed = useMemo(() => {
    if (vs.state !== 'warn' && vs.state !== 'crit' || !cv) return null
    const cfg = parseConfig(s.source_config)
    const [high, low] = vs.state === 'warn' ? [s.warn_val, cfg.low_warn] : [s.crit_val, cfg.low_crit]
    const text = (v: number) => formatAlarmLimit(v, s.decimals, s.unit)
    if (typeof low === 'number' && cv.value <= low) return t('alarms.limitLow', { limit: text(low) })
    return high !== 0 && cv.value >= high ? t('alarms.limitHigh', { limit: text(high) }) : null
  }, [vs.state, cv, s, t])

  return (
    <div
      ref={rootRef}
      role="button"
      tabIndex={0}
      aria-label={cardAriaLabel}
      onKeyDown={handleKeyDown}
      className={`vt-card${frame ? ' alert' : ''}${selected || editingId === s.id ? ' picked' : ''}`}
      style={frame ? { '--state': frame } as React.CSSProperties : undefined}
      onClick={onClick}
    >
      {onOff ? (
        <>
          {(editMode || shortcut || cv?.simulated) && <div className="vt-card-head" style={{ padding: '8px 10px 0' }}>{handle}<span style={{ flex: 1 }} />{shortcut && <kbd className="vt-kbd">{shortcut}</kbd>}{cv?.simulated && chips}{removeButton}</div>}
          <OnOffState sensor={s} data={cv} />
        </>
      ) : (
        <>
          {(!hideStatus || editMode) && (
            <div className="vt-card-head">
              {handle}
              <span className="vt-card-name" title={s.name}>{s.name}</span>
              {shortcut && !hideStatus && <kbd className="vt-kbd">{shortcut}</kbd>}
              {chips}
              {removeButton}
            </div>
          )}
          {!hideStatus && (
            <div className="vt-figure">
              <button type="button" onClick={e => { e.stopPropagation(); openTrend(s.id) }} onKeyDown={e => e.stopPropagation()} title={qLabel ? `${qLabel}. Open the trend` : 'Open the trend'} aria-label={`Trend of ${s.name}`} style={valueButton(vs.color)}>{formattedValue}</button>{qualityMark}
              <span className="unit">{s.unit}</span>
              {crossed && !isSmall && <span className="limit">{crossed}</span>}
            </div>
          )}
          <div style={{ flex: 1, minHeight: 0, padding: hideStatus ? 0 : '4px 10px 8px' }}>
            <CardChart sensor={s} mode={mode} paused={offScreen} current={cv} />
          </div>
        </>
      )}
    </div>
  )
}, (prev, next) => {
  // Custom comparison: only re-render if relevant props changed
  if (prev.sensor.id !== next.sensor.id) return false
  if (prev.editMode !== next.editMode) return false
  if (prev.activeScreen !== next.activeScreen) return false
  if (prev.editingId !== next.editingId) return false
  if (prev.selected !== next.selected) return false
  if (prev.shortcut !== next.shortcut) return false
  if (prev.showDragHandle !== next.showDragHandle) return false
  if (prev.mode !== next.mode) return false
  return true
})

/**
 * The card's chart, subscribed to the tag's points itself so a new sample redraws only the chart.
 * Its figure follows the card's reading: while the tag is offline or was never read there is none,
 * in history too, as the card says OFFLINE above it.
 */
const CardChart = React.memo(function CardChart({ sensor: s, mode, paused, current }: {
  sensor: SensorConfig
  mode: Props['mode']
  paused: boolean
  current: SensorData | undefined
}) {
  const data = useChartData(s.id, mode === 'history' ? 'history' : 'live', paused)
  const live = shownValue(current)
  const vs = valueStyle(current)
  const config = parseConfig(s.source_config) as Record<string, string>
  return (
    <Chart
      chartType={s.chart_type || 'sparkline'}
      data={data}
      silenceMs={normalSilenceMs(s)}
      value={live !== null && mode === 'history' ? undefined : live}
      valueColor={mode !== 'history' && vs.state !== 'normal' ? vs.color : undefined}
      color={mode !== 'history' && vs.color ? vs.color : s.color}
      warn={s.warn_val}
      crit={s.crit_val}
      min={s.min_val}
      max={s.max_val}
      decimals={s.decimals}
      unit={s.unit}
      imageUrl={config.image_url}
      textContent={config.text_content}
      simulated={current?.simulated}
    />
  )
})
