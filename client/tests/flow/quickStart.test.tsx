// Quick Start (System > Wizard) said "You're Up and Running!" whatever
// happened, and its new dashboard stayed out of the tab bar until a reload.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { QuickStartGuide } from '../../src/QuickStartGuide'
import { useScreens } from '../../src/queries/screens'
import { useDashboardData } from '../../src/hooks/useDashboardData'
import { createDashboardStore, DashboardStoreProvider, useSensorDisplayValue } from '../../src/store/dashboardStore'
import { valueStyle } from '../../src/valueStyle'
import type { SensorConfig } from '../../src/types'

const RESULT = {
  success: true, device_id: 'modbus_10_0_0_5', screen_id: 'modbus_10_0_0_5',
  tags_created: 200, tags_discovered: 340, alarms_created: 0, flows_created: 0, screens_created: 1,
  warnings: ['The scan found 340 values and added the first 200'], next_steps: ['12 registers that read 0 were left out.'],
}

function Tabs() {
  const { data = [] } = useScreens(true)
  return <ul>{data.map(s => <li key={s.id}>{s.name}</li>)}</ul>
}

const client = () => new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } })

describe('Quick Start', () => {
  let answer: () => Response
  let sent: any
  let created: boolean
  const open = vi.fn()

  beforeEach(() => {
    created = false
    sent = null
    open.mockClear()
    vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
      if (url === '/api/v1/wizard/create') {
        sent = JSON.parse(String(init?.body))
        const r = answer()
        created = r.ok
        return r
      }
      if (url === '/api/v1/screens') return Response.json(created ? [{ id: 'modbus_10_0_0_5', name: 'Modbus 10.0.0.5' }] : [])
      return Response.json({})
    }))
    render(<QueryClientProvider client={client()}><Tabs /><QuickStartGuide onOpenDashboard={open} /></QueryClientProvider>)
  })
  afterEach(() => { cleanup(); vi.unstubAllGlobals() })

  const connect = () => fireEvent.click(screen.getByRole('button', { name: /Connect/ }))

  it('sends the chosen range, explains the result and opens the new dashboard', async () => {
    answer = () => Response.json(RESULT)
    fireEvent.change(screen.getByLabelText('Read'), { target: { value: 'input' } })
    fireEvent.change(screen.getByLabelText('From address'), { target: { value: '30700' } })
    fireEvent.change(screen.getByLabelText('To address'), { target: { value: '30799' } })
    connect()
    await waitFor(() => expect(screen.getByText('340')).toBeTruthy())
    expect(sent.device.scan).toMatchObject({ register_area: 'input', start_address: 30700, end_address: 30799, include_zero: false })
    expect(screen.getByText(/added the first 200/)).toBeTruthy()
    expect(screen.getByText(/read 0 were left out/)).toBeTruthy()
    // In the tab bar without a reload.
    expect(screen.getByText('Modbus 10.0.0.5')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Open the dashboard' }))
    expect(open).toHaveBeenCalledWith('modbus_10_0_0_5')
  })

  it('stays on the form with the reason when the PLC cannot be read', async () => {
    answer = () => Response.json({ error: 'Could not read the PLC at 10.0.0.5:502' }, { status: 502 })
    connect()
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('Could not read the PLC'))
    expect(screen.queryByRole('button', { name: 'Open the dashboard' })).toBeNull()
    expect(screen.getByLabelText('From address')).toBeTruthy()
  })

  it('does not send a range that ends before it starts', () => {
    fireEvent.change(screen.getByLabelText('From address'), { target: { value: '900' } })
    expect((screen.getByRole('button', { name: /Connect/ }) as HTMLButtonElement).disabled).toBe(true)
  })
})

describe('a tag without history', () => {
  afterEach(() => { cleanup(); vi.unstubAllGlobals() })

  it('reads as no data, not as its base value in a normal state', async () => {
    const tag = { id: 7, key: 'plc.a', name: 'a', base_val: 0, warn_val: 0, crit_val: 0, decimals: 2, source_type: 'modbus', source_config: '{}' } as unknown as SensorConfig
    const sensors = [tag]
    const fetchMock = vi.fn(async (url: string) =>
      Response.json(String(url).includes('history') ? { data: { 7: [] } } : {}))
    vi.stubGlobal('fetch', fetchMock)
    function Probe() {
      const { historyReady } = useDashboardData(true, 'live', 'all', sensors, sensors, '30m', 'auto', 'sampling', false)
      return <span>{historyReady ? 'loaded' : 'loading'}:{valueStyle(useSensorDisplayValue(7)).state}</span>
    }
    render(<QueryClientProvider client={client()}><DashboardStoreProvider value={createDashboardStore()}><Probe /></DashboardStoreProvider></QueryClientProvider>)
    await waitFor(() => expect(screen.getByText('loaded:nodata')).toBeTruthy())
  })
})
