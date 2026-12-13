import React, { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { Canvas, useFrame, useThree } from '@react-three/fiber'
import { Environment, Html, Lightformer, Line, OrbitControls, PerformanceMonitor } from '@react-three/drei'
import * as THREE from 'three'
import type { SensorConfig, SensorData } from '../types'
import type { WidgetInstance } from '../scada2/widgets/types'
import { useTrackedCurrentValues } from '../store/dashboardStore'
import { liveReader } from '../designer/bindings'
import { hasActions } from '../scada2/actions'
import { PopupLayer, ScreenHostProvider } from '../scada2/ScreenHost'
import { useScreenHost } from '../scada2/screenContext'
import { AlarmBanner } from '../scada2/AlarmBanner'
import { openTrend } from '../trend/TrendPopup'
import { toast } from '../components/Toast'
import { useRole } from '../RoleContext'
import { CameraRig, type CameraGoal } from '../twin3d/Stage'
import { kpiLive, modelLive, pipeLive, sceneOf, type Camera, type ModelLive, type Scene, type SceneArea, type SceneModel, type SceneRow } from '../scada2/scene3d'
import { EquipmentModel } from './models'
import { Pipe3D } from './Pipes'
import { M, STATE, stateColor } from './materials'

// The runtime of a 3D screen (scada2/scene3d.ts): the plant to orbit, live
// from the same bindings as the 2D parts. Clicking a model runs its actions,
// so it opens the same faceplate popup as the 2D drawing; areas are camera
// presets with a link to their 2D screen. Format: docs/screen-format.md#3d-screens.

interface Props {
  rows: WidgetInstance[]
  /** Every tag (bindings and actions name tags by ref). */
  sensors: SensorConfig[]
  screenName: string
  activeScreen: string
  /** Area to look at (from a link or the URL). */
  area?: string
  isAdmin: boolean
  onNavigate?: (id: string, opts?: { area?: string }) => void
}

const STAGE = { w: 1920, h: 1080 }
const BG = '#e6e9ec'
const INK = '#1f2328'
const MUTED = '#5b636e'
const PANEL: React.CSSProperties = { background: 'rgba(255,255,255,.9)', border: '1px solid #c4c9cf', borderRadius: 6, boxShadow: '0 2px 8px rgba(31,35,40,.08)' }

/** WebGL2, which the 3D view needs; checked once. */
let webgl2: boolean | null = null
export function hasWebGL2(): boolean {
  if (webgl2 != null) return webgl2
  try {
    const c = document.createElement('canvas')
    webgl2 = !!c.getContext('webgl2')
  } catch {
    webgl2 = false
  }
  return webgl2
}

export function Scene3DView(props: Props) {
  const { sensors, activeScreen, onNavigate } = props
  const { canOperate } = useRole()
  return (
    <ScreenHostProvider screen={activeScreen} sensors={sensors} canOperate={canOperate} onNavigate={onNavigate}>
      <div data-testid="scene3d" style={{ flex: 1, display: 'flex', flexDirection: 'column', height: 'calc(100vh - 150px)', minHeight: 520, overflow: 'hidden' }}>
        <div style={{ flex: 1, position: 'relative', minHeight: 420, background: BG }}>
          {hasWebGL2() && !forcedFallback() ? <SceneCanvasView {...props} /> : <SceneFallback {...props} />}
          <PopupOverlay sensors={sensors} />
        </div>
        <AlarmBanner />
      </div>
    </ScreenHostProvider>
  )
}

/** `?no3d` in the URL shows the fallback (for checking it on a machine with WebGL2). */
const forcedFallback = () => typeof location !== 'undefined' && new URLSearchParams(location.search).has('no3d')

/** Open faceplate popups, on a 1920 × 1080 stage fitted over the scene. */
function PopupOverlay({ sensors }: { sensors: SensorConfig[] }) {
  const ref = useRef<HTMLDivElement>(null)
  const [box, setBox] = useState({ w: 0, h: 0 })
  useEffect(() => {
    const el = ref.current
    if (!el) return
    const ro = new ResizeObserver(() => setBox({ w: el.clientWidth, h: el.clientHeight }))
    ro.observe(el)
    return () => ro.disconnect()
  }, [])
  const s = box.w && box.h ? Math.min(box.w / STAGE.w, box.h / STAGE.h) : 1
  return (
    <div ref={ref} style={{ position: 'absolute', inset: 0, pointerEvents: 'none', overflow: 'hidden', zIndex: 40 }}>
      <div className="vt-scene-popups" style={{
        position: 'absolute', left: (box.w - STAGE.w * s) / 2, top: (box.h - STAGE.h * s) / 2, width: STAGE.w, height: STAGE.h,
        transform: `scale(${s})`, transformOrigin: '0 0',
      }}>
        <PopupLayer sensors={sensors} stage={STAGE} scale={s} />
      </div>
    </div>
  )
}

/** Live readers for one component: tag values by ref and alarm status by tag id. */
function useLive() {
  const host = useScreenHost()
  const values = useTrackedCurrentValues()
  const index = host?.refIndex ?? new Map<string, number>()
  return {
    read: liveReader(index, values),
    statusOf: (id: number) => (values as Record<string, SensorData | undefined>)[String(id)]?.status,
  }
}

/** Click on a model: its actions (the faceplate popup), else the trend of its first tag. */
function useActivate() {
  const host = useScreenHost()
  return useCallback((row: SceneRow, read: (ref: string) => number | null) => {
    if (hasActions(row.config)) host?.run(row as unknown as WidgetInstance, read, null)
    else if (row.sensorId != null) openTrend(row.sensorId)
  }, [host])
}

const interactive = (row: SceneRow) => hasActions(row.config) || row.sensorId != null

// ── The scene ──

function SceneCanvasView({ rows, screenName, area, isAdmin }: Props) {
  const scene = useMemo(() => sceneOf(rows as SceneRow[], screenName), [rows, screenName])
  const host = useScreenHost()
  const [selected, setSelected] = useState<string | null>(null)
  const [hovered, setHovered] = useState<string | null>(null)
  const [labels, setLabels] = useState(true)
  const [orbit, setOrbit] = useState(false)
  const [goal, setGoal] = useState<CameraGoal | null>(null)
  const [dpr, setDpr] = useState(1.5)
  const [current, setCurrent] = useState<string>('')
  const probe = useRef<{ camera: THREE.Camera | null; controls: any }>({ camera: null, controls: null })
  const arrive = useCallback(() => setGoal(null), [])

  const startArea = scene.areas.find(a => a.id === area)
  const start = startArea?.camera ?? scene.camera
  const flyTo = useCallback((c: Camera, id: string) => { setSelected(null); setCurrent(id); setGoal({ pos: c.pos, target: c.target }) }, [])
  // A link to another area of this screen while it is open.
  useEffect(() => {
    const a = scene.areas.find(x => x.id === area)
    if (a) flyTo(a.camera, a.id)
  }, [area, scene, flyTo])

  const copyView = () => {
    const { camera, controls } = probe.current
    if (!camera || !controls) return
    const r = (v: THREE.Vector3) => [v.x, v.y, v.z].map(n => Math.round(n * 10) / 10)
    const text = JSON.stringify({ pos: r(camera.position), target: r(controls.target) })
    void navigator.clipboard?.writeText(text).then(() => toast.success('Camera copied: paste it as an area camera'), () => toast.info(text))
  }

  const shadow = Math.max(scene.bounds.sx, scene.bounds.sz) * 0.62 + 6
  return (
    <>
      <Canvas
        shadows
        dpr={dpr}
        gl={{ antialias: true, powerPreference: 'high-performance' }}
        camera={{ position: start.pos, fov: 40, near: 0.1, far: 1500 }}
        onCreated={({ camera, gl }) => {
          camera.lookAt(...start.target)
          gl.shadowMap.autoUpdate = false
          gl.shadowMap.needsUpdate = true
        }}
        onPointerMissed={() => setSelected(null)}
        style={{ position: 'absolute', inset: 0 }}
      >
        <PerformanceMonitor onDecline={() => setDpr(1)} onIncline={() => setDpr(1.5)} />
        <color attach="background" args={[BG]} />
        <fog attach="fog" args={[BG, shadow * 3, shadow * 7]} />
        <hemisphereLight args={['#ffffff', '#aab1b9', 1.1]} />
        <directionalLight
          position={[scene.bounds.cx + shadow * 0.5, shadow * 1.1, scene.bounds.cz + shadow * 0.7]}
          intensity={1.9}
          castShadow
          shadow-mapSize={[2048, 2048]}
          shadow-bias={-0.0005}
          shadow-normalBias={0.04}
          shadow-camera-left={-shadow}
          shadow-camera-right={shadow}
          shadow-camera-top={shadow}
          shadow-camera-bottom={-shadow}
          shadow-camera-near={1}
          shadow-camera-far={shadow * 4}
          target-position={[scene.bounds.cx, 0, scene.bounds.cz]}
        />
        <Environment resolution={128} frames={1}>
          <Lightformer intensity={1.4} position={[0, 12, 0]} rotation-x={Math.PI / 2} scale={[40, 40, 1]} color="#ffffff" />
          <Lightformer intensity={0.7} position={[-20, 4, 0]} rotation-y={Math.PI / 2} scale={[30, 6, 1]} color="#dfe6ee" />
          <Lightformer intensity={0.5} position={[20, 4, 10]} rotation-y={-Math.PI / 2} scale={[30, 6, 1]} color="#f4ece0" />
        </Environment>
        <ShadowRefresh />
        <mesh rotation={[-Math.PI / 2, 0, 0]} position={[scene.bounds.cx, -0.01, scene.bounds.cz]} receiveShadow material={M.floor}>
          <planeGeometry args={[shadow * 12, shadow * 12]} />
        </mesh>
        <OrbitControls makeDefault target={start.target} enableDamping dampingFactor={0.08} rotateSpeed={0.7} zoomSpeed={0.8}
          maxPolarAngle={1.47} minDistance={2} maxDistance={shadow * 5} autoRotate={orbit} autoRotateSpeed={0.4} />
        <CameraRig goal={goal} onArrive={arrive} />
        <Probe into={probe} scene={scene} />
        {scene.areas.map(a => <AreaPad key={a.id} a={a} />)}
        <LivePipes scene={scene} />
        {scene.models.map(m => (
          <LiveModel key={m.id} m={m} selected={selected === m.id} hovered={hovered === m.id} labels={labels} labelRange={scene.labelRange}
            onSelect={setSelected} onHover={setHovered} />
        ))}
      </Canvas>

      {/* Title and key figures */}
      <div style={{ position: 'absolute', zIndex: 20, top: 12, left: 14, right: 14, display: 'flex', alignItems: 'flex-start', gap: 12, pointerEvents: 'none' }}>
        <div style={{ ...PANEL, padding: '8px 12px' }}>
          <div style={{ fontSize: 16, fontWeight: 700, color: INK }}>{scene.title}</div>
          <div style={{ marginTop: 3, display: 'flex', alignItems: 'center', gap: 6, fontSize: 11, color: MUTED }}>
            <span style={{ width: 7, height: 7, borderRadius: 4, background: STATE.running }} /> live · {scene.models.length} assets · {scene.pipes.length} pipe runs
          </div>
        </div>
        <span style={{ flex: 1 }} />
        {scene.kpis.slice(0, 5).map(k => <KpiTile key={k.id} row={k.row} />)}
      </div>

      {/* Camera presets, links to the 2D screens, view toggles */}
      <div style={{ position: 'absolute', zIndex: 20, left: 14, top: 84, display: 'flex', flexDirection: 'column', gap: 4, width: 210 }}>
        <div style={{ display: 'flex', gap: 4 }}>
          <NavBtn active={current === ''} onClick={() => flyTo(scene.camera, '')} testId="scene3d-area-overview">Plant overview</NavBtn>
          {scene.screen && <NavBtn small onClick={() => host?.open(scene.screen, 'replace')} title="Open the 2D plant overview" testId="scene3d-2d-overview">2D</NavBtn>}
        </div>
        {scene.areas.map(a => (
          <div key={a.id} style={{ display: 'flex', gap: 4 }}>
            <NavBtn active={current === a.id} onClick={() => flyTo(a.camera, a.id)} testId={`scene3d-area-${a.id}`}>{a.title}</NavBtn>
            {a.screen && <NavBtn small onClick={() => host?.open(a.screen, 'replace')} title={`Open the 2D screen of ${a.title}`} testId={`scene3d-2d-${a.id}`}>2D</NavBtn>}
          </div>
        ))}
        <div style={{ height: 6 }} />
        <NavBtn active={labels} onClick={() => setLabels(v => !v)}>Value labels</NavBtn>
        <NavBtn active={orbit} onClick={() => setOrbit(v => !v)} testId="scene3d-orbit">Auto orbit</NavBtn>
        {isAdmin && <NavBtn onClick={copyView} title="Copy this camera for an area's camera preset">Copy camera</NavBtn>}
      </div>

      <div style={{ position: 'absolute', zIndex: 20, left: 14, bottom: 12, display: 'flex', gap: 12, padding: '6px 10px', ...PANEL, fontSize: 11, color: MUTED }}>
        <StateLegend models={scene.models} />
        <Legend color="#4f86c6">Flow</Legend>
        <span style={{ color: '#7b838c' }}>Drag to orbit · scroll to zoom · click equipment</span>
      </div>
    </>
  )
}

/** Shadows are drawn once per two seconds: the plant hardly moves, so the GPU need not redraw them every frame. */
function ShadowRefresh() {
  const gl = useThree(s => s.gl)
  const t = useRef(0)
  useFrame((_, dt) => {
    t.current += dt
    if (t.current > 2) { t.current = 0; gl.shadowMap.needsUpdate = true }
  })
  return null
}

function Probe({ into, scene }: { into: React.MutableRefObject<{ camera: THREE.Camera | null; controls: any }>; scene: Scene }) {
  const camera = useThree(s => s.camera)
  const controls = useThree(s => s.controls)
  const gl = useThree(s => s.gl)
  into.current = { camera, controls }
  // For scripted demos and tests: where a model is on screen (CSS px in the page), so a script can click it.
  useEffect(() => {
    const w = window as any
    w.__voltrusScene3d = {
      screenPos(id: string) {
        const m = scene.models.find(x => x.id === id)
        if (!m) return null
        const v = new THREE.Vector3(m.x, m.elev + m.h * 0.5, m.z).project(camera)
        const r = gl.domElement.getBoundingClientRect()
        return { x: r.left + ((v.x + 1) / 2) * r.width, y: r.top + ((1 - v.y) / 2) * r.height }
      },
    }
    return () => { delete w.__voltrusScene3d }
  }, [camera, gl, scene])
  return null
}

/** One model, subscribed to its own tags only. */
const LiveModel = memo(function LiveModel({ m, selected, hovered, labels, labelRange, onSelect, onHover }: {
  m: SceneModel; selected: boolean; hovered: boolean; labels: boolean; labelRange: number; onSelect: (id: string | null) => void; onHover: (id: string | null) => void
}) {
  const { read, statusOf } = useLive()
  const activate = useActivate()
  const live = modelLive(m.row, read, statusOf)
  if (!live.visible) return null
  const can = interactive(m.row)
  const ring = Math.max(m.w, m.d) / 2 + 0.35
  const top = m.elev + m.h
  return (
    <group position={[m.x, 0, m.z]}>
      <group position={[0, m.elev, 0]} rotation={[0, m.rot, 0]}
        onClick={can ? e => { e.stopPropagation(); onSelect(m.id); activate(m.row, read) } : undefined}
        onPointerOver={can ? e => { e.stopPropagation(); onHover(m.id); document.body.style.cursor = 'pointer' } : undefined}
        onPointerOut={can ? () => { onHover(null); document.body.style.cursor = '' } : undefined}>
        <EquipmentModel m={m} live={live} c={m.row.config} />
      </group>
      {(selected || hovered) && (
        <mesh rotation={[-Math.PI / 2, 0, 0]} position={[0, m.elev + 0.03, 0]}>
          <ringGeometry args={[ring, ring + (selected ? 0.14 : 0.08), 48]} />
          <meshBasicMaterial color={selected ? '#1d6fb8' : '#5d9bd5'} transparent opacity={selected ? 0.95 : 0.6} />
        </mesh>
      )}
      {(live.alarm || live.state === 'fault') && <AlarmPulse radius={ring} y={m.elev} crit={live.alarm === 'crit' || live.state === 'fault'} />}
      {labels && (live.label || live.value) && (
        <ValueLabel live={live} y={top + 0.45} range={typeof m.row.config?.labelRange === 'number' ? m.row.config.labelRange : labelRange} />
      )}
    </group>
  )
})

/** Pulsing ring on the floor round equipment in alarm: red for a trip or a critical alarm, amber for a warning. */
function AlarmPulse({ radius, y, crit }: { radius: number; y: number; crit: boolean }) {
  const ref = useRef<THREE.Mesh>(null)
  const mat = useMemo(() => new THREE.MeshBasicMaterial({ color: crit ? STATE.fault : STATE.warn, transparent: true, depthWrite: false }), [crit])
  useEffect(() => () => mat.dispose(), [mat])
  useFrame(({ clock }) => {
    const k = (clock.elapsedTime * 1.1) % 1
    if (ref.current) ref.current.scale.setScalar(1 + k * 0.7)
    mat.opacity = 0.85 * (1 - k)
  })
  return (
    <group position={[0, y + 0.04, 0]}>
      <mesh ref={ref} rotation={[-Math.PI / 2, 0, 0]} material={mat}><ringGeometry args={[radius, radius + 0.22, 48]} /></mesh>
      <mesh rotation={[-Math.PI / 2, 0, 0]}>
        <ringGeometry args={[radius - 0.05, radius + 0.05, 48]} />
        <meshBasicMaterial color={crit ? STATE.fault : STATE.warn} />
      </mesh>
    </group>
  )
}

/** Label over a model: tag, value lines, alarm-coloured; hidden when the camera is far away (`labelRange`, m). */
function ValueLabel({ live, y, range }: { live: ModelLive; y: number; range: number }) {
  const ref = useRef<HTMLDivElement>(null)
  const anchor = useRef<THREE.Group>(null)
  const here = useMemo(() => new THREE.Vector3(), [])
  const shown = useRef(true)
  useFrame(({ camera }) => {
    const el = ref.current, g = anchor.current
    if (!el || !g) return
    g.getWorldPosition(here)
    const on = camera.position.distanceTo(here) < range
    if (on !== shown.current) { shown.current = on; el.style.display = on ? 'flex' : 'none' }
  })
  const alarm = live.alarm ?? (live.state === 'fault' ? 'crit' : null)
  const border = alarm === 'crit' ? STATE.fault : alarm === 'warn' ? STATE.warn : '#c4c9cf'
  return (
    <group ref={anchor} position={[0, y, 0]}>
    <Html center zIndexRange={[10, 0]} style={{ pointerEvents: 'none' }}>
      <div ref={ref} className={alarm === 'crit' ? 'hmi-blink' : undefined} style={{
        display: 'flex', flexDirection: 'column', alignItems: 'center', padding: '3px 7px', borderRadius: 4, whiteSpace: 'nowrap',
        background: 'rgba(255,255,255,.92)', border: `1px solid ${border}`, borderLeft: `3px solid ${live.state === 'idle' ? border : stateColor(live.state)}`,
        boxShadow: '0 2px 6px rgba(31,35,40,.15)', fontFamily: 'Inter, sans-serif',
      }}>
        {live.label && <div style={{ fontSize: 11, fontWeight: 700, color: INK, letterSpacing: '.02em' }}>{live.label}</div>}
        {live.value && <div style={{ fontFamily: 'var(--font-mono)', fontSize: 11, fontWeight: 700, color: alarm ? border : INK }}>{live.value}</div>}
        {live.value2 && <div style={{ fontFamily: 'var(--font-mono)', fontSize: 10, color: MUTED }}>{live.value2}</div>}
      </div>
    </Html>
    </group>
  )
}

function LivePipes({ scene }: { scene: Scene }) {
  const { read } = useLive()
  return <>{scene.pipes.map(p => { const l = pipeLive(p.row, read); return <Pipe3D key={p.id} pipe={p} flowing={l.flow} color={l.color} /> })}</>
}

function textTexture(title: string, subtitle: string): THREE.CanvasTexture {
  const c = document.createElement('canvas')
  c.width = 1024
  c.height = 160
  const g = c.getContext('2d')!
  g.fillStyle = 'rgba(74,80,89,0.85)'
  g.font = '700 72px Inter, sans-serif'
  g.fillText(title.toUpperCase(), 8, 80)
  if (subtitle) {
    g.fillStyle = 'rgba(91,99,110,0.7)'
    g.font = '500 44px Inter, sans-serif'
    g.fillText(subtitle, 10, 140)
  }
  const t = new THREE.CanvasTexture(c)
  t.anisotropy = 8
  return t
}

/** Floor pad per area with its name painted on the floor. */
function AreaPad({ a }: { a: SceneArea }) {
  const tex = useMemo(() => textTexture(a.title, a.subtitle), [a.title, a.subtitle])
  useEffect(() => () => tex.dispose(), [tex])
  const y = 0.02
  const x0 = a.x - a.w / 2, x1 = a.x + a.w / 2, z0 = a.z - a.d / 2, z1 = a.z + a.d / 2
  const tw = Math.min(a.w * 0.7, 12)
  const th = (tw * 160) / 1024
  return (
    <group>
      <mesh position={[a.x, 0.005, a.z]} receiveShadow material={M.pad}><boxGeometry args={[a.w, 0.01, a.d]} /></mesh>
      <Line points={[[x0, y, z0], [x1, y, z0], [x1, y, z1], [x0, y, z1], [x0, y, z0]]} color="#9aa1a9" lineWidth={1.5} />
      <mesh rotation={[-Math.PI / 2, 0, 0]} position={[x0 + tw / 2 + 0.3, y + 0.002, z1 - th / 2 - 0.3]}>
        <planeGeometry args={[tw, th]} />
        <meshBasicMaterial map={tex} transparent depthWrite={false} />
      </mesh>
    </group>
  )
}

// ── Overlays ──

function KpiTile({ row }: { row: SceneRow }) {
  const { read } = useLive()
  const k = kpiLive(row, read)
  return (
    <div style={{ ...PANEL, minWidth: 120, padding: '6px 11px' }}>
      <div style={{ fontSize: 9, fontWeight: 700, letterSpacing: '.08em', color: MUTED, textTransform: 'uppercase', whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis', maxWidth: 170 }}>{k.label}</div>
      <div style={{ fontFamily: 'var(--font-mono)', fontSize: 19, fontWeight: 700, color: INK }}>
        {k.value} <span style={{ fontSize: 11, color: MUTED, fontWeight: 500 }}>{k.unit}</span>
      </div>
    </div>
  )
}

function StateLegend({ models }: { models: SceneModel[] }) {
  const { read, statusOf } = useLive()
  const n: Record<string, number> = {}
  let alarms = 0
  for (const m of models) {
    if (m.row.config?.bindings?.state == null && m.row.config?.state == null) continue
    const l = modelLive(m.row, read, statusOf)
    n[l.state] = (n[l.state] ?? 0) + 1
    if (l.alarm) alarms++
  }
  return (
    <>
      <Legend color={STATE.running}>Running {n.running ?? 0}</Legend>
      <Legend color={STATE.stopped}>Stopped {(n.stopped ?? 0) + (n.idle ?? 0)}</Legend>
      <Legend color={STATE.fault}>Tripped {n.fault ?? 0}</Legend>
      <Legend color={STATE.warn}>In alarm {alarms}</Legend>
    </>
  )
}

function NavBtn({ children, onClick, active, small, title, testId }: { children: React.ReactNode; onClick: () => void; active?: boolean; small?: boolean; title?: string; testId?: string }) {
  return (
    <button onClick={onClick} title={title} data-testid={testId} style={{
      flex: small ? '0 0 auto' : 1, minWidth: 0, textAlign: small ? 'center' : 'left', padding: small ? '6px 8px' : '6px 10px', borderRadius: 5, fontSize: 12, fontWeight: 600, cursor: 'pointer',
      color: active ? '#ffffff' : INK, background: active ? '#4a5059' : '#ffffff',
      border: `1px solid ${active ? '#4a5059' : '#c4c9cf'}`, whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis',
    }}>{children}</button>
  )
}

function Legend({ color, children }: { color: string; children: React.ReactNode }) {
  return <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}><span style={{ width: 8, height: 8, borderRadius: 2, background: color }} />{children}</span>
}

// ── Without WebGL2 ──

/** The same plant as live cards per area, when the browser has no WebGL2: still opens faceplates and 2D screens. */
function SceneFallback({ rows, screenName }: Props) {
  const scene = useMemo(() => sceneOf(rows as SceneRow[], screenName), [rows, screenName])
  const host = useScreenHost()
  const groups = useMemo(() => {
    const inArea = (m: SceneModel, a: SceneArea) => Math.abs(m.x - a.x) <= a.w / 2 && Math.abs(m.z - a.z) <= a.d / 2
    const used = new Set<string>()
    const out = scene.areas.map(a => {
      const ms = scene.models.filter(m => !used.has(m.id) && inArea(m, a) && (m.row.config?.label || m.row.config?.bindings?.label))
      ms.forEach(m => used.add(m.id))
      return { a, ms }
    })
    const rest = scene.models.filter(m => !used.has(m.id) && m.row.config?.label)
    if (rest.length) out.push({ a: { id: '', title: 'Other', subtitle: '', screen: '' } as SceneArea, ms: rest })
    return out
  }, [scene])
  return (
    <div data-testid="scene3d-fallback" style={{ position: 'absolute', inset: 0, overflow: 'auto', padding: 16, color: INK }}>
      <div style={{ ...PANEL, padding: '10px 14px', marginBottom: 12 }}>
        <div style={{ fontSize: 16, fontWeight: 700 }}>{scene.title}</div>
        <div style={{ fontSize: 12, color: MUTED, marginTop: 2 }}>This browser has no WebGL2, so the 3D view is shown as a list. Values stay live; click equipment for its faceplate.</div>
      </div>
      {groups.map(({ a, ms }) => (
        <div key={a.id || 'other'} style={{ marginBottom: 14 }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginBottom: 6 }}>
            <div style={{ fontSize: 13, fontWeight: 700, letterSpacing: '.04em', textTransform: 'uppercase', color: MUTED }}>{a.title}</div>
            {a.screen && <NavBtn small onClick={() => host?.open(a.screen, 'replace')}>2D screen</NavBtn>}
          </div>
          <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(170px, 1fr))', gap: 8 }}>
            {ms.map(m => <FallbackCard key={m.id} m={m} />)}
          </div>
        </div>
      ))}
    </div>
  )
}

function FallbackCard({ m }: { m: SceneModel }) {
  const { read, statusOf } = useLive()
  const activate = useActivate()
  const live = modelLive(m.row, read, statusOf)
  const alarm = live.alarm ?? (live.state === 'fault' ? 'crit' : null)
  return (
    <button onClick={() => activate(m.row, read)} disabled={!interactive(m.row)} className={alarm === 'crit' ? 'hmi-blink' : undefined} style={{
      ...PANEL, textAlign: 'left', padding: '8px 10px', cursor: interactive(m.row) ? 'pointer' : 'default', color: INK,
      borderLeft: `4px solid ${alarm === 'crit' ? STATE.fault : alarm === 'warn' ? STATE.warn : stateColor(live.state)}`,
    }}>
      <div style={{ fontSize: 12, fontWeight: 700 }}>{live.label || m.id}</div>
      <div style={{ fontSize: 11, color: MUTED }}>{live.state !== 'idle' ? live.state : m.kind.replace('_', ' ')}{live.level != null ? ` · ${Math.round(live.level * 100)} %` : ''}</div>
      {live.value && <div style={{ fontFamily: 'var(--font-mono)', fontSize: 12, fontWeight: 700 }}>{live.value}</div>}
      {live.value2 && <div style={{ fontFamily: 'var(--font-mono)', fontSize: 11, color: MUTED }}>{live.value2}</div>}
    </button>
  )
}
