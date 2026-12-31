import type { Alarm } from './types'

/** Open alarms of one source and kind that still need (or already have) an acknowledgement, as one row. */
export interface AlarmGroup {
  key: string
  /** The newest of them. */
  latest: Alarm
  /** When the oldest was raised, Unix seconds. */
  since: number
  ids: number[]
  acknowledged: boolean
}

const rank = (a: Alarm) => (a.severity === 'critical' || a.priority === 'critical' ? 2 : a.priority === 'info' ? 0 : 1)

/**
 * One row per source, kind, severity and acknowledge state: a source that
 * raises the same alarm eighty times takes one row, not eighty. Those waiting
 * for someone come first, then critical before warning, then the newest.
 */
export function groupAlarms(alarms: readonly Alarm[]): AlarmGroup[] {
  const groups = new Map<string, AlarmGroup>()
  for (const a of alarms) {
    const acknowledged = a.acknowledged_at != null
    const key = [a.source_key, a.alarm_type ?? '', a.severity, acknowledged ? 1 : 0].join('|')
    const g = groups.get(key)
    if (!g) { groups.set(key, { key, latest: a, since: a.triggered_at, ids: [a.id], acknowledged }); continue }
    g.ids.push(a.id)
    if (a.triggered_at > g.latest.triggered_at) g.latest = a
    g.since = Math.min(g.since, a.triggered_at)
  }
  return [...groups.values()].sort((x, y) =>
    Number(x.acknowledged) - Number(y.acknowledged) || rank(y.latest) - rank(x.latest) || y.latest.triggered_at - x.latest.triggered_at)
}

/** What the operator does about it: the tag's `alarm_action` (ISA-18.2 response), if someone wrote one. */
export function alarmAction(sourceConfig: string | undefined): string | null {
  try {
    const action = JSON.parse(sourceConfig ?? '{}')?.alarm_action
    return typeof action === 'string' && action.trim() ? action.trim() : null
  } catch { return null }
}
