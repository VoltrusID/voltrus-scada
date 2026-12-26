import { useTranslation } from 'react-i18next'

interface Props {
  /** The server has no tags at all; false: only this screen has none. */
  noTags: boolean
  /** May add devices and edit screens. */
  canConfigure: boolean
  onQuickStart: () => void
  onAddDevice: () => void
  /** Add tags to this screen; absent where that is not possible. */
  onAddSource?: () => void
}

const button: React.CSSProperties = {
  padding: '9px 16px', borderRadius: 8, border: '1px solid var(--border)', background: 'transparent',
  color: 'var(--fg)', fontSize: 13, fontWeight: 600, fontFamily: 'var(--font-ui)', cursor: 'pointer',
}
const primary: React.CSSProperties = { ...button, borderColor: 'var(--cyan)', background: 'var(--cyan)', color: 'var(--on-accent)' }

/** Shown in place of a blank dashboard: what to do next, for those who may do it, and who to ask for the rest. */
export function DashboardEmptyState({ noTags, canConfigure, onQuickStart, onAddDevice, onAddSource }: Props) {
  const { t } = useTranslation()
  const title = noTags ? t('dashboard.empty.noTagsTitle') : t('dashboard.empty.screenTitle')
  const text = noTags
    ? canConfigure ? t('dashboard.empty.noTagsConfigure') : t('dashboard.empty.noTagsReadOnly')
    : canConfigure ? t('dashboard.empty.screenConfigure') : t('dashboard.empty.screenReadOnly')
  return (
    <section aria-label={title} data-testid="dashboard-empty" style={{ flex: 1, display: 'flex', alignItems: 'center', justifyContent: 'center', padding: '48px 16px' }}>
      <div style={{ maxWidth: 460, textAlign: 'center' }}>
        <div aria-hidden style={{
          width: 48, height: 48, margin: '0 auto 16px', borderRadius: 12, display: 'flex', alignItems: 'center', justifyContent: 'center',
          background: 'var(--card)', border: '1px solid var(--border)', color: 'var(--muted)',
        }}>
          <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><rect x="3" y="3" width="7" height="9" rx="1" /><rect x="14" y="3" width="7" height="5" rx="1" /><rect x="14" y="12" width="7" height="9" rx="1" /><rect x="3" y="16" width="7" height="5" rx="1" /></svg>
        </div>
        <h2 style={{ margin: '0 0 8px', fontSize: 18, fontWeight: 700, color: 'var(--fg)' }}>{title}</h2>
        <p style={{ margin: 0, fontSize: 14, lineHeight: 1.55, color: 'var(--muted)' }}>{text}</p>
        {canConfigure && (
          <div style={{ display: 'flex', flexWrap: 'wrap', justifyContent: 'center', gap: 10, marginTop: 20 }}>
            {noTags && <button type="button" onClick={onQuickStart} style={primary}>{t('dashboard.empty.quickStart')}</button>}
            {noTags && <button type="button" onClick={onAddDevice} style={button}>{t('dashboard.empty.addDevice')}</button>}
            {!noTags && onAddSource && <button type="button" onClick={onAddSource} style={primary}>{t('dashboard.addSource')}</button>}
          </div>
        )}
      </div>
    </section>
  )
}
