import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ReactNode } from 'react'
import { render, renderHook, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { createDashboardStore, DashboardStoreProvider } from '../../src/store/dashboardStore'
import { useDashboardData } from '../../src/hooks/useDashboardData'
import type { SensorConfig } from '../../src/types'

vi.mock('../../src/TvDetailChart', () => ({ TvDetailChart: () => null }))
const { SensorDetail } = await import('../../src/SensorDetail')

const sensor = {
  id: 1, key: 'dc_voltage', name: 'DC Voltage', unit: 'V', color: '#fff', decimals: 2, base_val: 0,
  warn_val: 0, crit_val: 0, source_type: 'modbus', source_config: '{}', device_id: 'inv-1', on_delay_secs: 0, off_delay_secs: 0,
} as SensorConfig

function setup() {
  const store = createDashboardStore()
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={qc}><DashboardStoreProvider value={store}>{children}</DashboardStoreProvider></QueryClientProvider>
  )
  return { store, wrapper }
}

// A new device tag was shown as "0.00 NORMAL" (its base value) until its first reading.
describe('a tag that was never read', () => {
  afterEach(() => { vi.unstubAllGlobals() })

  it('shows no value and no "normal" on its detail page', () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response('{}')))
    const { wrapper } = setup()
    render(<SensorDetail sensor={sensor} onBack={() => {}} historyRange="30m" onRangeChange={() => {}} shortcuts={{}} mode="live" onModeChange={() => {}} />, { wrapper })
    expect(screen.queryByText('normal')).toBeNull()
    expect(screen.queryByText('0.00')).toBeNull()
    expect(screen.getByText('no data')).toBeTruthy()
  })

  it('gets no stand-in value from an empty history', async () => {
    const empty = { values: [], start: 0, interval: 1000, count: 0 }
    vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ data: { '1': empty, '2': { ...empty, values: [7], count: 1 } } }))))
    const { store, wrapper } = setup()
    const sensors = [sensor, { ...sensor, id: 2, key: 'other' }]
    renderHook(() => useDashboardData(true, 'live', 'all', sensors, sensors, '30m', 'auto', 'sampling', false), { wrapper })
    await waitFor(() => expect(store.getState().currentValues['2']?.value).toBe(7))
    expect(store.getState().currentValues['1']).toBeUndefined()
  })
})
