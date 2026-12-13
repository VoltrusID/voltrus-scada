// 3D screens at runtime without WebGL2 (jsdom has none): the plant is shown
// as live cards per area, a click opens the same faceplate popup as the 2D
// drawing, and an area links back to its 2D screen.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { Scene3DView } from '../../src/scene3d/Scene3DView'
import { createDashboardStore, DashboardStoreProvider } from '../../src/store/dashboardStore'
import { RoleContext } from '../../src/RoleContext'
import { roleAbilities } from '../../src/roles'
import { loadLayoutFromAPI } from '../../src/scada2/engine/layout'

const sensors = [
  { id: 1, key: 'lt', name: 'Tank level', device_id: 'demo', unit: '%', min_val: 0, max_val: 100, decimals: 0 },
  { id: 2, key: 'run', name: 'Pump running', device_id: 'demo', unit: '', min_val: 0, max_val: 1, decimals: 0 },
  { id: 3, key: 'tt', name: 'Temperature', device_id: 'demo', unit: '°C', min_val: 0, max_val: 100, decimals: 1 },
]

const row = (screen: string, id: string, type: string, x: number, y: number, w: number, h: number, config: Record<string, any>, sensorIds: number[] = [], z = 0) => ({
  screen_id: screen, equipment_id: id, equipment_type: type, equipment_name: '', x, y, width: w, height: h, rotation: 0,
  sensor_bindings: JSON.stringify(sensorIds), config: JSON.stringify({ ...config, z }),
})

const SCENE = [
  row('plant_3d', '__screen', 'screen', 0, 0, 1920, 1080, { kind: 'replace', view: '3d', title: 'Demo plant 3D' }, [], 0),
  row('plant_3d', 'tanks', 'area3d', 0, 0, 20, 10, { title: 'Tank farm', screen: 'tank_2d' }, [], 1),
  row('plant_3d', 'tk1', 'model3d', -3, 0, 3, 3, {
    model: 'tank', label: 'TK-1', format: '%.0f %%', format2: '%.1f °C',
    bindings: { level: { kind: 'tag', tag: 'demo/lt' }, value: { kind: 'tag', tag: 'demo/lt' }, value2: { kind: 'tag', tag: 'demo/tt' } },
    actions: [{ do: 'open', screen: 'tk1_popup', as: 'popup' }],
  }, [1, 3], 2),
  row('plant_3d', 'p1', 'model3d', 3, 0, 1.6, 0.7, {
    model: 'pump', label: 'P-1', bindings: { state: { kind: 'expr', expr: '{demo/run} > 0 ? "running" : "stopped"' } },
  }, [2], 3),
  row('plant_3d', 'line', 'pipe3d', 0, 0, 6, 1, { points: [[-3, 0.5, 0], [3, 0.5, 0]], bindings: { flow: { kind: 'expr', expr: '{demo/run} > 0' } } }, [], 4),
]

const POPUP = [
  row('tk1_popup', 'title', 'text', 10, 10, 200, 30, { text: 'TK-1 faceplate' }, [], 0),
  row('tk1_popup', '__screen', 'screen', 600, 200, 400, 300, { kind: 'popup', title: 'TK-1' }, [], 1),
]

function setup(status = 'ok') {
  const store = createDashboardStore()
  store.setWsConnected(true)
  const v = (id: number, key: string, value: number, st = 'ok') => ({ id: String(id), points: [], value: { id, key, value, warn: 0, crit: 0, source_type: 'modbus', status: st, ts_ms: Date.now() } })
  store.mergeSensorData([v(1, 'lt', 64, status), v(2, 'run', 1), v(3, 'tt', 21.37)] as any)
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  const nav = vi.fn()
  render(
    <QueryClientProvider client={qc}>
      <DashboardStoreProvider value={store}>
        <RoleContext.Provider value={roleAbilities('operator')}>
          <Scene3DView rows={loadLayoutFromAPI(SCENE as any, []).widgets} sensors={sensors as any} screenName="Plant 3D"
            activeScreen="plant_3d" isAdmin={false} onNavigate={nav} />
        </RoleContext.Provider>
      </DashboardStoreProvider>
    </QueryClientProvider>,
  )
  return { nav }
}

beforeEach(() => {
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    const u = String(url)
    const body = u.includes('/screens/tk1_popup/scada-equipment') ? { items: POPUP } : u.includes('/scada-connections') ? { items: [] } : []
    return new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } })
  }))
})
afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks() })

describe('3D screen without WebGL2', () => {
  it('shows the plant as live cards per area', () => {
    setup()
    expect(screen.getByTestId('scene3d-fallback')).toBeTruthy()
    expect(screen.getByText('Demo plant 3D')).toBeTruthy()
    expect(screen.getByText('Tank farm')).toBeTruthy()
    const tank = screen.getByText('TK-1').closest('button')!
    expect(tank.textContent).toContain('64 %')
    expect(tank.textContent).toContain('21.4 °C')
    expect(screen.getByText('P-1').closest('button')!.textContent).toContain('running')
  })

  it('a click opens the faceplate popup of the 2D screens', async () => {
    setup()
    fireEvent.click(screen.getByText('TK-1').closest('button')!)
    await waitFor(() => expect(screen.getByTestId('screen-popup-tk1_popup')).toBeTruthy())
    expect(screen.getByRole('dialog', { name: 'TK-1' })).toBeTruthy()
  })

  it('an area links to its 2D screen', () => {
    const { nav } = setup()
    fireEvent.click(screen.getByText('2D screen'))
    expect(nav).toHaveBeenCalledWith('tank_2d', undefined)
  })

  it('equipment whose tags are in alarm is marked', () => {
    setup('crit')
    expect(screen.getByText('TK-1').closest('button')!.className).toContain('hmi-blink')
  })
})
