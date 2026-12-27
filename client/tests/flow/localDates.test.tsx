import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MaintenanceTimeline } from '../../src/components/MaintenanceTimeline'

// A maintenance entry without a date got the UTC one: yesterday, on a morning in Jakarta.
describe('a maintenance entry without a date', () => {
  const zone = process.env.TZ
  beforeEach(() => {
    process.env.TZ = 'Asia/Jakarta'
    vi.useFakeTimers({ toFake: ['Date'], now: Date.parse('2026-12-26T23:30:00Z') })
  })
  afterEach(() => {
    cleanup()
    vi.useRealTimers()
    vi.unstubAllGlobals()
    if (zone === undefined) delete process.env.TZ
    else process.env.TZ = zone
  })

  it('is saved on the local day', async () => {
    const sent: string[] = []
    vi.stubGlobal('fetch', vi.fn(async (_url: unknown, init?: RequestInit) => {
      if (init?.body) sent.push(String(init.body))
      return new Response('[]', { headers: { 'content-type': 'application/json' } })
    }))
    render(<QueryClientProvider client={new QueryClient()}><MaintenanceTimeline assetId="a1" /></QueryClientProvider>)
    fireEvent.click(await screen.findByText('+ Add Entry'))
    fireEvent.change(screen.getByPlaceholderText('What was done...'), { target: { value: 'Oil change' } })
    fireEvent.change(screen.getByLabelText('Technician'), { target: { value: 'Sam' } })
    fireEvent.click(screen.getAllByRole('button').at(-1)!)
    await waitFor(() => expect(sent.length).toBe(1))
    expect(JSON.parse(sent[0]).performed_at).toBe('2026-12-27')
  })
})
