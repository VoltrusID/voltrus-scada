import { useState, useCallback, useMemo, useEffect, useRef, lazy, Suspense, type ReactNode } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { useNavigate, useRouterState, Outlet } from '@tanstack/react-router'
import { SensorConfig, ScreenLayouts, CanvasLayoutItem, LayoutItem, type Screen } from './types'
import { isPopupKind } from './scada2/screen'
import { LoginScreen } from './LoginScreen'
import { ChangePasswordScreen } from './ChangePasswordScreen'
import { AddSensorDialog } from './AddSensorDialog'
import { ConfirmDialog, PromptDialog } from './ScreenDialog'
import { useAlarmAudio } from './useAlarmAudio'
import { AppHeader } from './components/AppHeader'
import { ToastContainer } from './components/Toast'
import { TrendPopup } from './trend/TrendPopup'
import { defaultLayouts } from './defaultLayout'
import { HistoryBar, ViewToolbar } from './components/ViewToolbar'
import { ScreenTitle } from './components/ScreenTitle'
import { useIsPhone } from './hooks/useIsPhone'
import { LayoutBreakpointSelector } from './components/LayoutBreakpointSelector'
import { Footer } from './components/Footer'
import { MainContent } from './components/MainContent'
import { useDashboardData } from './hooks/useDashboardData'
import { useKeyboardNavigation } from './hooks/useKeyboardNavigation'
import { useDesignerGuard } from './hooks/useDesignerGuard'
import { useKioskMode } from './hooks/useKioskMode'
import { useDashboardSystemInfo, useDashboardStoreActions } from './store/dashboardStore'
import { createDashboardStore, DashboardStoreProvider } from './store/dashboardStore'
import { useSensors, useScreenSensors, useScreens, useLayouts, useTwinLayouts, useTwinConnections, useCanvasLayouts, useShortcuts, useNavShortcuts, useActiveAlarmCount, useUpdateSensor, useDeleteSensor, useAddSensor, useSaveLayout, useSaveTwinLayout, useSaveTwinConnections, useSaveCanvasLayout, useSaveShortcuts, useSaveNavShortcuts, useCreateScreen, useRenameScreen, useDeleteScreen, useAddSensorToScreen, useRemoveSensorFromScreen, useScadaRows, useSaveScadaEquipment, useSaveScadaConnections, fetchOk, fetchJson } from './queries'
import { LicenseContext } from './LicenseContext'
import { useLicenseStatus } from './queries/license'
import { edition, useEditionBranding, DEFAULT_BRANDING, applyBrandToDocument } from './edition'
import { OverlayScreen } from './components/OverlayScreen'
import { ErrorBoundary } from './components/ErrorBoundary'
import { VoltrusWebSocket, setWsInstance } from './api/websocket'
import { ThemeProvider } from './ThemeContext'
import { isSharedAccount, setSharedAccount } from './sharedAccount'
import { TwoStepDialog } from './components/TwoStepDialog'
import { useTranslation } from 'react-i18next'
import { duplicateName } from './duplicateName'
import { roleAbilities } from './roles'
import { RoleContext } from './RoleContext'
import { SignatureDialog } from './signature/SignatureDialog'
import { cancelAllSignaturePrompts } from './signature/prompt'
import { NO_SESSION_POLICY, sessionEndMessage, sessionFromAuthBody, type AuthSession, type SessionPolicy } from './session'
import { onPasswordChangeRequired, onSessionEnded } from './queries/fetch'
import { useSessionActivity } from './hooks/useSessionActivity'
import { extractDashboardWidgets, withDashboardWidgets, type DashboardWidget } from './dashboardWidgets'
import { dashboardSizeOf, getScreenWidget } from './edition/widgets'
import { applySiteManifest } from './sw-register'
import { clearSnapshots, loadSnapshot, setSnapshotUser, type ScreenSnapshot } from './scada2/mobile/lastKnown'

// Lazy-loaded heavy components — only fetched when opened
const DashboardSettings = lazy(() => import('./DashboardSettings').then(m => ({ default: m.DashboardSettings })))
const SensorDetail = lazy(() => import('./SensorDetail').then(m => ({ default: m.SensorDetail })))
const DataManager = lazy(() => import('./DataManager').then(m => ({ default: m.DataManager })))
const AlarmPanel = lazy(() => import('./AlarmPanel').then(m => ({ default: m.AlarmPanel })))
const ShiftHandoverPanel = lazy(() => import('./ShiftHandoverPanel').then(m => ({ default: m.ShiftHandoverPanel })))
const DataExportPanel = lazy(() => import('./DataExportPanel').then(m => ({ default: m.DataExportPanel })))
const ShortcutsConfigPanel = lazy(() => import('./ShortcutsConfigPanel').then(m => ({ default: m.ShortcutsConfigPanel })))
const CommandPanel = lazy(() => import('./components/CommandPanel').then(m => ({ default: m.CommandPanel })))
const SystemPanel = lazy(() => import('./components/SystemPanel').then(m => ({ default: m.SystemPanel })))
const FlowManager = lazy(() => import('./FlowManager').then(m => ({ default: m.FlowManager })))
const TagBrowser = lazy(() => import('./TagBrowser').then(m => ({ default: m.TagBrowser })))
const AssetInventory = lazy(() => import('./views/AssetInventory').then(m => ({ default: m.AssetInventory })))
const ConfigSnapshotPanel = lazy(() => import('./components/ConfigSnapshotPanel').then(m => ({ default: m.ConfigSnapshotPanel })))
const AuditLogPanel = lazy(() => import('./AuditLogPanel').then(m => ({ default: m.AuditLogPanel })))
const DataImportWizard = lazy(() => import('./DataImportWizard').then(m => ({ default: m.DataImportWizard })))
const NodeRedImportWizard = lazy(() => import('./NodeRedImportWizard').then(m => ({ default: m.NodeRedImportWizard })))
const InTouchImportWizard = lazy(() => import('./InTouchImportWizard').then(m => ({ default: m.InTouchImportWizard })))
const MqttBrokerPanel = lazy(() => import('./MqttBrokerPanel').then(m => ({ default: m.MqttBrokerPanel })))
const EdrCompatPanel = lazy(() => import('./EdrCompatPanel').then(m => ({ default: m.EdrCompatPanel })))
const ScriptEditor = lazy(() => import('./components/ScriptEditor').then(m => ({ default: m.ScriptEditor })))
const Designer = lazy(() => import('./designer/Designer').then(m => ({ default: m.Designer })))
// The installed app opened with no server to reach: the last screen with its last-known values.
const loadOfflineOperator = () => import('./scada2/mobile/OfflineOperator')
const OfflineOperator = lazy(loadOfflineOperator)

// Stable fallbacks while a query has no data: a fresh `[]` per render would
// re-run every effect and memo that depends on it.
const EMPTY_SENSORS: SensorConfig[] = []
const EMPTY_LIST: never[] = []
const EMPTY_SHORTCUTS: Record<string, string> = {}
const NO_ALARMS = { count: 0 }

export function AppInner() {
  const queryClient = useQueryClient()
  const { t, ready: i18nReady } = useTranslation()

  // ── Auth state ───────────────────────────────────────────────────
  const [authed, setAuthed] = useState(false)
  const [authRole, setAuthRole] = useState<string>('user')
  const [authUser, setAuthUser] = useState<string>('')
  const [authLoading, setAuthLoading] = useState(true)
  const [loginError, setLoginError] = useState('')
  const [mustChangePassword, setMustChangePassword] = useState(false)
  const [passwordExpired, setPasswordExpired] = useState(false)
  const [sessionPolicy, setSessionPolicy] = useState<SessionPolicy>(NO_SESSION_POLICY)
  /** No server reached at start-up, and this device has a last-known screen to show. */
  const [offlineSnapshot, setOfflineSnapshot] = useState<ScreenSnapshot | null>(null)
  // Signed in and not held to a password change: the app may load its data.
  const sessionReady = authed && !mustChangePassword

  // ── UI state ─────────────────────────────────────────────────────
  const isPhone = useIsPhone()
  const [editMode, setEditMode] = useState(false)
  const [editingId, setEditingId] = useState<number | null>(null)
  const [dashSettings, setDashSettings] = useState({ gap: 12, refreshInterval: 1000, historyAutoAgg: 'sampling' as const })
  const [showDashSettings, setShowDashSettings] = useState(false)
  // ── Router-backed navigation ────────────────────────────────────
  // selectedSensor / activeScreen / mode / viewMode are derived from the URL
  // (see router.tsx). The old useState + window.history.replaceState hack is
  // gone — the router owns the URL, so deep-links + back/forward just work.
  const navigate = useNavigate()
  const routerLocation = useRouterState({ select: s => s.location })
  const searchParams = (routerLocation.search ?? {}) as { screen?: string; view?: string; mode?: string; area?: string; tab?: string }
  const activeScreen = searchParams.screen ?? 'all'
  const viewMode: 'cards' | 'canvas' | 'twin' | 'scada' =
    searchParams.view === 'canvas' || searchParams.view === 'twin' || searchParams.view === 'scada' ? searchParams.view : 'cards'
  const liveMode: 'live' | 'history' = searchParams.mode === 'history' ? 'history' : 'live'
  const _pathSegs = routerLocation.pathname.split('/').filter(Boolean)
  const _routePage = _pathSegs[0] ?? ''
  const selectedSensor = _routePage === 'sensor' && _pathSegs[1] ? Number(_pathSegs[1]) : null
  const _overlayPage = _routePage === 'system' || _routePage === 'flows' || _routePage === 'tags' || _routePage === 'assets' || _routePage === 'scripts'
    ? (_routePage as 'system' | 'flows' | 'tags' | 'assets' | 'scripts') : null
  const mode: 'live' | 'history' | 'system' | 'flows' | 'tags' | 'assets' | 'scripts' = _overlayPage ?? liveMode
  const [historyRange, setHistoryRange] = useState('30m')
  const [historyDetail, setHistoryDetail] = useState<'auto' | 'full'>('auto')
  const [showAddDialog, setShowAddDialog] = useState(false)
  const [screenPrompt, setScreenPrompt] = useState<{ title: string; label: string; placeholder?: string; initialValue?: string; shortcutValue?: string; okLabel?: string; onSubmit: (v: string, shortcut?: string | null) => void } | null>(null)
  const [screenConfirm, setScreenConfirm] = useState<{ title: string; message: string; onConfirm: () => void } | null>(null)
  const [showBrandingDialog, setShowBrandingDialog] = useState(false)
  const [layoutBreakpoint, setLayoutBreakpoint] = useState<string | null>(null)
  // Setters navigate instead of setState — each change is a real history
  // entry, so deep-links + browser back/forward work end to end.
  const setActiveScreen = useCallback((id: string) => navigate({ to: '/', search: prev => ({ ...prev, screen: id, area: undefined }) }), [navigate])
  const setViewMode = useCallback((v: 'cards' | 'canvas' | 'twin' | 'scada') => navigate({ to: '/', search: prev => ({ ...prev, view: v }) }), [navigate])
  const setSelectedSensor = useCallback((id: number | null) => {
    if (id == null) navigate({ to: '/' })
    else navigate({ to: '/sensor/$id', params: { id: String(id) } })
  }, [navigate])
  const setMode = useCallback((m: 'live' | 'history' | 'system' | 'flows' | 'tags' | 'assets' | 'scripts') => {
    if (m === 'system' || m === 'flows' || m === 'tags' || m === 'assets' || m === 'scripts') navigate({ to: `/${m}`, search: prev => ({ ...prev, screen: 'all', tab: undefined }) })
    else navigate({ to: '/', search: prev => ({ ...prev, mode: m }) })
  }, [navigate])
  const openDesigner = useCallback(() => navigate({ to: '/designer', search: prev => ({ ...prev }) }), [navigate])
  const toggleAlarms = useCallback(() => navigate({ to: _routePage === 'alarms' ? '/' : '/alarms' }), [navigate, _routePage])
  const [scadaToolbarSlot, setScadaToolbarSlot] = useState<React.ReactNode>(null)
  const [localLayouts, setLocalLayouts] = useState<ScreenLayouts | null>(null)
  const [localCanvasLayouts, setLocalCanvasLayouts] = useState<CanvasLayoutItem[] | null>(null)
  const [showShortcutsPanel, setShowShortcutsPanel] = useState(false)
  const [showExportPanel, setShowExportPanel] = useState(false)
  const [showSnapshotPanel, setShowSnapshotPanel] = useState(false)
  const [showAuditPanel, setShowAuditPanel] = useState(false)
  const [showImportWizard, setShowImportWizard] = useState(false)
  const [showNodeRedWizard, setShowNodeRedWizard] = useState(false)
  const [showInTouchWizard, setShowInTouchWizard] = useState(false)
  const [showMqttPanel, setShowMqttPanel] = useState(false)
  const [showEdrPanel, setShowEdrPanel] = useState(false)
  const [alarmMuted, setAlarmMuted] = useState(false)
  const [turbo, setTurbo] = useState(false)

  // ── WebSocket ──────────────────────────────────────────────────
  const wsRef = useRef<VoltrusWebSocket | null>(null)

  const connectWS = useCallback(() => {
    if (wsRef.current) return
    const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:'
    const ws = new VoltrusWebSocket()
    // A raise, acknowledge, shelve or resolve from anywhere: fetch the alarm lists again.
    const refreshAlarms = () => { queryClient.invalidateQueries({ queryKey: ['alarms'] }) }
    ws.onAlarm(refreshAlarms)
    ws.onAlarmUpdate(refreshAlarms)
    ws.connect(
      `${protocol}//${window.location.host}/api/v1/ws`,
      undefined,
      `${window.location.protocol}//${window.location.host}/api/v1/stream`,
    )
    wsRef.current = ws
    setWsInstance(ws)
  }, [queryClient])

  const disconnectWS = useCallback(() => {
    wsRef.current?.disconnect()
    wsRef.current = null
    setWsInstance(null)
  }, [])

  // cleanup on unmount only
  useEffect(() => () => { wsRef.current?.disconnect(); wsRef.current = null; setWsInstance(null) }, [])

  // ── URL sync is owned by @tanstack/react-router (see router.tsx) ──

  // ── Query hooks ──────────────────────────────────────────────────
  const { data: sensors = EMPTY_SENSORS, isSuccess: sensorsLoaded } = useSensors(sessionReady)
  const { data: screenSensors = EMPTY_SENSORS, isSuccess: screenSensorsLoaded, isPlaceholderData: previousScreenSensors } = useScreenSensors(activeScreen, sessionReady)
  const { data: screens = EMPTY_LIST } = useScreens(sessionReady)
  // A click action opens a screen: a 3D screen in the 3D view; from a 3D screen, a 2D one in the 2D view.
  const navigateScreen = useCallback((id: string, opts?: { area?: string }) => {
    const viewOf = (sid: string) => (screens as Screen[]).find(s => s.id === sid)?.screen_view
    const to3d = viewOf(id) === '3d'
    navigate({ to: '/', search: prev => ({
      ...prev, screen: id, area: opts?.area || undefined,
      view: to3d ? 'twin' : viewOf(activeScreen) === '3d' ? 'scada' : prev.view,
    }) })
  }, [navigate, screens, activeScreen])
  // Overlays and popups open from parts' actions, not from the screen tabs;
  // Edit mode lists them so they can be designed. The open one keeps its tab.
  const tabScreens = useMemo(
    () => editMode ? screens : (screens as Screen[]).filter(s => !isPopupKind(s.screen_kind) || s.id === activeScreen),
    [screens, editMode, activeScreen],
  )
  const { data: serverLayouts } = useLayouts(activeScreen, sessionReady)
  const screenLayouts = localLayouts ?? (serverLayouts ?? { lg: [], md: [], sm: [], xs: [] })
  const { data: twinLayoutsData } = useTwinLayouts(activeScreen, sessionReady)
  const twinLayouts = twinLayoutsData?.items ?? []
  const twinCamera = twinLayoutsData?.camera
  const { data: twinConnections = EMPTY_LIST } = useTwinConnections(activeScreen, sessionReady)
  // The 2D runtime and the 3D twin show what operators see (the published screen); the 2D view's Edit mode edits the draft.
  const scadaRows = useScadaRows(activeScreen, sessionReady && (viewMode === 'scada' || viewMode === 'twin'), viewMode)
  const scadaEquipment = scadaRows.equipment.data ?? EMPTY_LIST
  const scadaConnections = scadaRows.connections.data ?? EMPTY_LIST
  const { data: serverCanvasLayouts = EMPTY_LIST } = useCanvasLayouts(activeScreen, sessionReady)
  const canvasLayouts = localCanvasLayouts ?? serverCanvasLayouts
  const { data: shortcuts = EMPTY_SHORTCUTS } = useShortcuts(sessionReady)
  const { data: navShortcuts = EMPTY_SHORTCUTS } = useNavShortcuts(sessionReady)
  const licenseInfo = useLicenseStatus()
  const branding = useEditionBranding(licenseInfo) ?? DEFAULT_BRANDING
  // Tab title and favicon follow the brand (Voltrus defaults when none is set).
  useEffect(() => { applyBrandToDocument(document, branding) }, [branding])
  const { data: activeAlarms = NO_ALARMS, isError: alarmsUnavailable } = useActiveAlarmCount(sessionReady)

  // ── Mutation hooks ───────────────────────────────────────────────
  const updateSensorMut = useUpdateSensor()
  const deleteSensorMut = useDeleteSensor()
  const addSensorMut = useAddSensor()
  const saveLayoutMut = useSaveLayout()
  const saveTwinLayoutMut = useSaveTwinLayout()
  const saveTwinConnectionsMut = useSaveTwinConnections()
  const saveCanvasLayoutMut = useSaveCanvasLayout()
  const saveScadaEquipmentMut = useSaveScadaEquipment()
  const saveScadaConnectionsMut = useSaveScadaConnections()
  const saveShortcutsMut = useSaveShortcuts()
  const saveNavShortcutsMut = useSaveNavShortcuts()
  const createScreenMut = useCreateScreen()
  const renameScreenMut = useRenameScreen()
  const deleteScreenMut = useDeleteScreen()
  const addSensorToScreenMut = useAddSensorToScreen()
  const removeSensorFromScreenMut = useRemoveSensorFromScreen()

  // ── Dashboard data hook (now store-backed) ───────────────────────
  const detailSensor = selectedSensor != null ? sensors.find(x => x.id === selectedSensor) : undefined
  const { systemInfo, historyError, retryHistory } = useDashboardData(sessionReady, mode, activeScreen, sensors, screenSensors, historyRange, historyDetail, dashSettings.historyAutoAgg, turbo, detailSensor)
  const storeSystemInfo = useDashboardSystemInfo()
  const storeActions = useDashboardStoreActions()
  const effectiveSystemInfo = systemInfo ?? storeSystemInfo

  // ── Derived values ───────────────────────────────────────────────
  const abilities = useMemo(() => roleAbilities(authRole), [authRole])
  const { isAdmin, canConfigure, canOperate } = abilities

  const effectiveNavShortcuts = useMemo(() => {
    const defaults: Record<string, string> = {
      'screen:all': 'Mod+1', 'screen:system': 'Mod+0',
      'view:cards': '', 'view:canvas': '', 'view:twin': '', 'view:scada': '',
      'mode:live': '', 'mode:history': '', 'action:alarms': '',
    }
    screens.forEach((s, i) => { defaults[`screen:${s.id}`] = `Mod+${i + 2}` })
    Object.entries(navShortcuts).forEach(([k, v]) => { if (v) defaults[k] = v })
    return defaults
  }, [screens, navShortcuts])

  const DEFAULT_COLS: Record<string, number> = { lg: 24, md: 12, sm: 4, xs: 2 }
  const CHART_SIZES: Record<string, { w: number; h: number }> = {
    gauge: { w: 4, h: 4 },
    sparkline: { w: 6, h: 3 },
    bignumber: { w: 4, h: 3 },
    image: { w: 6, h: 4 },
    text: { w: 6, h: 4 },
  }

  function autoArrangeLayout(sensors: SensorConfig[], bp: string): LayoutItem[] {
    const cols = DEFAULT_COLS[bp] || 24
    const groups = new Map<string, SensorConfig[]>()
    for (const s of sensors) {
      const key = s.device_id || '_'
      if (!groups.has(key)) groups.set(key, [])
      groups.get(key)!.push(s)
    }

    const items: LayoutItem[] = []
    let globalY = 0

    for (const [, group] of groups) {
      let x = 0, rowY = globalY, maxRowH = 0
      for (const s of group) {
        const ct = s.chart_type || 'sparkline'
        let { w, h } = CHART_SIZES[ct] || { w: 6, h: 4 }
        if (bp === 'sm') { w = Math.min(w, 4); h = Math.max(h, 3) }
        if (bp === 'xs') { w = 2; h = 3 }
        if (x + w > cols) { x = 0; rowY += maxRowH; maxRowH = 0 }
        items.push({ i: String(s.id), x, y: rowY, w, h })
        maxRowH = Math.max(maxRowH, h)
        x += w
      }
      globalY = rowY + maxRowH
    }
    return items
  }

  function autoArrangeAll(sensors: SensorConfig[]): ScreenLayouts {
    return { lg: autoArrangeLayout(sensors, 'lg'), md: autoArrangeLayout(sensors, 'md'), sm: autoArrangeLayout(sensors, 'sm'), xs: autoArrangeLayout(sensors, 'xs') }
  }

  const unarrangedLayouts = useMemo(() => (
    screenLayouts.lg.length > 0 || screenSensors.length === 0 ? null : defaultLayouts(screenSensors)
  ), [screenSensors, screenLayouts])

  const effectiveLayouts = unarrangedLayouts ?? screenLayouts

  // ── Auth ─────────────────────────────────────────────────────────
  // Every way in (password login, SSO, a reload) applies the same fields, so
  // the session policy and an expired password are never left behind.
  const applySession = useCallback((sess: AuthSession) => {
    setSharedAccount(sess.shared)
    setMustChangePassword(sess.mustChangePassword); setPasswordExpired(sess.passwordExpired)
    setAuthed(sess.authenticated); setAuthRole(sess.role); setAuthUser(sess.username); setSessionPolicy(sess.policy)
    setSnapshotUser(sess.authenticated ? sess.username : '')
  }, [])
  const signedOut = useCallback(() => {
    setSharedAccount(false); setAuthed(false); setAuthRole('user'); setAuthUser(''); setSessionPolicy(NO_SESSION_POLICY)
  }, [])

  useEffect(() => {
    // A reload while the password must still be changed comes back to that screen.
    fetchJson<any>('/api/v1/auth/me').then(d => { applySession(sessionFromAuthBody(d)); setAuthLoading(false) })
      .catch(err => {
        // The server could not be reached at all (not a refused session): show the last-known screen, if any.
        if (err instanceof TypeError || (typeof navigator !== 'undefined' && navigator.onLine === false)) {
          try { setOfflineSnapshot(loadSnapshot(localStorage)) } catch { /* no storage */ }
        }
        signedOut(); setAuthLoading(false)
      })
  }, [applySession, signedOut])

  // Installable with the site's name once signed in; the offline view's code is fetched (and cached by the service worker) while online.
  useEffect(() => {
    applySiteManifest(document, authed)
    if (authed && 'serviceWorker' in navigator) void loadOfflineOperator().catch(() => {})
  }, [authed])

  const [showTwoStep, setShowTwoStep] = useState(false)
  // The password was right and the account asks for a code too.
  const [needsCode, setNeedsCode] = useState(false)

  const handleLogin = async (username: string, password: string, code?: string) => {
    setLoginError('')
    try {
      // Raw fetch, not fetchOk: the refresh wrapper would rewrite the
      // login endpoint's own 401 ("Invalid credentials") into "Session expired".
      const r = await fetch('/api/v1/auth/login', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ username, password, ...(code ? { code } : {}) }), credentials: 'include' })
      if (!r.ok) {
        const body = await r.json().catch(() => ({}))
        if (body.two_step_required) {
          setNeedsCode(true)
          // The first ask is a step, not a mistake.
          if (!code) return
        }
        throw new Error(body.error || `Login failed: ${r.status}`)
      }
      applySession(sessionFromAuthBody(await r.json(), username))
      setNeedsCode(false)
    } catch (e: any) { setLoginError(e.message || t('auth.loginFailed')) }
  }

  // SSO and other add-on logins hand over what their endpoint returned; the
  // session policy and password expiry come from /auth/me, as for a reload.
  const handleExternalLogin = (d: { username?: string; role?: string; must_change_password?: boolean; shared?: boolean }) => {
    setLoginError('')
    applySession(sessionFromAuthBody({ ...d, authenticated: true }))
    fetchJson<any>('/api/v1/auth/me').then(me => { if (me?.authenticated !== false) applySession(sessionFromAuthBody(me, d.username ?? '')) }).catch(() => {})
  }

  // Leaving the session drops everything fetched with it, so the next user
  // (or the same one after a timeout) never sees the previous user's data.
  const endSession = useCallback(() => {
    cancelAllSignaturePrompts(); disconnectWS(); storeActions.clearData()
    signedOut()
    queryClient.clear()
  }, [disconnectWS, storeActions, signedOut, queryClient])

  // False from the moment the user leaves, so a refused refresh during the logout
  // request is not reported as an ended session.
  const authedRef = useRef(authed)
  useEffect(() => { authedRef.current = authed }, [authed])

  const handleLogout = async () => {
    authedRef.current = false
    cancelAllSignaturePrompts(); disconnectWS(); storeActions.clearData()
    // Last-known values stay on this device only for whoever stays signed in.
    try { clearSnapshots(localStorage) } catch { /* no storage */ }
    await fetchOk('/api/v1/auth/logout', { method: 'POST' }).catch(() => {})
    endSession()
  }

  // The server ended the session (idle or absolute limit, or any refused
  // refresh): sign out once and say why on the login screen.
  const idleTimeoutRef = useRef<number | null>(null)
  idleTimeoutRef.current = sessionPolicy.idleTimeoutSecs
  useEffect(() => onSessionEnded(reason => {
    if (!authedRef.current) return
    authedRef.current = false
    endSession()
    setLoginError(sessionEndMessage(reason, idleTimeoutRef.current, (key, opts) => String(t(key, opts))))
  }), [endSession, t])
  useSessionActivity(sessionPolicy.idleTimeoutSecs, authed)

  // The live feed runs while the session may use the app; the server refuses
  // it until a required password change is done.
  useEffect(() => { if (sessionReady) connectWS(); else disconnectWS() }, [sessionReady, connectWS, disconnectWS])
  // Any request the server refused until the password is changed (it expired,
  // or an admin reset it, while the app was open): show the change-password screen.
  useEffect(() => onPasswordChangeRequired(() => {
    cancelAllSignaturePrompts(); setMustChangePassword(true)
    fetchJson<any>('/api/v1/auth/me').then(d => setPasswordExpired(d.password_expired === true)).catch(() => {})
  }), [])

  // ── Handlers ─────────────────────────────────────────────────────

  const handleSave = async (s: SensorConfig, shortcut?: string | null) => {
    await updateSensorMut.mutateAsync(s)
    if (shortcut !== undefined) {
      const prev = shortcuts[s.id] ?? null
      if (shortcut !== prev) {
        await saveShortcutsMut.mutateAsync({ ...shortcuts, [s.id]: shortcut })
      }
    }
    setEditingId(null)
  }

  const handleDelete = async (id: number) => {
    await deleteSensorMut.mutateAsync(id)
    setEditingId(null)
  }

  const handleAddSensorToManager = async (form: Partial<SensorConfig>) => {
    await addSensorMut.mutateAsync(form)
  }

  const handleDuplicateSensor = async (s: SensorConfig) => {
    const dup = {
      key: s.key + '_copy', name: duplicateName(s.name), unit: s.unit,
      min_val: s.min_val, max_val: s.max_val, warn_val: s.warn_val, crit_val: s.crit_val,
      base_val: s.base_val, decimals: s.decimals, source_type: s.source_type,
      color: s.color, chart_type: s.chart_type, source_config: s.source_config,
      device_id: s.device_id, sort_order: s.sort_order,
      on_delay_secs: s.on_delay_secs, off_delay_secs: s.off_delay_secs,
    }
    await addSensorMut.mutateAsync(dup)
  }

  // Add-on widgets live in the layout items themselves (dashboardWidgets.ts).
  const dashboardWidgets = useMemo(() => extractDashboardWidgets(effectiveLayouts), [effectiveLayouts])
  const dashboardWidgetsRef = useRef<DashboardWidget[]>(dashboardWidgets)
  dashboardWidgetsRef.current = dashboardWidgets
  const widgetSize = useCallback((w: DashboardWidget) => dashboardSizeOf(getScreenWidget(w.type)), [])
  const handleDashboardWidgetsChange = useCallback((widgets: DashboardWidget[]) => {
    setLocalLayouts(withDashboardWidgets(effectiveLayouts, widgets, widgetSize))
  }, [effectiveLayouts, widgetSize])

  const handleLayoutChange = useCallback((currentLayout: any[], allLayouts: { [bp: string]: any[] }) => {
    const normalize = (items: any[]) => items.map((l: any) => ({ i: String(l.i), x: l.x, y: l.y, w: l.w, h: l.h }))
    // The grid reports bare positions: put the widget payloads back on their items.
    const newLayouts: ScreenLayouts = withDashboardWidgets({
      lg: allLayouts.lg?.length > 0 ? normalize(allLayouts.lg) : [],
      md: allLayouts.md?.length > 0 ? normalize(allLayouts.md) : [],
      sm: allLayouts.sm?.length > 0 ? normalize(allLayouts.sm) : [],
      xs: allLayouts.xs?.length > 0 ? normalize(allLayouts.xs) : [],
    }, dashboardWidgetsRef.current, widgetSize)
    setLocalLayouts(prev => {
      const next = JSON.stringify(newLayouts)
      if (prev && JSON.stringify(prev) === next) return prev
      return newLayouts
    })
  }, [widgetSize])

  const handleCanvasLayoutChange = useCallback((items: CanvasLayoutItem[]) => {
    setLocalCanvasLayouts(items)
  }, [])

  const handleAutoArrange = useCallback(() => {
    setLocalLayouts(autoArrangeAll(screenSensors))
  }, [screenSensors])

  const handleAddScreen = () => {
    const defaultShortcut = `Mod+${screens.length + 2}`
    setScreenPrompt({
      title: t('dashboard.newScreen'), label: t('dashboard.screenName'), placeholder: t('dashboard.screenNamePlaceholder'), shortcutValue: defaultShortcut, okLabel: t('common.create'),
      onSubmit: async (name, shortcut) => {
        const created = await createScreenMut.mutateAsync(name)
        if (shortcut) {
          await saveNavShortcutsMut.mutateAsync({ ...navShortcuts, [`screen:${created.id}`]: shortcut })
        }
      }
    })
  }

  const handleRenameScreen = (id: string, oldName: string) => {
    const currentShortcut = navShortcuts[`screen:${id}`] || effectiveNavShortcuts[`screen:${id}`] || ''
    setScreenPrompt({
      title: t('dashboard.renameScreen'), label: t('dashboard.screenName'), initialValue: oldName, shortcutValue: currentShortcut, okLabel: t('common.rename'),
      onSubmit: async (name, shortcut) => {
        if (name !== oldName) renameScreenMut.mutate({ id, name })
        const target = `screen:${id}`
        if (shortcut !== undefined) {
          const updated = { ...navShortcuts }
          if (shortcut) updated[target] = shortcut; else delete updated[target]
          await saveNavShortcutsMut.mutateAsync(updated)
        }
      }
    })
  }

  const handleDeleteScreen = (id: string, name: string) => {
    setScreenConfirm({
      title: t('dashboard.deleteScreen'), message: t('dashboard.deleteScreenConfirm', { name }),
      onConfirm: () => { deleteScreenMut.mutate(id); if (activeScreen === id) setActiveScreen('all') }
    })
  }

  const handleRemoveSensorFromScreen = (sensorId: number) => {
    removeSensorFromScreenMut.mutate({ screenId: activeScreen, sensorId })
  }

  const handleToggleEditMode = () => {
    if (editMode) {
      if (localLayouts) { saveLayoutMut.mutate({ screenId: activeScreen, layouts: localLayouts }); setLocalLayouts(null) }
      if (localCanvasLayouts) { saveCanvasLayoutMut.mutate({ screenId: activeScreen, layouts: localCanvasLayouts }); setLocalCanvasLayouts(null) }
    }
    setEditMode(!editMode); setEditingId(null); setLayoutBreakpoint(null)
  }

  // ── Keyboard navigation ──────────────────────────────────────────
  useKeyboardNavigation({
    shortcuts, sensors, screens, navShortcuts, effectiveNavShortcuts,
    setSelectedSensor, setActiveScreen, setViewMode, setMode, setShowAlarmPanel: toggleAlarms, mode,
    // The Designer has its own shortcuts (Ctrl+0 is Fit there); app navigation keys would leave it.
    enabled: _routePage !== 'designer',
  })

  const leaveDesigner = useCallback(() => navigate({ to: '/', search: prev => ({ ...prev, view: 'scada' }), replace: true }), [navigate])
  useDesignerGuard({ routePage: _routePage, sessionKnown: authed && !authLoading, canConfigure, leave: leaveDesigner })

  // ── Kiosk mode ──────────────────────────────────────────
  const kiosk = useKioskMode()

  // ── Alarm audio ──────────────────────────────────────────────────
  const { startAlarm, stopAlarm, toggleMute } = useAlarmAudio()
  useEffect(() => {
    if (activeAlarms.count > 0) startAlarm(); else stopAlarm()
  }, [activeAlarms.count, startAlarm, stopAlarm])

  // ── Render gates ─────────────────────────────────────────────────
  if (!i18nReady) return <div className="viewport-height" style={{ display: 'flex', alignItems: 'center', justifyContent: 'center', background: 'var(--bg)', color: 'var(--muted)', fontFamily: 'var(--font-ui)' }}>Loading...</div>
  if (authLoading) return <div className="viewport-height" style={{ display: 'flex', alignItems: 'center', justifyContent: 'center', background: 'var(--bg)', color: 'var(--muted)', fontFamily: 'var(--font-ui)' }}>{t('common.loading')}</div>
  if (!authed && offlineSnapshot) {
    return (
      <Suspense fallback={null}>
        <OfflineOperator snapshot={offlineSnapshot} onRetry={() => window.location.reload()} onSignIn={() => setOfflineSnapshot(null)} />
      </Suspense>
    )
  }
  if (!authed) return <LoginScreen onLogin={handleLogin} needsCode={needsCode} onStartOver={() => { setNeedsCode(false); setLoginError('') }} onExternalLogin={handleExternalLogin} error={loginError} branding={branding} />

  if (mustChangePassword) {
    const handleChangePassword = async (oldPassword: string, newPassword: string) => {
      await fetchOk('/api/v1/auth/change-password', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ old_password: oldPassword, new_password: newPassword }) })
      setMustChangePassword(false); setPasswordExpired(false)
    }
    return <ChangePasswordScreen onSubmit={handleChangePassword} expired={passwordExpired} />
  }

  const onScreens = _routePage === '' || _routePage === 'sensor'
  const viewControls = (
    <ViewToolbar
      viewMode={viewMode} onViewModeChange={setViewMode}
      mode={mode} onModeChange={setMode}
      turbo={turbo} onToggleTurbo={() => setTurbo(v => !v)}
      scadaToolbarSlot={viewMode === 'scada' ? scadaToolbarSlot : null}
    />
  )

  return (
    <RoleContext.Provider value={abilities}>
    <LicenseContext.Provider value={licenseInfo}>
    <div className="viewport-height" style={{ display: 'flex', flexDirection: 'column', overflow: 'hidden' }}>
      <a href="#main-content" className="skip-to-content">Skip to content</a>
      {edition.Banners && <edition.Banners />}
      <header role="banner">
      {showTwoStep && <TwoStepDialog onClose={() => setShowTwoStep(false)} />}
      <AppHeader
        branding={branding} editMode={editMode}
        onBrandingClick={() => { if (editMode && edition.branding) setShowBrandingDialog(true) }}
        activeAlarmCount={activeAlarms.count}
        alarmsUnavailable={alarmsUnavailable}
        effectiveNavShortcuts={effectiveNavShortcuts}
        showShortcutsPanel={showShortcutsPanel}
        onToggleShortcutsPanel={() => setShowShortcutsPanel(v => !v)}
        shortcutsPanel={showShortcutsPanel ? <ShortcutsConfigPanel effectiveNavShortcuts={effectiveNavShortcuts} navShortcuts={navShortcuts} saveNavShortcutsMut={saveNavShortcutsMut} onClose={() => setShowShortcutsPanel(false)} /> : null}
        page={_routePage}
        onSettingsClick={() => setShowDashSettings(true)}
        onDataManagerClick={() => navigate({ to: '/data' })}
        onFlowsClick={() => setMode('flows')}
        onTagsClick={() => setMode('tags')}
        onAssetsClick={() => setMode('assets')}
        isAdmin={canConfigure}
        canOperate={canOperate}
        username={authUser}
        onLogout={handleLogout}
        onTwoStep={isSharedAccount() ? undefined : () => setShowTwoStep(true)}
        onAlarmPanelToggle={toggleAlarms}
        onCommandPanelToggle={() => navigate({ to: _routePage === 'commands' ? '/' : '/commands' })}
        onExportClick={() => setShowExportPanel(true)}
        onShiftHandoverToggle={() => navigate({ to: _routePage === 'shift' ? '/' : '/shift' })}
        onSnapshotsClick={() => setShowSnapshotPanel(v => !v)}
        onAuditPanelToggle={() => setShowAuditPanel(v => !v)}
        onImportWizardClick={() => setShowImportWizard(true)}
        onNodeRedWizardClick={() => setShowNodeRedWizard(true)}
        onInTouchWizardClick={() => setShowInTouchWizard(true)}
        onMqttPanelClick={() => setShowMqttPanel(true)}
        onEdrPanelClick={() => setShowEdrPanel(true)}
        onSystemClick={() => setMode('system')}
        onScriptsClick={() => setMode('scripts')}
        screens={tabScreens}
        activeScreen={activeScreen}
        onTabClick={(id) => navigate({ to: '/', search: prev => ({ ...prev, screen: id, ...(_overlayPage ? { mode: 'live' as const } : {}) }) })}
        onRenameScreen={handleRenameScreen}
        onDeleteScreen={handleDeleteScreen}
        onAddScreen={handleAddScreen}
        onAddSource={() => setShowAddDialog(true)}
        canAddSource={activeScreen !== 'all'}
        onAutoArrange={handleAutoArrange}
        onToggleEditMode={handleToggleEditMode}
        onScreensClick={() => navigate({ to: '/', search: prev => ({ screen: prev.screen, view: prev.view }) })}
        controls={isPhone ? null : viewControls}
        editsScreenListOnly={viewMode === 'scada' || viewMode === 'twin'}
      />
      </header>

      {isPhone && onScreens && viewControls}
      {onScreens && selectedSensor == null && mode === 'history' && (viewMode === 'cards' || viewMode === 'canvas') && (
        <HistoryBar range={historyRange} onRangeChange={setHistoryRange} detail={historyDetail} onDetailChange={setHistoryDetail} agg={dashSettings.historyAutoAgg} />
      )}

      <main id="main-content" role="main" aria-label="Dashboard" style={{
        flex: 1, overflow: 'auto',
        padding: (viewMode === 'scada' || viewMode === 'canvas' || viewMode === 'twin') ? '0 0 30px 0' : isPhone ? '0 12px 38px' : '0 28px 38px',
        display: 'flex', flexDirection: 'column', position: 'relative',
      }} className="main-content">
        <ErrorBoundary resetKey={routerLocation.href}>
        {mode === 'history' && historyError && (
          <div role="alert" style={{ display: 'flex', alignItems: 'center', gap: 10, margin: '8px 0', padding: '8px 12px', borderRadius: 6, border: '1px solid var(--warn)', color: 'var(--fg)', fontSize: 13 }}>
            <span style={{ color: 'var(--warn)', fontWeight: 600 }}>{t('history.loadFailed')}</span>
            <span style={{ color: 'var(--muted)', flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{historyError}</span>
            <button onClick={retryHistory} style={{ padding: '4px 10px', borderRadius: 6, border: '1px solid var(--border)', background: 'transparent', color: 'var(--fg)', cursor: 'pointer', fontSize: 12 }}>{t('common.retry')}</button>
          </div>
        )}
        {editMode && viewMode === 'cards' && (
          <LayoutBreakpointSelector layoutBreakpoint={layoutBreakpoint} onChange={setLayoutBreakpoint} />
        )}

        <div style={{
          flex: 1,
          display: 'flex',
          flexDirection: 'column',
        }}>
          {mode === 'system' && (
            <OverlayScreen title="System" onClose={() => setMode('live')}>
              <Suspense fallback={null}><SystemPanel systemInfo={effectiveSystemInfo} initialTab={searchParams.tab} /></Suspense>
            </OverlayScreen>
          )}
          {mode === 'flows' && (
            <OverlayScreen title="Flow Manager" onClose={() => setMode('live')}>
              <Suspense fallback={null}><FlowManager isAdmin={canConfigure} isStrictAdmin={isAdmin} canOperate={canOperate} /></Suspense>
            </OverlayScreen>
          )}
          {mode === 'tags' && (
            <OverlayScreen title="Tag Browser" onClose={() => setMode('live')}>
              <Suspense fallback={null}><TagBrowser isAdmin={canConfigure} /></Suspense>
            </OverlayScreen>
          )}
          {mode === 'assets' && (
            <OverlayScreen title="Asset Inventory" onClose={() => setMode('live')}>
              <Suspense fallback={null}><AssetInventory /></Suspense>
            </OverlayScreen>
          )}
          {mode === 'scripts' && (
            <OverlayScreen title="Script Editor" onClose={() => setMode('live')}>
              <Suspense fallback={null}><ScriptEditor /></Suspense>
            </OverlayScreen>
          )}
          {onScreens && selectedSensor == null && viewMode === 'cards' && (
            <ScreenTitle name={activeScreen === 'all' ? t('footer.overview') : screens.find(sc => sc.id === activeScreen)?.name ?? ''} sensors={screenSensors} history={mode === 'history'} />
          )}
          {mode !== 'system' && mode !== 'flows' && mode !== 'tags' && mode !== 'assets' && mode !== 'scripts' && selectedSensor == null && _routePage !== 'designer' && (
            <MainContent
              viewMode={viewMode} mode={mode}
              screenSensors={screenSensors}
              effectiveLayouts={effectiveLayouts}
              canvasLayouts={canvasLayouts}
              editMode={editMode} activeScreen={activeScreen}
              gap={dashSettings.gap}
              editingId={editingId}
              setEditingId={setEditingId}
              setSelectedSensor={setSelectedSensor}
              onLayoutChange={handleLayoutChange}
              onCanvasLayoutChange={handleCanvasLayoutChange}
              onSave={handleSave}
              onDelete={handleDelete}
              forcedBreakpoint={layoutBreakpoint}
              shortcuts={shortcuts}
              scadaEquipment={scadaEquipment}
              scadaConnections={scadaConnections}
              scadaLoaded={scadaRows.loaded}
              onScadaEditModeChange={scadaRows.setEditing}
              twinLayouts={twinLayouts}
              twinCamera={twinCamera}
              twinConnections={twinConnections}
              sensors={sensors}
              saveScadaEquipmentMut={saveScadaEquipmentMut}
              scadaToolbarSlotSetter={setScadaToolbarSlot}
              onOpenDesigner={canConfigure ? openDesigner : undefined}
              screenName={screens.find(sc => sc.id === activeScreen)?.name}
              onPairPhone={() => navigate({ to: '/data', search: prev => ({ ...prev, tab: 'mobile' }) })}
              onNavigateScreen={navigateScreen}
              sceneArea={searchParams.area}
              onOpenScene={(screen, area) => navigate({ to: '/', search: prev => ({ ...prev, screen, view: 'twin', area: area || undefined }), replace: true })}
              saveScadaConnectionsMut={saveScadaConnectionsMut}
              saveTwinLayoutMut={saveTwinLayoutMut}
              saveTwinConnectionsMut={saveTwinConnectionsMut}
              updateSensorMut={updateSensorMut}
              fetchOk={fetchOk}
              isAdmin={canConfigure}
              dashboardWidgets={dashboardWidgets}
              onDashboardWidgetsChange={canConfigure ? handleDashboardWidgetsChange : undefined}
              tagsLoaded={sensorsLoaded && screenSensorsLoaded && !previousScreenSensors}
              onQuickStart={() => navigate({ to: '/system', search: { tab: 'wizard' } })}
              onAddDevice={() => navigate({ to: '/data', search: { tab: 'modbus' } })}
              onAddSource={activeScreen !== 'all' ? () => setShowAddDialog(true) : undefined}
            />
          )}
        </div>

        {/* Detail view */}
        {selectedSensor != null && (
          <div style={{
            position: 'absolute',
            top: 0,
            left: 0,
            right: 0,
            bottom: 0,
            zIndex: 2,
            display: 'flex',
            flexDirection: 'column',
            padding: isPhone ? '12px 12px 40px' : '18px 28px 40px',
            overflow: 'auto',
            background: 'var(--bg)',
          }}>
            {(() => {
              const s = sensors.find(x => x.id === selectedSensor)
              return s ? <Suspense fallback={null}><SensorDetail sensor={s} onBack={() => setSelectedSensor(null)} historyRange={historyRange} onRangeChange={setHistoryRange} historyDetail={historyDetail} onDetailChange={setHistoryDetail} historyAutoAgg={dashSettings.historyAutoAgg} shortcuts={shortcuts} mode={mode === 'history' ? 'history' : 'live'} onModeChange={setMode} allSensors={sensors} isAdmin={canConfigure} canOperate={canOperate} /></Suspense> : null
            })()}
          </div>
        )}



        {showDashSettings && <Suspense fallback={null}><DashboardSettings settings={dashSettings} onChange={setDashSettings} onClose={() => setShowDashSettings(false)} alarmMuted={alarmMuted} onToggleMute={() => { toggleMute(); setAlarmMuted(!alarmMuted) }} kioskMode={kiosk.enabled} onToggleKiosk={kiosk.toggle} /></Suspense>}
        {_routePage === 'data' && <Suspense fallback={null}><DataManager sensors={sensors} onSave={handleSave} onDelete={handleDelete} onAdd={handleAddSensorToManager} onDuplicate={handleDuplicateSensor} onClose={() => navigate({ to: '/' })} shortcuts={shortcuts} isAdmin={canConfigure} isStrictAdmin={isAdmin} canOperate={canOperate} /></Suspense>}
        {showAddDialog && activeScreen !== 'all' && (
          <AddSensorDialog screenId={activeScreen} sensors={sensors} screenSensorIds={screenSensors.map(s => s.id)} onClose={() => setShowAddDialog(false)} onDone={() => { setShowAddDialog(false); queryClient.invalidateQueries({ queryKey: ['screenDataSources', activeScreen] }); queryClient.invalidateQueries({ queryKey: ['sensors'] }) }} />
        )}
        {screenPrompt && <PromptDialog {...screenPrompt} onClose={() => setScreenPrompt(null)} />}
        {screenConfirm && <ConfirmDialog {...screenConfirm} onClose={() => setScreenConfirm(null)} />}
        {showBrandingDialog && edition.branding && <edition.branding.Dialog branding={branding} onClose={() => setShowBrandingDialog(false)} />}
        {_routePage === 'designer' && canConfigure && (
          <Suspense fallback={null}>
            <Designer
              screen={activeScreen}
              onOpenScreen={id => navigate({ to: '/designer', search: prev => ({ ...prev, screen: id }) })}
              onClose={() => navigate({ to: '/', search: prev => ({ ...prev, view: 'scada' }) })}
              onOpenPage={page => navigate({ to: `/${page}` })}
            />
          </Suspense>
        )}
        {_routePage === 'alarms' && <Suspense fallback={null}><AlarmPanel onClose={() => navigate({ to: '/' })} /></Suspense>}
        {_routePage === 'commands' && <Suspense fallback={null}><CommandPanel onClose={() => navigate({ to: '/' })} canOperate={canOperate} /></Suspense>}
        {showExportPanel && <Suspense fallback={null}><DataExportPanel onClose={() => setShowExportPanel(false)} /></Suspense>}
        {_routePage === 'shift' && <Suspense fallback={null}><ShiftHandoverPanel onClose={() => navigate({ to: '/' })} /></Suspense>}
        {showSnapshotPanel && (
          <OverlayScreen title={t('snapshots.title')} onClose={() => setShowSnapshotPanel(false)}>
            <Suspense fallback={null}><ConfigSnapshotPanel /></Suspense>
          </OverlayScreen>
        )}
        {showAuditPanel && (
          <Suspense fallback={null}><AuditLogPanel onClose={() => setShowAuditPanel(false)} /></Suspense>
        )}
        {showImportWizard && <Suspense fallback={null}><DataImportWizard onClose={() => setShowImportWizard(false)} /></Suspense>}
        {showNodeRedWizard && <Suspense fallback={null}><NodeRedImportWizard onClose={() => setShowNodeRedWizard(false)} /></Suspense>}
        {showInTouchWizard && <Suspense fallback={null}><InTouchImportWizard onClose={() => setShowInTouchWizard(false)} /></Suspense>}
        {showMqttPanel && <Suspense fallback={null}><MqttBrokerPanel onClose={() => setShowMqttPanel(false)} /></Suspense>}
        {showEdrPanel && (
          <OverlayScreen title="EDR Compatibility" onClose={() => setShowEdrPanel(false)}>
            <Suspense fallback={null}><EdrCompatPanel onClose={() => setShowEdrPanel(false)} /></Suspense>
          </OverlayScreen>
        )}
        </ErrorBoundary>
      </main>

      <Footer activeAlarmCount={activeAlarms.count} alarmsUnavailable={alarmsUnavailable} viewMode={viewMode} activeScreen={activeScreen} screens={screens} />
      <ToastContainer />
      <TrendPopup sensors={sensors} />
      <SignatureDialog username={authUser} />
      {/* router outlet (child route components render null; AppInner owns all chrome) */}
      <span style={{ display: 'none' }}><Outlet /></span>
    </div>
    </LicenseContext.Provider>
    </RoleContext.Provider>
  )
}

export default function App({ children }: { children: ReactNode }) {
  const storeRef = useRef(createDashboardStore())
  return (
    <DashboardStoreProvider value={storeRef.current}>
      <ThemeProvider>
        {children}
      </ThemeProvider>
    </DashboardStoreProvider>
  )
}
