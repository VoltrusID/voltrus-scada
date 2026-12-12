// Screen parts at runtime (docs/screen-format.md): shapes, text and images
// draw from their config; bindings drive fill level, colours, blink and the
// animation transform; click actions open popup screens, write values with
// the operate permission only, ask for numbers within limits; a disabled part
// does nothing; the design size and the settings row reach the 2D view.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { ScadaView } from '../../src/scada2/ScadaView'
import { createDashboardStore, DashboardStoreProvider } from '../../src/store/dashboardStore'
import { RoleContext } from '../../src/RoleContext'
import { roleAbilities } from '../../src/roles'
import * as ws from '../../src/api/websocket'

const sensors = [
  { id: 1, key: 'level', name: 'Tank level', device_id: 'demo', unit: '%', min_val: 0, max_val: 100, decimals: 1 },
  { id: 2, key: 'pump_cmd', name: 'Pump command', device_id: 'demo', unit: '', min_val: 0, max_val: 1, decimals: 0 },
  { id: 3, key: 'valve_sp', name: 'Valve setpoint', device_id: 'demo', unit: '%', min_val: 0, max_val: 100, decimals: 0 },
  { id: 4, key: 'fault', name: 'Pump fault', device_id: 'demo', unit: '', min_val: 0, max_val: 1, decimals: 0 },
]

const row = (screen: string, id: string, type: string, x: number, y: number, w: number, h: number, config: Record<string, any>, z = 0) => ({
  screen_id: screen, equipment_id: id, equipment_type: type, equipment_name: '', x, y, width: w, height: h, rotation: Number(config.rotation ?? 0),
  sensor_bindings: '[]', config: JSON.stringify({ ...config, z }),
})

const MAIN = [
  row('plant', 'tank', 'shape', 100, 100, 200, 300, {
    shape: 'rect', fill: '#3b82f6', stroke: '#333', fillBackground: '#ddd', fillPercent: 100,
    bindings: { fillPercent: { kind: 'tag', tag: 'demo/level' } },
  }, 0),
  row('plant', 'pipe', 'shape', 300, 240, 200, 20, { shape: 'polyline', points: [[0, 10], [200, 10]], strokeWidth: 6, dash: 'dash' }, 1),
  row('plant', 'pump', 'shape', 500, 200, 100, 100, {
    shape: 'ellipse', fill: '#bbb', blinkFill: '#f04646', label: 'Pump',
    bindings: { blink: { kind: 'expr', expr: '{demo/fault} > 0' } },
    actions: [{ do: 'open', screen: 'pump_popup', as: 'popup' }],
  }, 2),
  row('plant', 'lvl', 'text', 100, 420, 200, 30, {
    text: 'Level', format: '%.1f %%', fontFamily: 'Tahoma', fontWeight: 'bold',
    bindings: { value: { kind: 'tag', tag: 'demo/level' }, offsetX: { kind: 'expr', expr: '{demo/level} / 10' } },
  }, 3),
  row('plant', 'logo', 'image', 700, 100, 64, 64, { image: 'ab'.repeat(32), fit: 'contain', smooth: false }, 4),
  row('plant', 'sp', 'text', 700, 300, 120, 30, { text: 'Set valve', label: 'Set valve', actions: [{ do: 'input', tag: 'demo/valve_sp', min: 0, max: 100 }] }, 5),
  row('plant', 'locked', 'text', 700, 360, 120, 30, { text: 'Locked', label: 'Locked', disabled: true, actions: [{ do: 'write', tag: 'demo/pump_cmd', mode: 'set' }] }, 6),
  row('plant', '__screen', 'screen', 0, 0, 1280, 720, { kind: 'replace' }, 7),
]

const POPUP = [
  row('pump_popup', 'start', 'text', 20, 20, 120, 40, { text: 'START', label: 'Start', actions: [{ do: 'write', tag: 'demo/pump_cmd', mode: 'set' }] }, 0),
  row('pump_popup', 'stop', 'text', 160, 20, 120, 40, { text: 'STOP', label: 'Stop', actions: [{ do: 'write', tag: 'demo/pump_cmd', mode: 'reset', confirm: true }] }, 1),
  row('pump_popup', 'close', 'text', 20, 80, 120, 40, { text: 'Close', label: 'Close', actions: [{ do: 'close' }] }, 2),
  row('pump_popup', '__screen', 'screen', 400, 200, 320, 160, { kind: 'popup', modal: true, title: 'Pump P-1' }, 3),
]

function setup(role = 'operator', level = 42) {
  const store = createDashboardStore()
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  store.setWsConnected(true)
  const v = (id: number, key: string, value: number) => ({ id: String(id), points: [], value: { id, key, value, warn: 0, crit: 0, source_type: 'modbus', status: 'ok', ts_ms: Date.now() } })
  store.mergeSensorData([v(1, 'level', level), v(2, 'pump_cmd', 0), v(3, 'valve_sp', 10), v(4, 'fault', 1)] as any)
  const nav = vi.fn()
  const r = render(
    <QueryClientProvider client={qc}>
      <DashboardStoreProvider value={store}>
        <RoleContext.Provider value={roleAbilities(role)}>
          <ScadaView sensors={sensors as any} activeScreen="plant" scadaEquipment={MAIN as any} scadaConnections={[]} loaded
            onSave={async () => {}} onSensorClick={() => {}} isAdmin={false} screenName="Plant" onNavigateScreen={nav} />
        </RoleContext.Provider>
      </DashboardStoreProvider>
    </QueryClientProvider>,
  )
  return { store, nav, ...r }
}

let writes: [number, number][] = []

beforeEach(() => {
  writes = []
  vi.spyOn(ws, 'wsWriteTagResult').mockImplementation(async (id: number, value: number) => { writes.push([id, value]); return 'acked' })
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    const u = String(url)
    const body = u.includes('/screens/pump_popup/scada-equipment') ? { items: POPUP }
      : u.includes('/scada-connections') ? { items: [] }
      : []
    return new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } })
  }))
})
afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks() })

describe('screen parts at runtime', () => {
  it('draws shapes, text and images from their config and bindings', () => {
    setup()
    const shapes = screen.getAllByTestId('part-shape')
    expect(shapes.map(s => s.getAttribute('data-shape'))).toEqual(['rect', 'polyline', 'ellipse'])
    // Percent fill: the bound level clips the fill to 42 % from the bottom.
    const clip = shapes[0].querySelector('clipPath rect')!
    expect(Number(clip.getAttribute('height'))).toBeCloseTo(300 * 0.42)
    expect(Number(clip.getAttribute('y'))).toBeCloseTo(300 * 0.58)
    // Line style and width.
    const line = shapes[1].querySelector('polyline')!
    expect(line.getAttribute('stroke-dasharray')).toBe('36 18')
    expect(line.getAttribute('points')).toBe('0,10 200,10')
    // Blinking with a colour: the fill alternates (the fault is on).
    expect(shapes[2].querySelector('ellipse')!.getAttribute('class')).toContain('vt-blink-fill')
    // Value display through the format, moved by its bound offset.
    const text = screen.getAllByTestId('part-text')[0]
    expect(text.textContent).toBe('42.0 %')
    const moved = text.parentElement!.parentElement as HTMLElement
    expect(moved.style.transform).toMatch(/^translate\(4\.2px(, 0px)?\)$/)
    // Images come from the project's image library, hard pixels when smoothing is off.
    const img = screen.getByTestId('part-image') as HTMLImageElement
    expect(img.getAttribute('src')).toBe(`/api/v1/images/${'ab'.repeat(32)}`)
    expect(img.style.imageRendering).toBe('pixelated')
  })

  it('the settings row sets the design size and is never drawn', () => {
    setup()
    const stage = screen.getAllByTestId('part-shape')[0].closest('.react-draggable')!.parentElement as HTMLElement
    expect(stage.style.width).toBe('1280px')
    expect(stage.style.height).toBe('720px')
    expect(stage.querySelectorAll('.react-draggable').length).toBe(7)
  })

  it('a click opens a modal popup screen; its parts write, confirm and close it', async () => {
    setup()
    fireEvent.click(screen.getByRole('button', { name: 'Pump' }))
    const popup = await screen.findByTestId('screen-popup-pump_popup')
    expect(popup.getAttribute('aria-label')).toBe('Pump P-1')
    expect(popup.style.left).toBe('400px')
    expect(screen.getByTestId('screen-popup-backdrop')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Start' }))
    await waitFor(() => expect(writes).toEqual([[2, 1]]))
    // Stop asks first; cancelling writes nothing, confirming writes 0.
    fireEvent.click(screen.getByRole('button', { name: 'Stop' }))
    fireEvent.click(await screen.findByText('Cancel'))
    fireEvent.click(screen.getByRole('button', { name: 'Stop' }))
    fireEvent.click(await screen.findByTestId('screen-action-confirm'))
    await waitFor(() => expect(writes).toEqual([[2, 1], [2, 0]]))
    fireEvent.click(screen.getByRole('button', { name: 'Close' }))
    await waitFor(() => expect(screen.queryByTestId('screen-popup-pump_popup')).toBeNull())
  })

  it('number entry checks the limits before it writes', async () => {
    setup()
    fireEvent.click(screen.getByRole('button', { name: 'Set valve' }))
    const field = await screen.findByTestId('screen-action-entry')
    fireEvent.change(field, { target: { value: '150' } })
    expect(screen.getByText('At most 100')).toBeTruthy()
    expect((screen.getByTestId('screen-action-entry-ok') as HTMLButtonElement).disabled).toBe(true)
    fireEvent.change(field, { target: { value: '55' } })
    fireEvent.click(screen.getByTestId('screen-action-entry-ok'))
    await waitFor(() => expect(writes).toEqual([[3, 55]]))
  })

  it('a viewer cannot write; a disabled part does nothing', async () => {
    setup('viewer')
    fireEvent.click(screen.getByRole('button', { name: 'Set valve' }))
    await act(async () => {})
    expect(screen.queryByTestId('screen-action-entry')).toBeNull()
    expect(writes).toEqual([])
    expect(screen.queryByRole('button', { name: 'Locked' })).toBeNull()
    fireEvent.click(screen.getByText('Locked'))
    await act(async () => {})
    expect(writes).toEqual([])
  })
})
