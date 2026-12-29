// Switching to a screen whose drawing is slow to arrive: the previous
// screen's picture must not stand under the new screen's name.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { ScadaView } from '../../src/scada2/ScadaView'
import { AlarmBanner } from '../../src/scada2/AlarmBanner'
import { createDashboardStore, DashboardStoreProvider } from '../../src/store/dashboardStore'
import { RoleContext } from '../../src/RoleContext'
import { roleAbilities } from '../../src/roles'

vi.mock('@tanstack/react-router', () => ({
  useNavigate: () => () => {},
  useRouterState: () => ({}),
}))

const label = (screenId: string, text: string) => ({
  screen_id: screenId, equipment_id: `${screenId}-label`, equipment_type: 'label', equipment_name: '',
  x: 0, y: 0, width: 200, height: 40, rotation: 0, sensor_bindings: '[]', config: JSON.stringify({ text, label: text }),
})

function wrap(children: React.ReactNode, qc: QueryClient) {
  return (
    <QueryClientProvider client={qc}>
      <DashboardStoreProvider value={createDashboardStore()}>
        <RoleContext.Provider value={roleAbilities('viewer')}>{children}</RoleContext.Provider>
      </DashboardStoreProvider>
    </QueryClientProvider>
  )
}

const newClient = () => new QueryClient({ defaultOptions: { queries: { retry: false } } })

describe('switching to a slow screen', () => {
  beforeEach(() => { vi.stubGlobal('fetch', vi.fn(async () => new Response('[]', { status: 200 }))) })
  afterEach(() => { vi.unstubAllGlobals() })

  it('drops the old picture at once and says it is loading', async () => {
    const qc = newClient()
    const view = (id: string, rows: unknown[], loaded: boolean) => wrap(
      <ScadaView sensors={[]} activeScreen={id} scadaEquipment={rows as any} scadaConnections={[]} loaded={loaded}
        onSave={async () => {}} onSensorClick={() => {}} isAdmin={false} screenName={id} />, qc)
    const r = render(view('wtp', [label('wtp', 'Process overview')], true))
    await screen.findByText('Process overview')
    expect(screen.queryByTestId('scada-loading')).toBeNull()

    r.rerender(view('filtration', [], false))
    expect(screen.queryByText('Process overview')).toBeNull()
    expect(screen.getByTestId('scada-loading')).toBeTruthy()

    r.rerender(view('filtration', [label('filtration', 'Filtration gallery')], true))
    await screen.findByText('Filtration gallery')
    expect(screen.queryByTestId('scada-loading')).toBeNull()
  })
})

describe('the alarm panel under the screen', () => {
  afterEach(() => { vi.unstubAllGlobals() })

  it('asks for the open alarms, so old ones count too', async () => {
    const alarm = (id: number) => ({
      id, source_key: `t${id}`, source_name: `Tag ${id}`, severity: 'warning', priority: 'warning', value: 2, threshold: 1,
      message: '', triggered_at: 1_700_000_000 + id, resolved_at: null, acknowledged_at: null, shelved_until: null, state: 'active', alarm_type: 'high',
    })
    const fetch = vi.fn(async (url: string) => new Response(
      JSON.stringify(url.includes('status=unresolved') ? Array.from({ length: 84 }, (_, i) => alarm(i + 1)) : []), { status: 200 }))
    vi.stubGlobal('fetch', fetch)
    render(wrap(<AlarmBanner />, newClient()))
    // Warnings and unacknowledged.
    await waitFor(() => expect(screen.getAllByText('84')).toHaveLength(2))
    expect(screen.getByText('+81 more')).toBeTruthy()
  })
})
