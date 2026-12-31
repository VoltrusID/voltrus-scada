import { useEffect, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useNavigate, useRouterState } from '@tanstack/react-router'
import { useAcknowledgeAlarms, useAcknowledgeAllAlarms, useAlarms, useOpenAlarms, useSensors, useShelfAlarms, useUnshelfAlarm, OPEN_ALARM_LIMIT } from './queries'
import type { Alarm, SensorConfig } from './types'
import { useRole } from './RoleContext'
import { ago, alarmText, onOffWord } from './alarmText'
import { alarmAction, groupAlarms, type AlarmGroup } from './alarmGroups'
import { formatAlarmLimit, formatAlarmReading } from './alarmFormat'
import { alarmLevel, shownValue } from './valueStyle'
import { isOnOffTag } from './tagKind'
import { normalSilenceMs } from './trendGaps'
import { useChartData, useSensorDisplayValue } from './store/dashboardStore'
import { SparklineChart } from './Chart'
import { openTrend } from './trend/TrendPopup'
import { SeverityIcon } from './components/SeverityIcon'
import { SourceBadge } from './components/SourceBadge'
import { AlarmHistory, AnalyticsTab, AuditTab, SHELF_DURATIONS } from './AlarmPanel'

const TABS = ['open', 'waiting', 'shelved', 'all', 'analytics', 'audit'] as const
type Tab = typeof TABS[number]
const TAB_KEYS: Record<Tab, string> = { open: 'alarms.open', waiting: 'alarms.toAcknowledge', shelved: 'alarms.shelved', all: 'alarms.history', analytics: 'alarms.tabAnalytics', audit: 'alarms.tabAudit' }
const NONE: Alarm[] = []

const when = (secs: number, lang: string) => new Date(secs * 1000).toLocaleString(lang, { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false })
const isShelved = (a: Alarm) => a.shelved_until != null && a.shelved_until * 1000 > Date.now()

/** Seconds, moving every `ms`. */
function useNow(ms: number): number {
  const [now, setNow] = useState(() => Date.now() / 1000)
  useEffect(() => { const id = setInterval(() => setNow(Date.now() / 1000), ms); return () => clearInterval(id) }, [ms])
  return now
}

/** The alarms page (tablets and desktops): who needs what, worst first, and everything about the picked one beside it. */
export function AlarmsPage({ onClose }: { onClose: () => void }) {
  const { t, i18n } = useTranslation()
  const lang = i18n.resolvedLanguage ?? i18n.language ?? 'en'
  const now = useNow(15_000)
  // Viewers see alarms; acknowledging and shelving needs an operator.
  const { canOperate } = useRole()
  const navigate = useNavigate()
  const search = (useRouterState({ select: s => s.location?.search }) ?? {}) as { tab?: string }
  const tab: Tab = (TABS as readonly string[]).includes(search.tab ?? '') ? search.tab as Tab : 'open'
  const [picked, setPicked] = useState<string | null>(null)

  const open = useOpenAlarms()
  const shelved = useAlarms('shelved')
  const all = useAlarms('all', tab === 'all')
  const { data: tags } = useSensors(true)
  const tagByKey = useMemo(() => new Map((tags ?? []).map(s => [s.key, s])), [tags])
  const ack = useAcknowledgeAlarms()
  const ackAll = useAcknowledgeAllAlarms()

  const openGroups = useMemo(() => groupAlarms((open.data ?? NONE).filter(a => a.resolved_at == null && !isShelved(a))), [open.data])
  const waiting = openGroups.filter(g => !g.acknowledged)
  const repeats = openGroups.some(g => g.ids.length > 1)
  const more = (open.data?.length ?? 0) >= OPEN_ALARM_LIMIT ? '+' : ''
  const singles = (list: Alarm[]): AlarmGroup[] => list.map(a => ({ key: `#${a.id}`, latest: a, since: a.triggered_at, ids: [a.id], acknowledged: a.acknowledged_at != null }))

  const list = tab === 'analytics' || tab === 'audit'
  const groups = tab === 'open' ? openGroups : tab === 'waiting' ? waiting : tab === 'shelved' ? singles(shelved.data ?? NONE) : tab === 'all' ? singles(all.data ?? NONE) : []
  const query = tab === 'shelved' ? shelved : tab === 'all' ? all : open
  // The worst one is open to begin with, and again when the picked one leaves the list.
  const current = groups.find(g => g.key === picked) ?? groups[0]

  // Escape goes back, as it does on every page.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape' && !e.defaultPrevented) onClose() }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose])

  const counts: Partial<Record<Tab, string>> = { open: `${openGroups.length}${more}`, waiting: `${waiting.length}${more}`, ...(shelved.data?.length ? { shelved: String(shelved.data.length) } : {}) }

  const row = (g: AlarmGroup) => {
    const tag = tagByKey.get(g.latest.source_key)
    const text = alarmText(t, g.latest, tag)
    const done = g.acknowledged || g.latest.resolved_at != null
    return (
      <div key={g.key} role="listitem" className={`vt-alarm${g.key === current?.key ? ' picked' : ''}${done ? ' acked' : ''}`} onClick={() => setPicked(g.key)}>
        <SeverityIcon severity={g.latest.severity} muted={done} />
        <button className="what" style={{ textAlign: 'left', minHeight: 0 }} aria-pressed={g.key === current?.key} onClick={() => setPicked(g.key)}>
          <b>{text.title}</b>
          <span>{text.detail}</span>
        </button>
        {g.ids.length > 1 && <span className="vt-chip" style={{ background: 'var(--surface)', color: 'var(--text-dim)' }}>{t('alarms.times', { count: g.ids.length })}</span>}
        <span className="when">{tab === 'all' ? when(g.latest.triggered_at, lang) : ago(t, g.since, now)}</span>
        {tab !== 'all' && (g.acknowledged
          ? <span className="when" style={{ minWidth: 90, textAlign: 'right' }}>{g.latest.acknowledged_by && <SourceBadge actor={g.latest.acknowledged_by} />}</span>
          : canOperate && tab !== 'shelved' && <button className="vt-btn sm go" disabled={ack.isPending} aria-label={t('alarms.ackAlarm', { name: g.latest.source_name })} onClick={e => { e.stopPropagation(); ack.mutate(g.ids) }}>{t('alarms.acknowledge')}</button>)}
      </div>
    )
  }

  return (
    <section aria-label={t('alarms.panel')} style={{ position: 'fixed', top: 'var(--shell-top)', left: 0, right: 0, bottom: 30, zIndex: 40, display: 'flex', flexDirection: 'column', background: 'var(--bg)' }}>
      <div className="vt-bar2">
        <div className="vt-tabs" role="tablist">
          {TABS.map(id => (
            <button key={id} role="tab" className="vt-tab" aria-selected={tab === id} onClick={() => { setPicked(null); navigate({ to: '/alarms', search: prev => ({ ...prev, tab: id === 'open' ? undefined : id }) }) }}>
              {t(TAB_KEYS[id])}{counts[id] != null && <span className="n">{counts[id]}</span>}
            </button>
          ))}
        </div>
        {canOperate && waiting.length > 0 && <div className="vt-controls"><button className="vt-btn sm" disabled={ackAll.isPending} aria-label={t('alarms.ackAllLabel')} onClick={() => ackAll.mutate()}>{t('alarms.acknowledgeAll')}</button></div>}
      </div>

      {list ? (
        <div className="vt-alarms wide"><div className="vt-alarm-list" style={{ maxWidth: 900, paddingTop: 20 }}>{tab === 'analytics' ? <AnalyticsTab isMobile={false} /> : <AuditTab isMobile={false} />}</div></div>
      ) : (
        <div className={`vt-alarms${current ? '' : ' wide'}`}>
          <div className="vt-alarm-list" role="list" aria-live="polite">
            {tab === 'open' && !query.isLoading && !query.isError && (
              <div className="vt-title" style={{ padding: '24px 0 8px' }}>
                <div>
                  <h1>{waiting.length > 0 ? t('alarms.needYou', { count: waiting.length }) : t('alarms.noneNeedYou')}</h1>
                  {(openGroups.length > waiting.length || repeats) && <p>{repeats && t('alarms.raisedInAll', { count: open.data?.length ?? 0 })} {openGroups.length > waiting.length && t('alarms.moreAcknowledged', { count: openGroups.length - waiting.length })}</p>}
                </div>
              </div>
            )}
            {query.isLoading && <div className="vt-note">{t('common.loading')}</div>}
            {query.isError && (
              <div role="alert" style={{ display: 'flex', alignItems: 'center', gap: 12, margin: '20px 0', padding: '12px 16px', borderRadius: 12, border: '1px solid var(--warn)', fontSize: 14 }}>
                <span style={{ flex: 1 }}><strong style={{ color: 'var(--warn)' }}>{t('alarms.unavailable')}</strong>{' '}{groups.length > 0 ? t('alarms.unavailableStale') : t('alarms.unavailableEmpty')}</span>
                <button className="vt-btn sm" onClick={() => query.refetch()}>{t('common.retry')}</button>
              </div>
            )}
            {!query.isLoading && !query.isError && groups.length === 0 && <div className="vt-note">{t('alarms.none')}</div>}
            {tab === 'open' && waiting.length > 0 && <h2>{t('alarms.toAcknowledge')}</h2>}
            {(tab === 'open' ? waiting : groups).map(row)}
            {tab === 'open' && openGroups.length > waiting.length && <><h2 style={{ marginTop: 26 }}>{t('alarms.acknowledged')}</h2>{openGroups.filter(g => g.acknowledged).map(row)}</>}
          </div>
          {current && <AlarmDetail key={current.key} group={current} tag={tagByKey.get(current.latest.source_key)} now={now} lang={lang} canOperate={canOperate} ack={ack} />}
        </div>
      )}
    </section>
  )
}

function Fact({ label, children }: { label: string; children: React.ReactNode }) {
  return <div className="vt-fact"><span>{label}</span><b>{children}</b></div>
}

function AlarmDetail({ group, tag, now, lang, canOperate, ack }: {
  group: AlarmGroup; tag: SensorConfig | undefined; now: number; lang: string; canOperate: boolean; ack: ReturnType<typeof useAcknowledgeAlarms>
}) {
  const { t } = useTranslation()
  const a = group.latest
  const [shelving, setShelving] = useState(false)
  const [history, setHistory] = useState(false)
  const unshelf = useUnshelfAlarm()
  // A trip or a run signal has a state, not a figure against a limit.
  const byLimit = a.alarm_type === 'high' || a.alarm_type === 'low'
  const onOff = byLimit && tag !== undefined && isOnOffTag(tag)
  const limitAlarm = byLimit && !onOff
  const resolved = a.resolved_at != null, onShelf = isShelved(a), waiting = !group.acknowledged && !resolved
  const action = alarmAction(tag?.source_config)
  const color = !waiting ? 'var(--text-dim)' : a.severity === 'critical' ? 'var(--crit)' : 'var(--warn)'
  const text = alarmText(t, a, tag)

  return (
    <aside className="vt-panel" aria-label={text.title}>
      <div style={{ display: 'flex', alignItems: 'flex-start', gap: 12 }}><h3>{a.source_name || a.source_key}</h3></div>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginTop: 8, fontSize: 14.5, fontWeight: 600, color }}>
        <SeverityIcon severity={a.severity} muted={!waiting} size={18} />
        {t(`alarms.${a.severity}`)}, {resolved ? t('alarms.cleared') : ago(t, group.since, now)}
      </div>
      {(limitAlarm || onOff) && tag ? <LiveReading tag={tag} alarm={a} /> : <p style={{ margin: '16px 0 18px', fontSize: 15, lineHeight: 1.5 }}>{text.detail}</p>}

      {limitAlarm && <Fact label={t('alarms.limit')}>{t(a.alarm_type === 'low' ? 'alarms.below' : 'alarms.above', { limit: formatAlarmLimit(a.threshold, tag?.decimals, tag?.unit) })}</Fact>}
      {limitAlarm && <Fact label={t('alarms.valueThen')}>{formatAlarmReading(a.value, tag?.decimals, tag?.unit)}</Fact>}
      <Fact label={t('alarms.raised')}>{when(group.since, lang)}</Fact>
      {group.ids.length > 1 && <Fact label={t('alarms.lastRaised')}>{when(a.triggered_at, lang)}, {t('alarms.times', { count: group.ids.length })}</Fact>}
      {resolved && <Fact label={t('alarms.cleared')}>{when(a.resolved_at!, lang)}</Fact>}
      {a.acknowledged_at != null && <Fact label={t('alarms.acknowledged')}>{a.acknowledged_by && <SourceBadge actor={a.acknowledged_by} />} {when(a.acknowledged_at, lang)}</Fact>}
      {onShelf && <Fact label={t('alarms.shelvedUntil')}>{when(a.shelved_until!, lang)}{a.shelved_reason ? `, ${a.shelved_reason}` : ''}</Fact>}
      {action && (
        <div style={{ paddingTop: 14, borderTop: '1px solid var(--border)' }}>
          <div style={{ fontSize: 14.5, fontWeight: 700 }}>{t('alarms.whatToDo')}</div>
          <p style={{ marginTop: 4, fontSize: 14.5, lineHeight: 1.5, color: 'var(--text-dim)', whiteSpace: 'pre-wrap' }}>{action}</p>
        </div>
      )}
      {history && <AlarmHistory alarmId={a.id} />}

      <div style={{ marginTop: 'auto', paddingTop: 20, display: 'flex', flexDirection: 'column', gap: 10 }}>
        {shelving && <ShelveForm ids={group.ids} onClose={() => setShelving(false)} />}
        {canOperate && waiting && !onShelf && !shelving && (
          <button className="vt-btn lg go" disabled={ack.isPending} onClick={() => ack.mutate(group.ids)}>{group.ids.length > 1 ? t('alarms.acknowledgeCount', { count: group.ids.length }) : t('alarms.acknowledge')}</button>
        )}
        <div style={{ display: 'flex', gap: 10 }}>
          {canOperate && waiting && !onShelf && !shelving && <button className="vt-btn" style={{ flex: 1 }} onClick={() => setShelving(true)}>{t('alarms.shelf')}</button>}
          {canOperate && onShelf && <button className="vt-btn" style={{ flex: 1 }} disabled={unshelf.isPending} onClick={() => unshelf.mutate(a.id)}>{t('alarms.unshelf')}</button>}
          {tag && <button className="vt-btn" style={{ flex: 1 }} onClick={() => openTrend(tag.id)}>{t('alarms.openTrend')}</button>}
          <button className={`vt-btn${history ? ' on' : ''}`} style={{ flex: 1 }} aria-expanded={history} onClick={() => setHistory(h => !h)}>{t('alarms.history')}</button>
        </div>
      </div>
    </aside>
  )
}

/** The value now and its recent shape, against the limit that raised the alarm. */
function LiveReading({ tag, alarm }: { tag: SensorConfig; alarm: Alarm }) {
  const { t } = useTranslation()
  const data = useSensorDisplayValue(tag.id)
  const points = useChartData(tag.id, 'live')
  const value = shownValue(data)
  const level = alarmLevel(data?.status)
  const onOff = isOnOffTag(tag)
  const color = level === 'crit' ? 'var(--crit)' : level === 'warn' ? 'var(--warn)' : 'var(--text-dim)'
  return (
    <>
      <div style={{ display: 'flex', alignItems: 'baseline', gap: 8, margin: '6px 0 2px' }}>
        <span style={{ fontSize: onOff ? 40 : 58, lineHeight: 1.25, fontWeight: 700, letterSpacing: '-.04em' }}>{value === null ? '—' : onOff ? onOffWord(t, tag.name, value > 0.5) : value.toFixed(tag.decimals)}</span>
        <span style={{ fontSize: 20, color: 'var(--text-muted)' }}>{tag.unit}</span>
        <span style={{ marginLeft: 'auto', fontSize: 13, color: 'var(--text-muted)' }}>{t('alarms.now')}</span>
      </div>
      <div style={{ height: onOff ? 56 : 120, margin: '0 -8px 14px', flexShrink: 0 }}>
        <SparklineChart points={points} silenceMs={normalSilenceMs(tag)} color={color} warn={onOff || alarm.severity === 'critical' ? NaN : alarm.threshold} crit={!onOff && alarm.severity === 'critical' ? alarm.threshold : NaN} min={tag.min_val} max={tag.max_val} />
      </div>
    </>
  )
}

function ShelveForm({ ids, onClose }: { ids: readonly number[]; onClose: () => void }) {
  const { t } = useTranslation()
  const [secs, setSecs] = useState(1800)
  const [reason, setReason] = useState('')
  const shelve = useShelfAlarms()
  return (
    <form onSubmit={e => { e.preventDefault(); shelve.mutate({ ids, duration_secs: secs, reason }, { onSuccess: onClose }) }} style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ fontSize: 14.5, fontWeight: 700 }}>{t('alarms.shelfAlarm')}</div>
      <div className="vt-seg" style={{ alignSelf: 'flex-start' }}>
        {SHELF_DURATIONS.map(d => <button type="button" key={d} aria-pressed={secs === d} onClick={() => setSecs(d)}>{d < 3600 ? t('alarms.durationMin', { count: d / 60 }) : t('alarms.durationHour', { count: d / 3600 })}</button>)}
      </div>
      <input value={reason} onChange={e => setReason(e.target.value)} placeholder={t('alarms.reasonOptional')} aria-label={t('alarms.reasonOptional')} style={{ fontFamily: 'var(--font-ui)', fontSize: 14, padding: '9px 12px' }} />
      <div style={{ display: 'flex', gap: 10 }}>
        <button type="submit" className="vt-btn go" style={{ flex: 1 }} disabled={shelve.isPending}>{t('alarms.shelf')}</button>
        <button type="button" className="vt-btn" style={{ flex: 1 }} onClick={onClose}>{t('common.cancel')}</button>
      </div>
    </form>
  )
}
