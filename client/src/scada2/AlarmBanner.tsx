import React from 'react'
import { useTranslation } from 'react-i18next'
import { useNavigate } from '@tanstack/react-router'
import { useAcknowledgeAlarms, useOpenAlarms, useSensors, OPEN_ALARM_LIMIT } from '../queries'
import { groupAlarms } from '../alarmGroups'
import { ago, alarmText } from '../alarmText'
import { useRole } from '../RoleContext'
import { SeverityIcon } from '../components/SeverityIcon'

export const ALARM_BANNER_ROWS = 3

/**
 * What needs attention, under the runtime screen: the worst alarms nobody has
 * acknowledged first, one row per source, acknowledged in place. On a window
 * lower than 1200 px it is one line with the worst alarm, so the drawing gets the
 * room. Its height is fixed, so an alarm coming or going never rescales the
 * drawing above it.
 */
export const AlarmBanner: React.FC = () => {
  const { t } = useTranslation()
  // Acknowledged alarms stay until they clear.
  const { data: alarms = [], isError } = useOpenAlarms()
  const ack = useAcknowledgeAlarms()
  const { data: tags } = useSensors(true)
  const tagByKey = React.useMemo(() => new Map((tags ?? []).map(s => [s.key, s])), [tags])
  const { canOperate } = useRole()
  const navigate = useNavigate()

  const groups = React.useMemo(() => groupAlarms(alarms.filter(a => a.resolved_at == null && a.shelved_until == null)), [alarms])
  const waiting = groups.filter(g => !g.acknowledged).length
  const critical = groups.filter(g => g.latest.severity === 'critical').length
  const more = alarms.length >= OPEN_ALARM_LIMIT ? '+' : ''
  const now = Date.now() / 1000
  const low = window.innerHeight < 1200
  // A narrow window has no room for the alarm beside the counts.
  const oneLine = low && window.innerWidth >= 1000
  const rows = oneLine ? 0 : low ? ALARM_BANNER_ROWS - 1 : ALARM_BANNER_ROWS
  const empty = isError ? t('alarms.unavailable') : t('alarms.noActiveAlarms')

  const line = (g: (typeof groups)[number]) => {
    const text = alarmText(t, g.latest, tagByKey.get(g.latest.source_key))
    return (
      <>
        <SeverityIcon severity={g.latest.severity} muted={g.acknowledged} size={18} blink={!g.acknowledged && g.latest.severity === 'critical'} />
        <b style={g.acknowledged ? { color: 'var(--text-dim)' } : undefined}>{text.title}</b>
        <span className="d">{text.detail}</span>
        {g.ids.length > 1 && <span className="vt-chip" style={{ background: 'var(--surface)', color: 'var(--text-dim)' }}>{t('alarms.times', { count: g.ids.length })}</span>}
        <span className="when">{ago(t, g.since, now)}</span>
        {g.acknowledged
          ? <span className="when">{t('alarms.acknowledgedBy', { name: g.latest.acknowledged_by ?? '' })}</span>
          : canOperate && <button className="vt-btn sm go" style={{ height: 27, minHeight: 0 }} disabled={ack.isPending} onClick={() => ack.mutate(g.ids)}>{t('alarms.acknowledge')}</button>}
      </>
    )
  }

  return (
    <section className="vt-attention" aria-label={t('alarms.needsAttention')} style={{ height: oneLine ? 44 : 40 + 36 * rows }}>
      <header style={oneLine ? { height: 42 } : undefined}>
        <strong>{t('alarms.needsAttention')}</strong>
        {critical > 0 && <span className="vt-count crit">{t('alarms.criticalCount', { count: critical })}</span>}
        {waiting > 0 && <span>{t('alarms.waitingCount', { count: waiting })}{more}</span>}
        {oneLine
          ? <div className="worst">{groups.length > 0 ? line(groups[0]) : <span style={isError ? { color: 'var(--warn)' } : undefined}>{empty}</span>}</div>
          : <span style={{ flex: 1 }} />}
        <button className="vt-link" style={{ minHeight: 0 }} onClick={() => navigate({ to: '/alarms' })}>{t('alarms.allOpen', { count: groups.length })}{more}</button>
      </header>
      {rows > 0 && (groups.length === 0 ? (
        <div style={{ height: 36 * rows, display: 'grid', placeItems: 'center', borderTop: '1px solid var(--border)', color: isError ? 'var(--warn)' : 'var(--text-muted)', fontSize: 14 }}>{empty}</div>
      ) : groups.slice(0, rows).map(g => <div key={g.key} className="row">{line(g)}</div>))}
    </section>
  )
}
