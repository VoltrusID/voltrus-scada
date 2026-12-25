// After an InTouch import (Menu > InTouch Import > Import), the generated
// "Imported: <group>" screens stayed out of the tab bar until the page was
// reloaded: the project import did not refetch the cached screen list.
import { afterEach, describe, expect, it, vi } from 'vitest'
import { render, screen, waitFor, fireEvent } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { useScreens } from '../../src/queries/screens'
import { useApplyProjectYaml } from '../../src/queries/import_intouch'

function Probe() {
  const { data: screens = [] } = useScreens(true)
  const apply = useApplyProjectYaml()
  return (
    <div>
      <ul>{screens.map(s => <li key={s.id}>{s.name}</li>)}</ul>
      <button onClick={() => apply.mutate('screens: []\n')}>Import</button>
      {apply.isSuccess && <span>done</span>}
    </div>
  )
}

describe('project import refreshes the client', () => {
  afterEach(() => { vi.unstubAllGlobals() })

  it('shows the imported screens without a page reload', async () => {
    let imported = false
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      if (url.startsWith('/api/v1/project/import') && init?.method === 'POST') {
        imported = true
        return Response.json({ dry_run: false, totals: { create: 3, update: 0, delete: 0, unchanged: 0 }, sections: {}, warnings: [] })
      }
      if (url === '/api/v1/screens') {
        const list = [{ id: 'main', name: 'Main' }]
        if (imported) list.push({ id: 'imported_utilities', name: 'Imported: Utilities' })
        return Response.json(list)
      }
      return Response.json({})
    })
    vi.stubGlobal('fetch', fetchMock)
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } })
    render(<QueryClientProvider client={qc}><Probe /></QueryClientProvider>)

    await waitFor(() => expect(screen.getByText('Main')).toBeTruthy())
    expect(screen.queryByText('Imported: Utilities')).toBeNull()

    fireEvent.click(screen.getByRole('button', { name: 'Import' }))
    await waitFor(() => expect(screen.getByText('done')).toBeTruthy())
    await waitFor(() => expect(screen.getByText('Imported: Utilities')).toBeTruthy())
  })
})
