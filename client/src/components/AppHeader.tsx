import { useState, useEffect, useLayoutEffect, useCallback, useRef } from 'react'
import { useTranslation } from 'react-i18next'
import { displayShortcut } from '../styles'
import { fitTabs } from '../fitTabs'
import { useTheme } from '../ThemeContext'
import type { BrandingSettings } from '../edition'
import type { Screen } from '../types'
import { UnifiedBell } from './UnifiedBell'
import { useRole } from '../RoleContext'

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

/** Phone screen tabs. */
const INLINE_TAB: React.CSSProperties = {
  padding: '0 14px', height: 44, fontSize: 14, fontWeight: 500, whiteSpace: 'nowrap', flexShrink: 0,
  color: 'var(--text-dim)', borderBottom: '3px solid transparent', display: 'flex', alignItems: 'center', gap: 6,
}
const INLINE_TAB_ACTIVE: React.CSSProperties = { ...INLINE_TAB, borderBottomColor: 'var(--cyan)', color: 'var(--text)', fontWeight: 600 }

interface MenuItem {
  label: string
  icon: React.ReactNode
  onClick: () => void
  shortcut?: string
  danger?: boolean
  current?: boolean
}

interface Props {
  branding: BrandingSettings
  editMode: boolean
  onBrandingClick: () => void
  activeAlarmCount: number
  /** The active alarm count could not be fetched. */
  alarmsUnavailable?: boolean
  effectiveNavShortcuts: Record<string, string>
  showShortcutsPanel: boolean
  onToggleShortcutsPanel: () => void
  shortcutsPanel: React.ReactNode
  /** First path segment of the open page ('' for the screens). */
  page: string
  onSettingsClick: () => void
  onDataManagerClick: () => void
  onFlowsClick: () => void
  onTagsClick: () => void
  onAssetsClick: () => void
  onScriptsClick: () => void
  /** May configure (admin, demo): edit mode and the configuration tools. */
  isAdmin: boolean
  /** May operate (operator and up): the Flows list, to start and stop flows. */
  canOperate?: boolean
  username: string
  onLogout: () => void
  /** Opens two-step sign-in; absent for an account that cannot have it. */
  onTwoStep?: () => void
  onAlarmPanelToggle: () => void
  onCommandPanelToggle: () => void
  onExportClick: () => void
  onShiftHandoverToggle: () => void
  onSnapshotsClick: () => void
  onAuditPanelToggle: () => void
  onImportWizardClick: () => void
  onNodeRedWizardClick: () => void
  onInTouchWizardClick: () => void
  onMqttPanelClick: () => void
  onEdrPanelClick: () => void
  onSystemClick: () => void
  // Screen tabs (new)
  screens: Screen[]
  activeScreen: string
  onTabClick: (screenId: string) => void
  onRenameScreen: (id: string, name: string) => void
  onDeleteScreen: (id: string, name: string) => void
  onAddScreen: () => void
  onAddSource: () => void
  canAddSource: boolean
  onAutoArrange?: () => void
  onToggleEditMode: () => void
  /** Leave the open page for the current screen. */
  onScreensClick: () => void
  /** View and mode controls, at the right of the screen tabs. */
  controls?: React.ReactNode
  /** The 2D and 3D views edit their screen with their own button: here Edit only changes the list of screens. */
  editsScreenListOnly?: boolean
}

/* ── Dropdown menu ── */
function ActionMenu({ items, label, className, children, align = 'right', header }: {
  items: MenuItem[]
  label: string
  className: string
  children: React.ReactNode
  align?: 'left' | 'right'
  header?: React.ReactNode
}) {
  const [open, setOpen] = useState(false)
  const ref = useRef<HTMLDivElement>(null)

  useEffect(() => {
    if (!open) return
    const away = (e: MouseEvent) => { if (ref.current && !ref.current.contains(e.target as Node)) setOpen(false) }
    const esc = (e: KeyboardEvent) => { if (e.key === 'Escape') setOpen(false) }
    document.addEventListener('mousedown', away)
    window.addEventListener('keydown', esc)
    return () => { document.removeEventListener('mousedown', away); window.removeEventListener('keydown', esc) }
  }, [open])

  return (
    <div style={{ position: 'relative', display: 'flex', alignItems: 'center' }} ref={ref}>
      <button className={className} onClick={() => setOpen(o => !o)} aria-label={label} title={label} aria-haspopup="menu" aria-expanded={open}>{children}</button>
      {open && (
        <div role="menu" className="vt-menu" style={align === 'left' ? { left: 0 } : { right: 0 }}>
          {header}
          {items.map(item => (
            <button key={item.label} role="menuitem" className={item.danger ? 'danger' : undefined} aria-current={item.current ? 'page' : undefined}
              onClick={() => { setOpen(false); item.onClick() }}>
              {item.icon && <span className="ico">{item.icon}</span>}
              <span>{item.label}</span>
              {item.shortcut && <kbd>{displayShortcut(item.shortcut)}</kbd>}
            </button>
          ))}
        </div>
      )}
    </div>
  )
}

const Chevron = () => <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" aria-hidden><path d="m6 9 6 6 6-6" /></svg>

/** Screen tabs that fit in the bar; the rest open from a menu. The open screen always keeps its tab. */
function ScreenTabs({ tabs, active, onSelect, extra, moreLabel }: {
  tabs: { id: string; label: string; shortcut?: string }[]
  active: string
  onSelect: (id: string) => void
  extra?: React.ReactNode
  moreLabel: (n: number) => string
}) {
  const boxRef = useRef<HTMLDivElement>(null)
  const measureRef = useRef<HTMLDivElement>(null)
  const [fit, setFit] = useState<{ widths: number[]; room: number }>({ widths: [], room: Infinity })
  const names = tabs.map(x => x.label).join('\n')

  useLayoutEffect(() => {
    const box = boxRef.current, row = measureRef.current
    if (!box || !row) return
    const measure = () => setFit({ widths: [...row.children].map(c => (c as HTMLElement).offsetWidth), room: box.clientWidth })
    measure()
    if (typeof ResizeObserver === 'undefined') return
    // The row changes width when the web font arrives, the box when the window does.
    const ro = new ResizeObserver(measure)
    ro.observe(box); ro.observe(row)
    return () => ro.disconnect()
  }, [names])

  const shown = fitTabs(fit.widths, tabs.findIndex(x => x.id === active), fit.room - (extra ? 90 : 0), tabs.length)
  const hidden = tabs.filter((_, i) => !shown.has(i))
  return (
    <div className="vt-tabs" ref={boxRef}>
      <div className="vt-tabs-measure" ref={measureRef} aria-hidden>
        {tabs.map(x => <span key={x.id} className="vt-tab" style={{ fontWeight: 600 }}>{x.label}</span>)}
      </div>
      <div role="tablist" style={{ display: 'flex' }}>
        {tabs.map((x, i) => shown.has(i) && (
          <button key={x.id} role="tab" className="vt-tab" aria-selected={x.id === active} onClick={() => onSelect(x.id)}
            title={x.shortcut ? `${x.label}  ${displayShortcut(x.shortcut)}` : undefined}>{x.label}</button>
        ))}
      </div>
      {hidden.length > 0 && (
        <ActionMenu className="vt-tab" align="left" label={moreLabel(hidden.length)}
          items={hidden.map(x => ({ label: x.label, icon: null, shortcut: x.shortcut, onClick: () => onSelect(x.id) }))}>
          {moreLabel(hidden.length)}<Chevron />
        </ActionMenu>
      )}
      {extra}
    </div>
  )
}

/* ── Inline SVG icons (small, 14px) ── */
const Icons = {
  moon: <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden><path d="M20.985 12.486a9 9 0 1 1-9.473-9.472c.405-.022.617.46.402.803a6 6 0 0 0 8.268 8.268c.344-.215.825-.004.803.401" /></svg>,
  sun: <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" aria-hidden><circle cx="12" cy="12" r="4" /><path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41" /></svg>,
  keyboard: <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden><rect x="2" y="4" width="20" height="16" rx="2" /><path d="M6 8h.01M10 8h.01M14 8h.01M18 8h.01M8 12h.01M12 12h.01M16 12h.01M7 16h10" /></svg>,
  gear: <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden><path d="M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915" /><circle cx="12" cy="12" r="3" /></svg>,
  plus: <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" aria-hidden><path d="M5 12h14M12 5v14" /></svg>,
  trash: <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden><path d="M3 6h18M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2M10 11v6M14 11v6" /></svg>,
  bell: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><path d="M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.73 21a2 2 0 0 1-3.46 0"/></svg>,
  tag: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/></svg>,
  layers: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><path d="M12 2L2 7l10 5 10-5-10-5z"/><path d="M2 17l10 5 10-5"/><path d="M2 12l10 5 10-5"/></svg>,
  db: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><ellipse cx="12" cy="5" rx="9" ry="3"/><path d="M21 12c0 1.66-4 3-9 3s-9-1.34-9-3"/><path d="M3 5v14c0 1.66 4 3 9 3s9-1.34 9-3V5"/></svg>,
  download: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" y1="15" x2="12" y2="3"/></svg>,
  upload: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" y1="3" x2="12" y2="15"/></svg>,
  save: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><path d="M19 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11l5 5v11a2 2 0 0 1-2 2z"/><polyline points="17 21 17 13 7 13 7 21"/><polyline points="7 3 7 8 15 8"/></svg>,
  audit: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/><line x1="16" y1="13" x2="8" y2="13"/><line x1="16" y1="17" x2="8" y2="17"/></svg>,
  settings: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/></svg>,
  mail: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><path d="M4 4h16c1.1 0 2 .9 2 2v12c0 1.1-.9 2-2 2H4c-1.1 0-2-.9-2-2V6c0-1.1.9-2 2-2z"/><polyline points="22,6 12,13 2,6"/></svg>,
  shield: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/></svg>,
  briefcase: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><rect x="2" y="7" width="20" height="14" rx="2" ry="2"/><path d="M16 21V5a2 2 0 0 0-2-2h-4a2 2 0 0 0-2 2v16"/></svg>,
  pen: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round"><path d="M12 20h9"/><path d="M16.5 3.5a2.121 2.121 0 0 1 3 3L7 19l-4 1 1-4L16.5 3.5z"/></svg>,
  clipboard: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round"><rect x="2" y="7" width="20" height="14" rx="2" ry="2"/><path d="M16 21V5a2 2 0 0 0-2-2h-4a2 2 0 0 0-2 2v16"/></svg>,
  lock: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/></svg>,
  logout: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/><polyline points="16 17 21 12 16 7"/><line x1="21" y1="12" x2="9" y2="12"/></svg>,
  bolt: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"/></svg>,
  more: <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round"><circle cx="12" cy="5" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="12" cy="19" r="1"/></svg>,
  code: <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round"><polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/></svg>,
}

export function AppHeader({
  branding, editMode, onBrandingClick,
  activeAlarmCount, alarmsUnavailable = false, effectiveNavShortcuts,
  showShortcutsPanel, onToggleShortcutsPanel, shortcutsPanel,
  page, onSettingsClick, onDataManagerClick, onFlowsClick, onTagsClick, isAdmin, canOperate = isAdmin,
  username, onLogout, onTwoStep, onAlarmPanelToggle, onCommandPanelToggle, onExportClick, onShiftHandoverToggle,
  onSnapshotsClick, onAuditPanelToggle, onImportWizardClick, onNodeRedWizardClick, onInTouchWizardClick, onMqttPanelClick, onEdrPanelClick, onAssetsClick, onScriptsClick, onSystemClick,
  // Screen tabs
  screens, activeScreen, onTabClick,
  onRenameScreen, onDeleteScreen, onAddScreen,
  onAddSource, canAddSource, onAutoArrange,
  onToggleEditMode, onScreensClick, controls, editsScreenListOnly = false,
}: Props) {
  const { t } = useTranslation()
  const { resolvedTheme, setTheme } = useTheme()
  // `isAdmin` above is any role that configures; the audit log is for admins only.
  const { isAdmin: isStrictAdmin } = useRole()
  const isMobile = useIsMobile()
  const [drawerOpen, setDrawerOpen] = useState(false)
  const closeDrawer = useCallback(() => setDrawerOpen(false), [])

  useEffect(() => {
    if (!drawerOpen) return
    const handler = (e: KeyboardEvent) => { if (e.key === 'Escape') closeDrawer() }
    window.addEventListener('keydown', handler)
    return () => window.removeEventListener('keydown', handler)
  }, [drawerOpen, closeDrawer])

  /* ── Pages in the top bar; the rest go under More ── */
  const pages = [
    { id: '', label: t('nav.screens'), onClick: onScreensClick },
    { id: 'alarms', label: t('nav.alarms'), onClick: onAlarmPanelToggle },
    ...(isAdmin ? [{ id: 'tags', label: t('nav.tags'), onClick: onTagsClick }] : []),
    // Shift handovers are read and written by operators (the server refuses viewers).
    ...(canOperate ? [{ id: 'shift', label: t('nav.shift'), onClick: onShiftHandoverToggle }] : []),
  ]
  const current = page === 'sensor' ? '' : page
  const actionItems: MenuItem[] = [
    { label: t('nav.dataManager'), icon: Icons.db, onClick: onDataManagerClick, current: page === 'data' },
    { label: t('nav.commands'), icon: Icons.pen, onClick: onCommandPanelToggle, current: page === 'commands' },
    ...(canOperate || isAdmin ? [{ label: t('nav.flows'), icon: Icons.layers, onClick: onFlowsClick, current: page === 'flows' }] : []),
    ...(isAdmin ? [
      { label: t('nav.assets'), icon: Icons.briefcase, onClick: onAssetsClick, current: page === 'assets' },
      { label: 'Scripts', icon: Icons.code, onClick: onScriptsClick, current: page === 'scripts' },
      { label: t('nav.system'), icon: Icons.settings, onClick: onSystemClick, current: page === 'system' },
    ] : []),
    { label: t('nav.export'), icon: Icons.download, onClick: onExportClick },
    ...(isAdmin ? [
      { label: t('nav.snapshots'), icon: Icons.save, onClick: onSnapshotsClick },
      { label: 'Import Data', icon: Icons.upload, onClick: onImportWizardClick },
      { label: 'Node-RED Import', icon: Icons.layers, onClick: onNodeRedWizardClick },
      { label: 'InTouch Import', icon: Icons.upload, onClick: onInTouchWizardClick },
      { label: 'MQTT Broker', icon: Icons.mail, onClick: onMqttPanelClick },
      { label: 'EDR Compat', icon: Icons.shield, onClick: onEdrPanelClick },
    ] : []),
    ...(isStrictAdmin ? [{ label: 'Audit Log', icon: Icons.audit, onClick: onAuditPanelToggle }] : []),
    ...(isAdmin && editsScreenListOnly ? [{ label: editMode ? t('nav.screenListDone') : t('nav.screenListEdit'), icon: Icons.pen, onClick: onToggleEditMode }] : []),
  ]

  const drawerItemStyle: React.CSSProperties = {
    display: 'flex', alignItems: 'center', gap: 12,
    width: '100%', padding: '14px 20px', fontSize: 14, fontWeight: 500,
    border: 'none', background: 'none', color: 'var(--text)',
    cursor: 'pointer', textAlign: 'left' as const,
    borderRadius: 0,
  }

  /* ── Render screen tab (inline in header) ── */
  const renderTab = (id: string, label: string, isActive: boolean) => (
    <button key={id} role="tab" aria-selected={isActive} style={isActive ? INLINE_TAB_ACTIVE : INLINE_TAB} onClick={() => onTabClick(id)}>{label}</button>
  )

  const openScreen = screens.find(s => s.id === activeScreen)
  const bell = <UnifiedBell authed={true} activeAlarmCount={activeAlarmCount} alarmsUnavailable={alarmsUnavailable} onOpenAlarmPanel={onAlarmPanelToggle} countAlarms={isMobile} />

  return (
    <>
      {/* ── Top bar: product, pages, account ── */}
      <nav role="navigation" aria-label="Main navigation" className="vt-bar" style={isMobile ? { padding: '0 12px' } : undefined}>
        <div className="vt-brand" style={{ cursor: editMode ? 'pointer' : 'default' }} onClick={onBrandingClick} title={branding.subtitle || undefined}>
          <img src={branding.logo || '/favicon-32.png'} alt="" />
          <span>{branding.title}</span>
          {editMode && <span style={{ color: 'var(--text-muted)' }}>{Icons.pen}</span>}
        </div>

        {!isMobile && (
          <div className="vt-pages">
            {pages.map(p => (
              <button key={p.id} className="vt-page" aria-current={current === p.id ? 'page' : undefined} onClick={p.onClick}>
                {p.label}
                {p.id === 'alarms' && activeAlarmCount > 0 && <span className="vt-count">{activeAlarmCount > 999 ? '999+' : activeAlarmCount}</span>}
              </button>
            ))}
            <ActionMenu className="vt-page" align="left" label={t('nav.more')} items={actionItems}>{t('nav.more')}<Chevron /></ActionMenu>
          </div>
        )}

        <div className="vt-actions">
          {bell}
          {isMobile ? (
            <button className="vt-icon hamburger-menu" onClick={() => setDrawerOpen(true)} aria-label="Open menu">
              <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden><path d="M3 6h18M3 12h18M3 18h18" /></svg>
            </button>
          ) : (
            <>
              <button className="vt-icon" onClick={() => setTheme(resolvedTheme === 'dark' ? 'light' : 'dark')}
                aria-label={t(resolvedTheme === 'dark' ? 'nav.lightMode' : 'nav.darkMode')} title={t(resolvedTheme === 'dark' ? 'nav.lightMode' : 'nav.darkMode')}>
                {resolvedTheme === 'dark' ? Icons.moon : Icons.sun}
              </button>
              <div style={{ position: 'relative' }}>
                <button className={`vt-icon${showShortcutsPanel ? ' on' : ''}`} onClick={onToggleShortcutsPanel} aria-label="Keyboard shortcuts" title="Keyboard shortcuts">{Icons.keyboard}</button>
                {shortcutsPanel}
              </div>
              <button className="vt-icon" onClick={onSettingsClick} aria-label={t('nav.settings')} title={t('nav.settings')}>{Icons.gear}</button>
              {username && (
                <ActionMenu className="vt-user" label={`User: ${username}`} header={<div className="who">{username}</div>}
                  items={[...(onTwoStep ? [{ label: t('auth.twoStep.title'), icon: Icons.lock, onClick: onTwoStep }] : []), { label: 'Logout', icon: Icons.logout, onClick: onLogout, danger: true }]}>{username.slice(0, 2)}</ActionMenu>
              )}
            </>
          )}
        </div>
      </nav>

      {/* ── Second bar: this plant's screens and how to view them ── */}
      {!isMobile && current === '' && (
        <div className="vt-bar2">
          <ScreenTabs
            tabs={[{ id: 'all', label: t('footer.overview'), shortcut: effectiveNavShortcuts['screen:all'] }, ...screens.map(s => ({ id: s.id, label: s.name, shortcut: effectiveNavShortcuts[`screen:${s.id}`] }))]}
            active={activeScreen}
            onSelect={onTabClick}
            moreLabel={n => t('nav.moreScreens', { count: n })}
            extra={editMode && (
              <div style={{ display: 'flex', alignItems: 'center' }}>
                {openScreen && <button className="vt-icon" aria-label={`Rename ${openScreen.name}`} title={`Rename ${openScreen.name}`} onClick={() => onRenameScreen(openScreen.id, openScreen.name)}>{Icons.pen}</button>}
                {openScreen && <button className="vt-icon" style={{ color: 'var(--crit)' }} aria-label={`Delete ${openScreen.name}`} title={`Delete ${openScreen.name}`} onClick={() => onDeleteScreen(openScreen.id, openScreen.name)}>{Icons.trash}</button>}
                <button className="vt-icon" aria-label={t('dashboard.newScreen')} title={t('dashboard.newScreen')} onClick={onAddScreen}>{Icons.plus}</button>
              </div>
            )}
          />
          <div className="vt-controls">
            {controls}
            {editMode && canAddSource && <button className="vt-btn sm" onClick={onAddSource}>{t('nav.addTags')}</button>}
            {editMode && onAutoArrange && !editsScreenListOnly && <button className="vt-btn sm" onClick={onAutoArrange}>{t('nav.arrange')}</button>}
            {isAdmin && (!editsScreenListOnly || editMode) && (
              <button className={`vt-btn sm${editMode ? ' go' : ''}`} onClick={onToggleEditMode}>{editMode ? t('nav.done') : t('nav.edit')}</button>
            )}
          </div>
        </div>
      )}

      {/* ── Mobile sub-bar: screen tabs + view mode ── */}
      {isMobile && (
        <div style={{
          display: 'flex', alignItems: 'center', gap: 0,
          borderBottom: '1px solid var(--border)',
          background: 'var(--card)',
          overflowX: 'auto',
          scrollbarWidth: 'none' as const,
          msOverflowStyle: 'none' as const,
        }} className="screen-tabs-scroll">
          {renderTab('all', 'Overview', activeScreen === 'all')}
          {screens.map(s => (
            <div key={s.id} style={{ position: 'relative', flexShrink: 0 }}>
              {renderTab(s.id, s.name, activeScreen === s.id)}
              {editMode && (
                <div style={{ position: 'absolute', top: 2, right: 2, display: 'flex', gap: 2 }}>
                  <button onClick={e => { e.stopPropagation(); onRenameScreen(s.id, s.name); }} style={{ background: 'none', border: 'none', color: 'var(--muted)', cursor: 'pointer', fontSize: 10, padding: '0 2px', lineHeight: 1 }}>&#9998;</button>
                  <button onClick={e => { e.stopPropagation(); onDeleteScreen(s.id, s.name); }} style={{ background: 'none', border: 'none', color: 'var(--crit)', cursor: 'pointer', fontSize: 10, padding: '0 2px', lineHeight: 1 }}>&times;</button>
                </div>
              )}
            </div>
          ))}
          {editMode && <button onClick={onAddScreen} style={{ ...INLINE_TAB, color: 'var(--green)', borderBottom: 'none', flexShrink: 0 }}>+</button>}
        </div>
      )}

      {/* Mobile drawer backdrop */}
      {drawerOpen && (
        <div
          role="presentation"
          onClick={closeDrawer}
          aria-hidden="true"
          style={{
            position: 'fixed', inset: 0, background: 'rgba(0,0,0,0.5)',
            zIndex: 99,
          }}
        />
      )}

      {/* Mobile drawer */}
      {drawerOpen && (
        <div
          role="dialog"
          aria-label="Navigation menu"
          style={{
            position: 'fixed', top: 0, right: 0, bottom: 0, width: 280,
            background: 'var(--card)', borderLeft: '1px solid var(--border)',
            zIndex: 100, display: 'flex', flexDirection: 'column',
            boxShadow: '-4px 0 24px rgba(0,0,0,0.3)',
            animation: 'slideInRight 200ms ease-out',
          }}
        >
          <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', padding: '16px 20px', borderBottom: '1px solid var(--border)' }}>
            <span style={{ fontSize: 16, fontWeight: 700 }}>Menu</span>
            <button
              onClick={closeDrawer}
              aria-label="Close menu"
              style={{ background: 'none', border: 'none', color: 'var(--muted)', cursor: 'pointer', padding: 8, display: 'flex', alignItems: 'center', justifyContent: 'center', minWidth: 44, minHeight: 44 }}
            >
              <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round">
                <line x1="18" y1="6" x2="6" y2="18" />
                <line x1="6" y1="6" x2="18" y2="18" />
              </svg>
            </button>
          </div>

          <div style={{ flex: 1, overflowY: 'auto', paddingTop: 8 }}>
            <button style={drawerItemStyle} onClick={() => { closeDrawer(); onToggleShortcutsPanel(); }}>
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><rect x="2" y="4" width="20" height="16" rx="2"/><path d="M6 8h.01M10 8h.01M14 8h.01M18 8h.01M8 12h.01M12 12h.01M16 12h.01M8 16h8"/></svg>
              <span>Shortcuts</span>
            </button>
            <button style={drawerItemStyle} onClick={() => { closeDrawer(); onSettingsClick(); }}>
              {Icons.settings}<span>Settings</span>
            </button>
            <button style={drawerItemStyle} onClick={() => { closeDrawer(); onDataManagerClick(); }}>
              {Icons.db}<span>Data Manager</span>
            </button>
            <button style={drawerItemStyle} onClick={() => { closeDrawer(); onExportClick(); }}>
              {Icons.download}<span>Export</span>
            </button>
            {isAdmin && (
              <button style={drawerItemStyle} onClick={() => { closeDrawer(); onSnapshotsClick(); }}>
                {Icons.save}<span>Snapshots</span>
              </button>
            )}
            {canOperate && (
              <button style={drawerItemStyle} onClick={() => { closeDrawer(); onShiftHandoverToggle(); }}>
                {Icons.clipboard}<span>Shift Handover</span>
              </button>
            )}
            <button style={drawerItemStyle} onClick={() => { closeDrawer(); onCommandPanelToggle(); }}>
              {Icons.pen}<span>Commands</span>
            </button>
            <button style={drawerItemStyle} onClick={() => { closeDrawer(); onAlarmPanelToggle(); }}>
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><path d="M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.73 21a2 2 0 0 1-3.46 0"/></svg>
              <span>Alarms &amp; Notifications</span>
            </button>
            <div style={{ height: 1, background: 'var(--border)', margin: '8px 16px' }} />
            {!isAdmin && canOperate && (
              <button style={drawerItemStyle} onClick={() => { closeDrawer(); onFlowsClick(); }}>
                {Icons.layers}<span>Flows</span>
              </button>
            )}
            {isAdmin && (
              <>
                <button style={drawerItemStyle} onClick={() => { closeDrawer(); onAssetsClick(); }}>
                  {Icons.briefcase}<span>Assets</span>
                </button>
                <button style={drawerItemStyle} onClick={() => { closeDrawer(); onTagsClick(); }}>
                  {Icons.tag}<span>Tags</span>
                </button>
                <button style={drawerItemStyle} onClick={() => { closeDrawer(); onFlowsClick(); }}>
                  {Icons.layers}<span>Flows</span>
                </button>
                <button style={drawerItemStyle} onClick={() => { closeDrawer(); onScriptsClick(); }}>
                  {Icons.code}<span>Scripts</span>
                </button>
                <button style={drawerItemStyle} onClick={() => { closeDrawer(); onSystemClick(); }}>
                  {Icons.settings}<span>System</span>
                </button>
                <button style={drawerItemStyle} onClick={() => { closeDrawer(); onImportWizardClick(); }}>
                  {Icons.upload}<span>Import Data</span>
                </button>
                <button style={drawerItemStyle} onClick={() => { closeDrawer(); onNodeRedWizardClick(); }}>
                  {Icons.layers}<span>Node-RED Import</span>
                </button>
                <button style={drawerItemStyle} onClick={() => { closeDrawer(); onInTouchWizardClick(); }}>
                  {Icons.upload}<span>InTouch Import</span>
                </button>
                <button style={drawerItemStyle} onClick={() => { closeDrawer(); onMqttPanelClick(); }}>
                  {Icons.mail}<span>MQTT Broker</span>
                </button>
                <button style={drawerItemStyle} onClick={() => { closeDrawer(); onEdrPanelClick(); }}>
                  {Icons.shield}<span>EDR Compat</span>
                </button>
                {isStrictAdmin && (
                  <button style={drawerItemStyle} onClick={() => { closeDrawer(); onAuditPanelToggle(); }}>
                    {Icons.audit}<span>Audit Log</span>
                  </button>
                )}
              </>
            )}
          </div>

          <div style={{ borderTop: '1px solid var(--border)', padding: '4px 0' }}>
            {username && (
              <div style={{ display: 'flex', alignItems: 'center', gap: 10, padding: '10px 20px', color: 'var(--muted)', fontSize: 12 }}>
                <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2"/><circle cx="12" cy="7" r="4"/></svg>
                <span>{username}</span>
              </div>
            )}
            {onTwoStep && <button style={drawerItemStyle} onClick={() => { closeDrawer(); onTwoStep(); }}>{Icons.lock}<span>{t('auth.twoStep.title')}</span></button>}
            <button style={{ ...drawerItemStyle, color: 'var(--crit)' }} onClick={() => { closeDrawer(); onLogout(); }}>
              {Icons.logout}<span>Logout</span>
            </button>
          </div>
        </div>
      )}
    </>
  )
}
