import type { TFunction } from 'i18next'
import type { Alarm, SensorConfig } from './types'
import type { ValueState } from './valueStyle'
import { isOnOffTag, onOffKind, type OnOffWords } from './tagKind'
import { formatAlarmLimit, formatAlarmReading, tidyAlarmMessage } from './alarmFormat'

const WORDS: Record<OnOffWords, [on: string, off: string]> = {
  running: ['tagState.running', 'tagState.stopped'],
  open: ['tagState.open', 'tagState.closed'],
  tripped: ['tagState.tripped', 'tagState.ok'],
  on: ['tagState.on', 'tagState.off'],
}

/** "Running", "Closed", "Tripped": the state of an on/off tag in the word that fits its name. */
export function onOffWord(t: TFunction, name: string, on: boolean): string {
  return t(WORDS[onOffKind(name).words][on ? 0 : 1])
}

const STATE_KEYS: Record<Exclude<ValueState, 'normal'>, string> = { warn: 'alarms.warning', crit: 'alarms.critical', offline: 'tagState.offline', nodata: 'tagState.noData', bad: 'tagState.bad', uncertain: 'tagState.uncertain' }

/** An alarm in words: "Clearwell level is low" and "24.8 %. Warns below 25.0 %." An event keeps its own message. */
export function alarmText(t: TFunction, a: Alarm, tag: SensorConfig | undefined): { title: string; detail: string } {
  const name = a.source_name || a.source_key
  if (a.alarm_type !== 'high' && a.alarm_type !== 'low') return { title: name, detail: tidyAlarmMessage(a.message, tag?.decimals) }
  // "Trip is high, limit 1" says nothing: a state is named by its word.
  if (tag && isOnOffTag(tag)) return { title: name, detail: `${onOffWord(t, tag.name, a.value > 0.5)}.` }
  const low = a.alarm_type === 'low'
  return {
    title: t(low ? 'alarms.isLow' : 'alarms.isHigh', { name }),
    detail: `${formatAlarmReading(a.value, tag?.decimals, tag?.unit)}. ${t(low ? 'alarms.limitLow' : 'alarms.limitHigh', { limit: formatAlarmLimit(a.threshold, tag?.decimals, tag?.unit) })}.`,
  }
}

/** "4 min", "2 h 5 min", "3 d" since a moment (Unix seconds). */
export function ago(t: TFunction, since: number, now: number): string {
  const mins = Math.max(0, Math.floor((now - since) / 60))
  if (mins < 1) return t('alarms.justNow')
  if (mins < 60) return t('alarms.durationMin', { count: mins })
  const h = Math.floor(mins / 60)
  if (h < 24) return mins % 60 ? `${t('alarms.durationHour', { count: h })} ${t('alarms.durationMin', { count: mins % 60 })}` : t('alarms.durationHour', { count: h })
  return t('alarms.durationDay', { count: Math.floor(h / 24) })
}

/** A value's alarm or quality state as a word for a badge; empty when normal. */
export function stateWord(t: TFunction, state: ValueState): string {
  return state === 'normal' ? '' : t(STATE_KEYS[state])
}
