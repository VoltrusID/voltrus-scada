import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createDashboardStore, LIVE_SAMPLES } from '../../src/store/dashboardStore'
import { afterFrame, FLUSH_EVERY_MS } from '../../src/liveFlush'
import type { SensorData } from '../../src/types'

const reading = (id: number, value: number, ts = value) => ({
  id: String(id),
  samples: [{ value, ts }],
  value: { id, key: `t${id}`, value, warn: 0, crit: 0, source_type: 'modbus', status: 'normal' } as SensorData,
})

describe('live readings', () => {
  it('shows the value at once and adds its sample to the trend afterwards', () => {
    const store = createDashboardStore()
    const trends = store.getState().dataMap
    store.mergeLive([reading(1, 10), reading(2, 20)])
    expect(store.getState().currentValues['1'].value).toBe(10)
    // No chart has to re-render for the figure's frame.
    expect(store.getState().dataMap).toBe(trends)
    store.mergeLive([reading(1, 11)])
    expect(store.flushPoints()).toBe('done')
    expect(store.getState().dataMap['1'].map(p => p.value)).toEqual([10, 11])
    expect(store.getState().dataMap['2'].map(p => p.value)).toEqual([20])
  })

  it('works through a round in slices and leaves newer samples for the next', () => {
    const store = createDashboardStore()
    store.mergeLive([reading(1, 1), reading(2, 2), reading(3, 3)])
    expect(store.flushPoints(2)).toBe('more')
    expect(store.getState().dataMap['3']).toBeUndefined()
    store.mergeLive([reading(1, 9)])
    expect(store.flushPoints(2)).toBe('later')
    expect(store.getState().dataMap['1'].map(p => p.value)).toEqual([1])
    expect(store.flushPoints(2)).toBe('done')
    expect(store.getState().dataMap['1'].map(p => p.value)).toEqual([1, 9])
  })

  it('keeps the newest samples only and forgets the queue on sign-out', () => {
    const store = createDashboardStore()
    for (let i = 0; i < LIVE_SAMPLES + 5; i++) store.mergeLive([reading(1, i)])
    store.flushPoints()
    expect(store.getState().dataMap['1']).toHaveLength(LIVE_SAMPLES)
    expect(store.getState().dataMap['1'].at(-1)!.value).toBe(LIVE_SAMPLES + 4)
    store.mergeLive([reading(2, 1)])
    store.clearData()
    expect(store.flushPoints()).toBe('done')
    expect(store.getState().dataMap['2']).toBeUndefined()
  })
})

describe('afterFrame', () => {
  beforeEach(() => { vi.useFakeTimers() })
  afterEach(() => { vi.useRealTimers() })

  it('never runs in the reading\'s own task, and at most one round per interval under a steady stream', () => {
    const store = createDashboardStore()
    let rounds = 0
    let parts = 0
    const flush = afterFrame(() => { parts++; const s = store.flushPoints(200); if (s !== 'more') rounds++; return s })
    for (let t = 0; t < 2000; t += 50) {
      store.mergeLive(Array.from({ length: 100 }, (_, i) => reading(i, t)))
      const before = store.getState().dataMap
      flush.request()
      expect(store.getState().dataMap).toBe(before)
      vi.advanceTimersByTime(50)
    }
    expect(rounds).toBeGreaterThanOrEqual(3)
    expect(rounds).toBeLessThanOrEqual(2000 / FLUSH_EVERY_MS + 1)
    // One frame's work each, not many small ones.
    expect(parts).toBe(rounds)
    // The stream stops: what waits still gets in.
    vi.advanceTimersByTime(1000)
    expect(store.getState().dataMap['99'].at(-1)!.value).toBe(1950)
  })
})
