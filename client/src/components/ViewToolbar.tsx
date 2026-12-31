import { useState, useEffect } from 'react'
import { useTranslation } from 'react-i18next'
import { HistoryRangeBar } from '../CustomRangePicker'

const useIsMobile = () => {
  const [mobile, setMobile] = useState(window.innerWidth <= 768)
  useEffect(() => {
    const mq = window.matchMedia('(max-width: 768px)')
    const handler = (e: MediaQueryListEvent) => setMobile(e.matches)
    mq.addEventListener('change', handler)
    return () => mq.removeEventListener('change', handler)
  }, [])
  return mobile
}

const VIEWS = [['cards', 'nav.cards'], ['canvas', 'nav.canvas'], ['twin', 'footer.viewTwin'], ['scada', 'nav.scada']] as const

interface Props {
  viewMode: 'cards' | 'canvas' | 'twin' | 'scada'
  onViewModeChange: (mode: 'cards' | 'canvas' | 'twin' | 'scada') => void
  mode: 'live' | 'history' | 'system' | 'flows' | 'tags' | 'assets' | 'scripts'
  onModeChange: (mode: 'live' | 'history') => void
  turbo: boolean
  onToggleTurbo: () => void
  scadaToolbarSlot?: React.ReactNode
}

export function ViewToolbar({
  viewMode, onViewModeChange,
  mode, onModeChange,
  turbo, onToggleTurbo,
  scadaToolbarSlot,
}: Props) {
  const isMobile = useIsMobile()
  const { t } = useTranslation()

  const live = viewMode !== 'twin' && viewMode !== 'scada'
  const views = (
    <div className="vt-seg" role="group" aria-label={t('nav.view')}>
      {VIEWS.map(([id, key]) => <button key={id} aria-pressed={viewMode === id} onClick={() => onViewModeChange(id)}>{t(key)}</button>)}
    </div>
  )
  const modes = live && (
    <>
      <div className="vt-seg" role="group" aria-label={t('nav.time')}>
        <button aria-pressed={mode === 'live'} onClick={() => onModeChange('live')}>{t('nav.live')}</button>
        <button aria-pressed={mode === 'history'} onClick={() => onModeChange('history')}>{t('nav.history')}</button>
      </div>
      {mode === 'live' && <button className={`vt-btn sm${turbo ? ' on' : ''}`} aria-pressed={turbo} onClick={onToggleTurbo} title={turbo ? 'Turbo ON' : 'Turbo OFF'}>Turbo</button>}
    </>
  )

  if (isMobile) {
    return (
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '8px 12px', borderBottom: '1px solid var(--border)', overflowX: 'auto' }} className="screen-tabs-scroll">
        {views}{modes}{viewMode === 'scada' && scadaToolbarSlot}
      </div>
    )
  }
  return <>{viewMode === 'scada' && scadaToolbarSlot}{modes}{views}</>
}

/** The range of the History mode, on its own line under the screen tabs. */
export function HistoryBar({ range, onRangeChange, detail, onDetailChange, agg }: {
  range: string
  onRangeChange: (range: string) => void
  detail: 'auto' | 'full'
  onDetailChange: (d: 'auto' | 'full') => void
  agg: string
}) {
  return (
    <div style={{ display: 'flex', alignItems: 'center', padding: '8px 28px', borderBottom: '1px solid var(--border)', flexShrink: 0, overflowX: 'auto' }}>
      <HistoryRangeBar range={range} onChange={onRangeChange} detail={detail} onDetailChange={onDetailChange} agg={agg} />
    </div>
  )
}
