// What a new customer meets first: the sign-in help, the empty dashboard, and
// tags that have no reading yet.
import { afterEach, describe, expect, it, vi } from 'vitest'
import { render, screen, fireEvent, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ComponentProps, ReactNode } from 'react'
import { LoginScreen } from '../../src/LoginScreen'
import { DEFAULT_BRANDING } from '../../src/edition'
import { MainContent } from '../../src/components/MainContent'
import { SensorCard } from '../../src/SensorCard'
import { createDashboardStore, DashboardStoreProvider } from '../../src/store/dashboardStore'
import { getWidgetComponent } from '../../src/scada2/widgets/registry'
import type { WidgetProps } from '../../src/scada2/widgets/types'
import '../../src/scada2/widgets/GaugeWidget'
import '../../src/scada2/widgets/SemicircleGaugeWidget'
import '../../src/scada2/widgets/MeterWidget'
import '../../src/scada2/widgets/DonutWidget'
import '../../src/scada2/widgets/BarWidget'
import '../../src/scada2/widgets/ProgressBarWidget'
import '../../src/scada2/widgets/BigNumberWidget'
import '../../src/scada2/widgets/PIDFaceplateWidget'
import '../../src/scada2/widgets/SliderWidget'
import type { SensorConfig, SensorData } from '../../src/types'

const sensor = {
  id: 1, key: 'level', name: 'Level', unit: '', color: '#3b82f6', decimals: 2, base_val: 0, min_val: 0, max_val: 100,
  warn_val: 0, crit_val: 0, source_type: 'modbus', source_config: '{}', device_id: 'plc', chart_type: 'gauge',
} as SensorConfig

const reading = (over: Partial<SensorData>) => ({ id: 1, key: 'level', value: 42, warn: 0, crit: 0, source_type: 'modbus', status: 'normal', ...over }) as SensorData
const OFFLINE = reading({ value: null as unknown as number, status: 'offline' })

afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks() })

describe('sign-in help', () => {
  const open = (body: object) => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify(body))))
    render(<LoginScreen onLogin={() => {}} onExternalLogin={() => {}} error="" branding={DEFAULT_BRANDING} />)
  }

  it('names the user and where the password file is', async () => {
    open({ providers: [], login_hint: null, first_sign_in: 'windows_station' })
    const help = await screen.findByRole('region', { name: 'First time here?' })
    expect(help.textContent).toContain('Sign in as admin')
    expect(within(help).getByText('%ProgramData%\\Voltrus SCADA\\initial-admin-password')).toBeTruthy()
  })

  it('names the file only, when the folder is the site\'s own', async () => {
    open({ first_sign_in: 'data_folder' })
    expect((await screen.findByRole('region', { name: 'First time here?' })).textContent).toContain('in the file initial-admin-password')
  })

  it('gives way to the configured hint, and is absent otherwise', async () => {
    open({ login_hint: 'Demo: guest / demo', first_sign_in: 'windows_station' })
    expect(await screen.findByText('Demo: guest / demo')).toBeTruthy()
    expect(screen.queryByText('First time here?')).toBeNull()
  })
})

describe('a dashboard without tags', () => {
  const show = (over: Partial<ComponentProps<typeof MainContent>>) => {
    const spies = { onQuickStart: vi.fn(), onAddDevice: vi.fn(), onAddSource: vi.fn() }
    const none = () => {}
    const props = {
      viewMode: 'cards', mode: 'live', screenSensors: [], sensors: [], effectiveLayouts: { lg: [], md: [], sm: [], xs: [] }, canvasLayouts: [],
      editMode: false, activeScreen: 'all', gap: 12, editingId: null, setEditingId: none, setSelectedSensor: none, onLayoutChange: none,
      onCanvasLayoutChange: none, onSave: none, onDelete: none, forcedBreakpoint: null, shortcuts: {}, scadaEquipment: [], scadaConnections: [],
      scadaLoaded: true, twinLayouts: [], twinCamera: null, twinConnections: [], isAdmin: true, tagsLoaded: true, ...spies, ...over,
    } as unknown as ComponentProps<typeof MainContent>
    render(<QueryClientProvider client={new QueryClient()}><MainContent {...props} /></QueryClientProvider>)
    return spies
  }

  it.each(['cards', 'canvas'] as const)('sends someone who may add devices to Quick Start or the devices (%s)', viewMode => {
    const spies = show({ viewMode })
    expect(screen.getByRole('heading', { name: 'No devices yet' })).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Quick Start' }))
    fireEvent.click(screen.getByRole('button', { name: 'Add a device' }))
    expect(spies.onQuickStart).toHaveBeenCalledOnce()
    expect(spies.onAddDevice).toHaveBeenCalledOnce()
  })

  it('tells an operator or viewer whom to ask, without buttons', () => {
    show({ isAdmin: false })
    expect(screen.getByText(/ask an administrator/)).toBeTruthy()
    expect(screen.queryByRole('button')).toBeNull()
  })

  it('on an empty screen of a server with tags, offers to add tags', () => {
    const spies = show({ sensors: [sensor], activeScreen: 'pumps' })
    expect(screen.getByRole('heading', { name: 'Nothing on this screen yet' })).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Quick Start' })).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Add Source' }))
    expect(spies.onAddSource).toHaveBeenCalledOnce()
  })

  it('says nothing while the tags are loading or could not be loaded', () => {
    show({ tagsLoaded: false })
    expect(screen.queryByTestId('dashboard-empty')).toBeNull()
  })
})

describe('a tag without a reading', () => {
  /** Renders a gauge card with a canvas that records what is drawn on it. */
  function drawCard(value: SensorData | undefined) {
    const text: string[] = []
    const lines = { count: 0 }
    const ctx = new Proxy({}, {
      get: (_, k) => k === 'fillText' ? (s: string) => { text.push(s) } : k === 'lineTo' ? () => { lines.count++ } : () => {},
      set: () => true,
    })
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockImplementation((() => ctx) as never)
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({ width: 300, height: 150 } as DOMRect)
    const store = createDashboardStore()
    // The trend still holds points from before the device went offline.
    if (value) store.mergeSensorData([{ id: 1, points: [{ value: 41, ts: 1 }, { value: 42, ts: 2 }], value }])
    const wrapper = ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={new QueryClient()}><DashboardStoreProvider value={store}>{children}</DashboardStoreProvider></QueryClientProvider>
    )
    render(<SensorCard sensor={sensor} editMode={false} activeScreen="all" editingId={null} shortcut={undefined} loadSensorsForScreen={() => {}} setEditingId={() => {}} mode="live" />, { wrapper })
    return { text, needles: lines.count }
  }

  it('the gauge draws the needle and the number of a reading', () => {
    const { text, needles } = drawCard(reading({}))
    expect(needles).toBe(1)
    expect(text).toContain('42.00')
  })

  it.each([['offline', OFFLINE], ['never read', undefined]] as const)('the gauge has no needle and no number: %s', (_, value) => {
    const { text, needles } = drawCard(value)
    expect(needles).toBe(0)
    expect(text).toEqual(['—', '0', '100'])
  })

  it.each(['gauge', 'semicircle_gauge', 'meter', 'donut', 'bar', 'progress_bar', 'big_number', 'pid_faceplate', 'slider'] as const)('the SCADA %s shows dashes, not the minimum', type => {
    const Widget = getWidgetComponent(type) as React.ComponentType<WidgetProps>
    const props = (data?: SensorData) => ({
      instance: { id: 'w', type, sensorId: 1, sensorIds: [], x: 0, y: 0, width: 100, height: 100, config: {} },
      sensor: { ...sensor, min_val: 5 }, data, sensors: [sensor], currentValues: {}, editMode: false,
    }) as unknown as WidgetProps
    const { container, rerender } = render(<Widget {...props(OFFLINE)} />)
    expect(container.textContent).toContain('--')
    expect(container.textContent).not.toContain('5.00')
    expect(container.querySelector('polygon')).toBeNull()
    rerender(<Widget {...props(reading({}))} />)
    expect(container.textContent).toContain('42.00')
  })
})
