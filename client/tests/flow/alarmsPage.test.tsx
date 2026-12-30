import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ReactNode } from 'react'
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'

vi.mock('@tanstack/react-router', () => ({ useNavigate: () => () => {}, useRouterState: () => ({}) }))

import { AlarmsPage } from '../../src/AlarmsPage'
import { RoleContext } from '../../src/RoleContext'
import { roleAbilities } from '../../src/roles'
import { createDashboardStore, DashboardStoreProvider } from '../../src/store/dashboardStore'

const alarm = (id: number, o = {}) => ({
  id, source_key: 'pt501', source_name: 'Network pressure', severity: 'warning', priority: 'warning', value: 2.46, threshold: 2.5, message: 'm',
  triggered_at: 1_798_600_000 + id, resolved_at: null, acknowledged_at: null, acknowledged_by: null, shelved_until: null, shelved_reason: null, alarm_type: 'low', ...o,
})
const TAG = { id: 7, key: 'pt501', name: 'Network pressure', unit: 'bar', decimals: 2, min_val: 0, max_val: 8, warn_val: 6, crit_val: 7, chart_type: 'sparkline', source_type: 'modbus', color: '#fff', source_config: '{"alarm_action":"Start P-501B."}' }

function setup(role: string, alarms: unknown[], refuse?: (url: string) => boolean) {
  const calls: string[] = []
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    if (init?.method === 'POST') { calls.push(url); return new Response(refuse?.(url) ? '{"error":"no"}' : '{}', { status: refuse?.(url) ? 500 : 200 }) }
    if (url.includes('status=unresolved')) return new Response(JSON.stringify(alarms))
    if (url.includes('data-sources') || url.includes('sensors')) return new Response(JSON.stringify([TAG]))
    return new Response('[]')
  }))
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  const wrap = (c: ReactNode) => <QueryClientProvider client={qc}><RoleContext.Provider value={roleAbilities(role)}><DashboardStoreProvider value={createDashboardStore()}>{c}</DashboardStoreProvider></RoleContext.Provider></QueryClientProvider>
  render(wrap(<AlarmsPage onClose={() => {}} />))
  return calls
}

describe('the alarms page', () => {
  afterEach(() => { vi.unstubAllGlobals() })

  it('shows repeats once, in words, with what to do, and acknowledges every one of them', async () => {
    const calls = setup('operator', [alarm(1), alarm(2), alarm(3)])
    await waitFor(() => expect(screen.getByText('Network pressure is low')).toBeTruthy())
    expect(screen.getByText('1 alarm needs you')).toBeTruthy()
    await waitFor(() => expect(screen.getByText('2.46 bar. Low limit 2.50 bar.')).toBeTruthy())
    expect(screen.getByText('Start P-501B.')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Acknowledge all 3' }))
    await waitFor(() => expect(calls).toHaveLength(3))
    expect(calls.map(c => c.match(/alarms\/(\d)\/acknowledge/)?.[1]).sort()).toEqual(['1', '2', '3'])
  })

  it('stops acknowledging at the first the server refuses', async () => {
    const calls = setup('operator', [alarm(1), alarm(2), alarm(3)], () => true)
    fireEvent.click(await screen.findByRole('button', { name: 'Acknowledge all 3' }))
    await waitFor(() => expect(calls).toHaveLength(1))
    await new Promise(r => setTimeout(r, 30))
    expect(calls).toHaveLength(1)
  })

  it('shelves with a time and a reason', async () => {
    const calls = setup('operator', [alarm(1)])
    const panel = await screen.findByRole('complementary')
    fireEvent.click(within(panel).getByRole('button', { name: 'Shelve' }))
    fireEvent.click(within(panel).getByRole('button', { name: 'Shelve' }))
    await waitFor(() => expect(calls).toEqual(['/api/v1/alarms/1/shelf']))
  })

  it('gives a viewer no buttons that change an alarm', async () => {
    setup('viewer', [alarm(1)])
    await waitFor(() => expect(screen.getByText('Network pressure is low')).toBeTruthy())
    expect(screen.queryByRole('button', { name: /acknowledge|shelve$/i })).toBeNull()
  })
})
