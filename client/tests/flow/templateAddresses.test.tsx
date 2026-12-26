// The tags of a vertical template had no register and never showed a value.
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { TemplateAddresses } from '../../src/TemplateAddresses'

const tag = (id: number, name: string, area: string, type: string) => ({
  id, key: `vt_plant:${name}`, name, device_id: 'vt_plant', source_type: 'modbus',
  source_config: JSON.stringify({ register_area: area, data_type: type, scale: 0.1 }),
})

describe('template addresses', () => {
  afterEach(() => { cleanup(); vi.unstubAllGlobals() })

  it('asks for the missing ones and adds them to the registers there are', async () => {
    let registers: any[] = [{ id: 1, name: 'FT-1', address: 40001, zero_based: false, register_type: 'uint16', register_area: 'holding', scale: 1 }]
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      if (init?.method === 'PUT') { registers = JSON.parse(String(init.body)).registers; return Response.json({ ok: true }) }
      if (url === '/api/v1/data-sources') return Response.json([
        tag(1, 'FT-1', 'holding', 'uint16'), tag(2, 'PH-1', 'input', 'float32'), tag(3, 'PMP1_RUN', 'coil', 'bool'),
        { ...tag(4, 'X', 'holding', 'uint16'), key: 'vt_other:X', device_id: 'vt_other' },
      ])
      return Response.json({ device: { id: 'vt_plant' }, registers })
    })
    vi.stubGlobal('fetch', fetchMock)
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } })
    render(<QueryClientProvider client={qc}><TemplateAddresses deviceId="vt_plant" /></QueryClientProvider>)

    const ph = await screen.findByLabelText('Address of PH-1')
    expect(screen.queryByLabelText('Address of FT-1')).toBeNull()
    expect(screen.queryByLabelText('Address of X')).toBeNull()
    fireEvent.change(ph, { target: { value: '70000' } })
    expect(screen.getByRole('alert').textContent).toContain('0 to 65535')
    fireEvent.change(ph, { target: { value: '30775' } })
    fireEvent.click(screen.getByRole('button', { name: 'Save 1 address' }))

    await waitFor(() => expect(screen.queryByLabelText('Address of PH-1')).toBeNull())
    expect(registers).toHaveLength(2)
    expect(registers[0]).toMatchObject({ name: 'FT-1', address: 40001, zero_based: false })
    expect(registers[1]).toEqual({ name: 'PH-1', address: 30775, zero_based: true, register_type: 'float32', register_area: 'input', scale: 0.1 })
    expect(screen.getByLabelText('Address of PMP1_RUN')).toBeTruthy()
  })
})
