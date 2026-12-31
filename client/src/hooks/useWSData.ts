import { useEffect, useRef, useCallback } from 'react'
import { flushSync } from 'react-dom'
import type { SensorConfig, SensorData } from '../types'
import { type TagUpdate, onWsReady } from '../api/websocket'
import { useDashboardStoreActions } from '../store/dashboardStore'
import { afterFrame, type FlushState } from '../liveFlush'
import { drawSparklinesNow } from '../sparklineQueue'
import { alarmStatus } from '../utils'
import { qualityFamily } from '../quality'
import { isRepeatSample } from '../liveSample'

/** Trends brought up to date in one go: a full page of cards fits, so a round is one frame. */
const TAGS_AT_ONCE = 200

export function useWSData(authed: boolean, sensors: SensorConfig[]) {
  const actions = useDashboardStoreActions()
  const sensorsRef = useRef(sensors)
  sensorsRef.current = sensors
  const prevKeysRef = useRef<string[]>([])

  // The figures paint first; the trends follow after that frame.
  const flushRef = useRef<ReturnType<typeof afterFrame> | null>(null)
  if (flushRef.current === null) flushRef.current = afterFrame(() => {
    let state: FlushState = 'done'
    // Rendered and drawn here and now, so the browser shows it all in one frame.
    flushSync(() => { state = actions.flushPoints(TAGS_AT_ONCE) })
    drawSparklinesNow()
    return state
  })

  const handleBatch = useCallback((updates: TagUpdate[]) => {
    const sensorMap = new Map<string, SensorConfig>()
    for (const s of sensorsRef.current) {
      sensorMap.set(s.key, s)
      sensorMap.set(String(s.id), s)
    }

    const state = actions.getState()
    // Accumulate per-tag within a batch so a burst of samples for one tag does
    // not collapse to only the last point. Preserve the server's sample
    // timestamp (seconds -> ms) instead of clobbering it with Date.now().
    const dataUpdates = new Map<string, { id: string; samples: { value: number; ts: number }[]; value: SensorData }>()

    for (const u of updates) {
      const sensor = sensorMap.get(u.tag_id)
      if (!sensor) continue

      const k = String(sensor.id)
      const ts = u.ts && u.ts > 1e12 ? u.ts : u.ts ? u.ts * 1000 : Date.now()
      const isOffline = u.value == null || Number.isNaN(u.value)
      // A stale or bad value repeats the last reading; it is shown, greyed,
      // but not added to the trend as if it were a new sample.
      const fresh = !isOffline && qualityFamily(u.data_quality) !== 'bad' && u.data_quality !== 'uncertain_stale'
      const value: SensorData = {
        id: sensor.id,
        key: sensor.key,
        value: u.value,
        warn: sensor.warn_val,
        crit: sensor.crit_val,
        source_type: sensor.source_type,
        // WS quality is comm quality (always good/normal); widgets read status as the alarm level.
        status: isOffline ? (u.quality || 'normal') : alarmStatus(sensor, u.value),
        quality: u.data_quality,
        ts_ms: u.ts_ms,
      }
      if (isRepeatSample(dataUpdates.get(k)?.value ?? state.currentValues[k], value)) continue

      const samples = dataUpdates.get(k)?.samples ?? []
      if (fresh) samples.push({ value: u.value, ts })
      dataUpdates.set(k, { id: k, samples, value })
    }

    if (dataUpdates.size > 0) {
      actions.mergeLive(Array.from(dataUpdates.values()))
      flushRef.current!.request()
    }
  }, [actions])

  // Subscribe to sensor tag keys via WebSocket
  useEffect(() => {
    if (!authed || sensors.length === 0) return

    const keys = sensors.map(s => s.key)
    const prevKeys = prevKeysRef.current
    prevKeysRef.current = keys

    return onWsReady(ws => {
      const removed = prevKeys.filter(k => !keys.includes(k))
      if (removed.length > 0) ws.unsubscribe(removed)
      ws.subscribe(keys)
    })
  }, [authed, sensors])

  // Register batch handler and track whether the live feed is up. The footer's
  // LIVE badge follows this, so a dropped socket must turn it back to CONNECTING.
  useEffect(() => {
    if (!authed) return
    const markDisconnected = () => actions.setWsConnected(false)

    const stop = onWsReady(ws => {
      ws.onTagBatch(handleBatch)
      ws.onTransportChange(actions.setLiveTransport)
      ws.onDisconnect(markDisconnected)
      actions.setLiveTransport(ws.getTransport())
      actions.setWsConnected(true)
    })
    return () => { stop(); flushRef.current?.cancel(); markDisconnected() }
  }, [authed, handleBatch, actions])
}
