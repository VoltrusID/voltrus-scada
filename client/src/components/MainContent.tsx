import { lazy, Suspense, useCallback, useEffect, useMemo } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { SensorGrid } from '../SensorGrid'
import { DashboardEmptyState } from './DashboardEmptyState'
import { ScreenLayouts, CanvasLayoutItem, SensorConfig } from '../types'
import type { LayoutItem } from '../types'
import type { DashboardWidget } from '../dashboardWidgets'
import { loadLayoutFromAPI } from '../scada2/engine/layout'
import { isSceneLayout, sceneLink } from '../scada2/scene3d'

// The free canvas (react-rnd) is not the default view: load it when opened.
const CanvasView = lazy(() => import('../CanvasView').then(m => ({ default: m.CanvasView })))
const DigitalTwinView = lazy(() => import('../DigitalTwinView').then(m => ({ default: m.DigitalTwinView })))
const ScadaView = lazy(() => import('../scada2/ScadaView').then(m => ({ default: m.ScadaView })))
const Scene3DView = lazy(() => import('../scene3d/Scene3DView').then(m => ({ default: m.Scene3DView })))

interface Props {
  viewMode: 'cards' | 'canvas' | 'twin' | 'scada'
  mode: 'live' | 'history' | 'system' | 'flows' | 'tags' | 'assets' | 'scripts'
  screenSensors: SensorConfig[]
  effectiveLayouts: ScreenLayouts
  canvasLayouts: CanvasLayoutItem[]
  editMode: boolean
  activeScreen: string
  gap: number
  editingId: number | null
  setEditingId: (id: number | null) => void
  setSelectedSensor: (id: number | null) => void
  onLayoutChange: (current: any[], all: { [bp: string]: any[] }) => void
  onCanvasLayoutChange: (items: CanvasLayoutItem[]) => void
  onSave: (s: SensorConfig, shortcut?: string | null) => void
  onDelete: (id: number) => void
  forcedBreakpoint: string | null
  shortcuts: Record<number, string>
  scadaEquipment: any[]
  scadaConnections: any[]
  scadaLoaded: boolean
  /** The 2D view entered or left its Edit mode (which edits the draft; run mode shows the published screen). */
  onScadaEditModeChange?: (editing: boolean) => void
  twinLayouts: any[]
  twinCamera: any
  twinConnections: any[]
  sensors: SensorConfig[]
  saveScadaEquipmentMut: any
  saveScadaConnectionsMut: any
  saveTwinLayoutMut: any
  saveTwinConnectionsMut: any
  updateSensorMut: any
  fetchOk: any
  isAdmin: boolean
  scadaToolbarSlotSetter?: (slot: React.ReactNode) => void
  onOpenDesigner?: () => void
  /** Open Data → Phone app (the phone view's alarm hint). */
  onPairPhone?: () => void
  /** A screen's click action opens a replace screen (`area`: where to look in a 3D screen). */
  onNavigateScreen?: (id: string, opts?: { area?: string }) => void
  /** Area of a 3D screen to look at (URL `area`). */
  sceneArea?: string
  /** The 3D view of a 2D screen that links to a 3D screen: open that one there. */
  onOpenScene?: (screen: string, area: string) => void
  screenName?: string
  dashboardWidgets?: DashboardWidget[]
  onDashboardWidgetsChange?: (widgets: DashboardWidget[]) => void
  /** The tag lists have arrived for this screen: only then is an empty one known to be empty. */
  tagsLoaded?: boolean
  onQuickStart?: () => void
  onAddDevice?: () => void
  /** Add tags to the open screen. */
  onAddSource?: () => void
}

export function MainContent({
  viewMode, mode, screenSensors, effectiveLayouts, canvasLayouts,
  editMode, activeScreen, gap, editingId, setEditingId, setSelectedSensor,
  onLayoutChange, onCanvasLayoutChange, onSave, onDelete,
  forcedBreakpoint, shortcuts, scadaEquipment, scadaConnections, scadaLoaded, onScadaEditModeChange,
  twinLayouts, twinCamera, twinConnections, sensors,
  saveScadaEquipmentMut, saveScadaConnectionsMut, saveTwinLayoutMut,
  saveTwinConnectionsMut, updateSensorMut, fetchOk, isAdmin,
  scadaToolbarSlotSetter, screenName, dashboardWidgets, onDashboardWidgetsChange, onOpenDesigner, onPairPhone, onNavigateScreen,
  sceneArea, onOpenScene, tagsLoaded = false, onQuickStart, onAddDevice, onAddSource,
}: Props) {
  const queryClient = useQueryClient()

  const loadSensorsForScreen = useCallback(() => {
    queryClient.invalidateQueries({ queryKey: ['screenDataSources', activeScreen] })
    queryClient.invalidateQueries({ queryKey: ['sensors'] })
  }, [queryClient, activeScreen])

  // A 3D screen (scada2/scene3d.ts) opens in the 3D view from the 2D and 3D modes alike.
  const sceneRows = useMemo(() => {
    if (viewMode !== 'scada' && viewMode !== 'twin') return null
    const rows = loadLayoutFromAPI(scadaEquipment, []).widgets
    return isSceneLayout(rows) ? rows : null
  }, [viewMode, scadaEquipment])
  const link = useMemo(() => (viewMode === 'twin' && !sceneRows ? sceneLink(loadLayoutFromAPI(scadaEquipment, []).widgets) : null), [viewMode, sceneRows, scadaEquipment])
  useEffect(() => { if (link && scadaLoaded) onOpenScene?.(link.screen, link.area) }, [link?.screen, link?.area, scadaLoaded]) // eslint-disable-line react-hooks/exhaustive-deps

  if (mode === 'system') return null

  if (sceneRows) {
    return (
      <Suspense fallback={<div style={{ height: 400, display: 'flex', alignItems: 'center', justifyContent: 'center', color: 'var(--muted)' }}>Loading 3D View...</div>}>
        <Scene3DView rows={sceneRows} sensors={sensors} screenName={screenName ?? '3D plant'} activeScreen={activeScreen}
          area={sceneArea} isAdmin={isAdmin} onNavigate={onNavigateScreen} />
      </Suspense>
    )
  }

  // Blank otherwise. The overview has every tag, so it is only empty when there are none.
  const noTags = sensors.length === 0
  const emptyState = tagsLoaded && screenSensors.length === 0 && (noTags || activeScreen !== 'all') && onQuickStart && onAddDevice
    ? <DashboardEmptyState noTags={noTags} canConfigure={isAdmin} onQuickStart={onQuickStart} onAddDevice={onAddDevice} onAddSource={onAddSource} />
    : null

  if (viewMode === 'cards') {
    return (
      <>
      <SensorGrid
        screenLayouts={effectiveLayouts}
        screenSensors={screenSensors}
        editMode={editMode}
        activeScreen={activeScreen}
        gap={gap}
        editingId={editingId}
        setEditingId={setEditingId}
        setSelectedSensor={setSelectedSensor}
        loadSensorsForScreen={loadSensorsForScreen}
        onLayoutChange={onLayoutChange}
        onSave={onSave}
        onDelete={onDelete}
        forcedBreakpoint={forcedBreakpoint}
        shortcuts={shortcuts}
        mode={mode}
        widgets={dashboardWidgets}
        onWidgetsChange={onDashboardWidgetsChange}
      />
      {!dashboardWidgets?.length && emptyState}
      </>
    )
  }

  if (viewMode === 'canvas') {
    if (emptyState) return emptyState
    return (
      <Suspense fallback={null}>
      <CanvasView
        screenSensors={screenSensors}
        canvasLayouts={canvasLayouts}
        editMode={editMode}
        activeScreen={activeScreen}
        editingId={editingId}
        setEditingId={setEditingId}
        setSelectedSensor={setSelectedSensor}
        loadSensorsForScreen={loadSensorsForScreen}
        onLayoutChange={onCanvasLayoutChange}
        onSave={onSave}
        onDelete={onDelete}
        shortcuts={shortcuts}
        mode={mode}
      />
      </Suspense>
    )
  }

  if (viewMode === 'scada') {
    return (
      <Suspense fallback={<div style={{ height: 400, display: 'flex', alignItems: 'center', justifyContent: 'center', color: 'var(--muted)' }}>Loading 2D View...</div>}>
        <ScadaView
          sensors={screenSensors}
          activeScreen={activeScreen}
          scadaEquipment={scadaEquipment}
          scadaConnections={scadaConnections}
          loaded={scadaLoaded}
          onEditModeChange={onScadaEditModeChange}
          onSave={async (screenId: string, equipment: any[], connections: any[]) => {
            await Promise.all([
              saveScadaEquipmentMut.mutateAsync({ screenId, items: equipment }),
              saveScadaConnectionsMut.mutateAsync({ screenId, items: connections }),
            ])
          }}
          onSensorClick={(id: number) => setSelectedSensor(id)}
          isAdmin={isAdmin}
          toolbarSlotSetter={scadaToolbarSlotSetter}
          onOpenDesigner={onOpenDesigner}
          screenName={screenName}
          onPairPhone={onPairPhone}
          allSensors={sensors}
          onNavigateScreen={onNavigateScreen}
        />
      </Suspense>
    )
  }

  return (
    <Suspense fallback={<div style={{ height: 400, display: 'flex', alignItems: 'center', justifyContent: 'center', color: 'var(--muted)' }}>Loading 3D View...</div>}>
      <DigitalTwinView
        sensors={screenSensors}
        activeScreen={activeScreen}
        twinLayouts={twinLayouts}
        twinCamera={twinCamera}
        twinConnections={twinConnections}
        onSwitchToCards={() => setSelectedSensor(null)}
        onEquipmentClick={(eqId: string) => {
          const sensor = sensors.find(s => s.equipment_id === eqId)
          if (sensor) setSelectedSensor(sensor.id)
        }}
        onSensorUpdate={(s: SensorConfig) => updateSensorMut.mutate(s)}
        onSaveLayouts={(equipment: any[]) => {
          saveTwinLayoutMut.mutate({
            screenId: activeScreen,
            items: equipment.map((e: any) => ({
              equipment_id: e.id, equipment_type: e.type, equipment_name: e.name,
              position_x: e.position[0], position_z: e.position[2], rotation_y: e.rotation,
            }))
          })
        }}
        onSaveConnections={(connections: any[]) => {
          saveTwinConnectionsMut.mutate({
            screenId: activeScreen,
            connections: connections.map((c: any) => ({ from_id: c.from, to_id: c.to })),
          })
        }}
        scadaEquipment={scadaEquipment}
        scadaConnections={scadaConnections}
        screenName={screenName}
        onSensorClick={(id: number) => setSelectedSensor(id)}
        onSaveCamera={(camera: any) => {
          const actualId = activeScreen === 'all' ? '__overview' : activeScreen
          fetchOk(`/api/v1/screens/${actualId}/twin-camera`, { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(camera) })
        }}
      />
    </Suspense>
  )
}
