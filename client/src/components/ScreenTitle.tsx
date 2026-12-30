import { useMemo } from 'react'
import { useTranslation } from 'react-i18next'
import { useDashboardSelector } from '../store/dashboardStore'
import { alarmLevel } from '../valueStyle'
import type { SensorConfig } from '../types'

/** The open screen's name, how many tags it shows and how many are outside their limits. */
export function ScreenTitle({ name, sensors, history }: { name: string; sensors: SensorConfig[]; history: boolean }) {
  const { t } = useTranslation()
  const ids = useMemo(() => sensors.map(s => String(s.id)), [sensors])
  // A count, so the title re-renders only when it changes and not on every value.
  const outside = useDashboardSelector(state => {
    let n = 0
    for (const id of ids) { const l = alarmLevel(state.currentValues[id]?.status); if (l === 'warn' || l === 'crit') n++ }
    return n
  })
  return (
    <div className="vt-title">
      <div>
        <h1>{name}</h1>
        {sensors.length > 0 && (
          <p>{t('dashboard.tagCount', { count: sensors.length })} {history ? '' : outside > 0 ? t('dashboard.outsideLimits', { count: outside }) : t('dashboard.allWithinLimits')}</p>
        )}
      </div>
    </div>
  )
}
