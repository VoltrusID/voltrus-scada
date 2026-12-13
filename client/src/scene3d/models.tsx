import { useLayoutEffect, useMemo, useRef } from 'react'
import { useFrame } from '@react-three/fiber'
import * as THREE from 'three'
import type { ModelLive, SceneModel } from '../scada2/scene3d'
import { M, productMat, stateMat } from './materials'

// Procedural, parametric equipment for 3D screens. Every model is drawn in
// its own frame: origin at the centre of its footprint on its base, x along
// the row's width, z along its depth (the row's `height`), y up to `h`.
// Parameters come from the row config (bottom, agitator, jacket, legs, count).

export interface ModelProps { m: SceneModel; live: ModelLive; c: Record<string, any> }

const HALF_PI = Math.PI / 2

/** Rotates its children about `axis` while active, easing to a stop when not. */
function Spin({ active, axis = 'y', speed = 4, children }: { active: boolean; axis?: 'x' | 'y' | 'z'; speed?: number; children: React.ReactNode }) {
  const ref = useRef<THREE.Group>(null)
  const v = useRef(0)
  useFrame((_, dt) => {
    v.current += ((active ? speed : 0) - v.current) * Math.min(1, dt * 2)
    if (ref.current) ref.current.rotation[axis] += v.current * Math.min(dt, 0.1)
  })
  return <group ref={ref}>{children}</group>
}

/** Scales its children in y towards a 0..1 level, so vessels fill and drain smoothly. */
function Level({ level, children }: { level: number; children: React.ReactNode }) {
  const ref = useRef<THREE.Group>(null)
  const v = useRef(level)
  useFrame((_, dt) => {
    v.current += (level - v.current) * Math.min(1, dt * 1.5)
    if (ref.current) {
      ref.current.scale.y = Math.max(0.001, v.current)
      ref.current.visible = v.current > 0.004
    }
  })
  return <group ref={ref}>{children}</group>
}

/** Every mesh below casts and receives shadows. */
function Shadowed({ children }: { children: React.ReactNode }) {
  const ref = useRef<THREE.Group>(null)
  useLayoutEffect(() => {
    ref.current?.traverse(o => {
      const mesh = o as THREE.Mesh
      if (mesh.isMesh && !(mesh.material as THREE.Material).transparent) { mesh.castShadow = true; mesh.receiveShadow = true }
    })
  })
  return <group ref={ref}>{children}</group>
}

/** Status lamp: lit while running or tripped, pulsing when tripped. */
function Lamp({ live, at }: { live: ModelLive; at: [number, number, number] }) {
  const ref = useRef<THREE.Mesh>(null)
  useFrame(({ clock }) => {
    if (ref.current) ref.current.scale.setScalar(live.state === 'fault' ? 1 + 0.35 * Math.abs(Math.sin(clock.elapsedTime * 5)) : 1)
  })
  return (
    <group position={at}>
      <mesh position={[0, 0.12, 0]} material={M.trim}><cylinderGeometry args={[0.02, 0.02, 0.24, 6]} /></mesh>
      <mesh ref={ref} position={[0, 0.28, 0]} material={stateMat(live.state, true)}><sphereGeometry args={[0.08, 14, 10]} /></mesh>
    </group>
  )
}

function Ladder({ x, z, y0 = 0, H, rotY = 0 }: { x: number; z: number; y0?: number; H: number; rotY?: number }) {
  const rungs = Math.max(2, Math.floor(H / 0.35))
  return (
    <group position={[x, y0, z]} rotation={[0, rotY, 0]}>
      {[-0.2, 0.2].map(o => <mesh key={o} position={[0, H / 2, o]} material={M.rail}><boxGeometry args={[0.04, H, 0.04]} /></mesh>)}
      {Array.from({ length: rungs }).map((_, i) => (
        <mesh key={i} position={[0, 0.3 + i * ((H - 0.4) / rungs), 0]} material={M.rail}><boxGeometry args={[0.03, 0.03, 0.4]} /></mesh>
      ))}
    </group>
  )
}

/** Horizontal motor along x, painted in its state colour, fan cowl at +x. */
function Motor({ x, y, r, len, live }: { x: number; y: number; r: number; len: number; live: ModelLive }) {
  return (
    <group position={[x, y, 0]}>
      <mesh rotation={[0, 0, HALF_PI]} material={stateMat(live.state)}><cylinderGeometry args={[r, r, len, 24]} /></mesh>
      <mesh position={[len / 2 + r * 0.2, 0, 0]} rotation={[0, 0, HALF_PI]} material={M.trim}><cylinderGeometry args={[r * 0.95, r * 0.95, r * 0.4, 24]} /></mesh>
      <mesh position={[0, r * 1.05, 0]} material={M.trim}><boxGeometry args={[len * 0.3, r * 0.35, r * 0.7]} /></mesh>
      <mesh position={[0, -r * 0.8, 0]} material={M.trim}><boxGeometry args={[len * 0.8, r * 0.4, r * 1.4]} /></mesh>
    </group>
  )
}

/** Shaft coupling with a stripe that turns while running. */
function Coupling({ x, y, r, live }: { x: number; y: number; r: number; live: ModelLive }) {
  return (
    <group position={[x, y, 0]}>
      <Spin active={live.state === 'running'} axis="x" speed={14}>
        <mesh rotation={[0, 0, HALF_PI]} material={M.steel}><cylinderGeometry args={[r, r, r * 1.6, 14]} /></mesh>
        <mesh position={[0, r, 0]} material={stateMat(live.state, true)}><boxGeometry args={[r * 1.6, r * 0.2, r * 0.4]} /></mesh>
      </Spin>
    </group>
  )
}

function Saddles({ L, r, y }: { L: number; r: number; y: number }) {
  return (
    <>
      {[-1, 1].map(s => (
        <mesh key={s} position={[s * L * 0.3, y / 2, 0]} material={M.trim}><boxGeometry args={[0.18, y, r * 1.5]} /></mesh>
      ))}
    </>
  )
}

// ── Vessels ──

/** Vertical vessel: tank, crystalliser, silo, leaf filter. */
export function VesselModel({ m, live, c }: ModelProps) {
  const r = (Math.min(m.w, m.d) / 2) * 0.94
  const defaults = {
    tank: { bottom: 'dish', legs: false }, crystalliser: { bottom: 'cone', legs: true, agitator: true, jacket: true },
    silo: { bottom: 'cone', legs: true }, leaf_filter: { bottom: 'cone', legs: true, flange: true },
  } as Record<string, Record<string, any>>
  const p = { ...defaults[m.kind], ...c }
  const bottom: string = p.bottom ?? 'dish'
  const legs = p.legs === true
  const coneH = bottom === 'cone' ? r * (m.kind === 'silo' ? 1.2 : 0.85) : bottom === 'dish' ? r * 0.28 : 0
  const legH = legs ? Math.max(0.5, m.h * (m.kind === 'silo' ? 0.25 : 0.14)) : 0.15
  const topH = r * 0.26
  const y0 = legH + coneH
  const H = Math.max(0.5, m.h - y0 - topH)
  const seeThrough = live.level != null
  const running = live.state === 'running'
  return (
    <Shadowed>
      {legs
        ? [0, 1, 2, 3].map(i => {
            const a = (i / 4) * Math.PI * 2 + Math.PI / 4
            return <mesh key={i} position={[Math.cos(a) * r * 0.82, (legH + coneH * 0.4) / 2, Math.sin(a) * r * 0.82]} material={M.trim}><boxGeometry args={[0.12, legH + coneH * 0.4, 0.12]} /></mesh>
          })
        : <mesh position={[0, 0.075, 0]} material={M.concrete}><cylinderGeometry args={[r * 1.08, r * 1.1, 0.15, 32]} /></mesh>}
      {bottom === 'cone' && (
        <mesh position={[0, legH + coneH / 2, 0]} rotation={[Math.PI, 0, 0]} material={M.body}><cylinderGeometry args={[r, r * 0.12, coneH, 32, 1, true]} /></mesh>
      )}
      {bottom === 'dish' && (
        <mesh position={[0, y0, 0]} scale={[1, coneH / r, 1]} rotation={[Math.PI, 0, 0]} material={M.body}><sphereGeometry args={[r, 32, 8, 0, Math.PI * 2, 0, HALF_PI]} /></mesh>
      )}
      {bottom === 'flat' && <mesh position={[0, y0, 0]} material={M.body}><cylinderGeometry args={[r, r, 0.04, 32]} /></mesh>}
      {/* Contents to the live level */}
      {seeThrough && (
        <group position={[0, y0, 0]}>
          <Level level={live.level!}>
            <mesh position={[0, H / 2, 0]} material={productMat(live.color)}><cylinderGeometry args={[r * 0.96, r * 0.96, H, 32]} /></mesh>
          </Level>
        </group>
      )}
      <mesh position={[0, y0 + H / 2, 0]} material={seeThrough ? M.shell : M.body}><cylinderGeometry args={[r, r, H, 36, 1, true]} /></mesh>
      {/* Stiffener rings (and the cooling jacket bands) keep a see-through shell reading as steel */}
      {(p.jacket ? [0.05, 0.2, 0.35, 0.5, 0.65, 1] : [0.01, 0.5, 1]).map(f => (
        <mesh key={f} position={[0, y0 + H * f, 0]} rotation={[HALF_PI, 0, 0]} material={M.steel}>
          <torusGeometry args={[r * 1.005, p.jacket && f < 0.9 ? 0.04 : 0.03, 6, 40]} />
        </mesh>
      ))}
      {seeThrough && [0, 1, 2, 3, 4, 5].map(i => {
        const a = (i / 6) * Math.PI * 2
        return <mesh key={i} position={[Math.cos(a) * r, y0 + H / 2, Math.sin(a) * r]} material={M.steel}><boxGeometry args={[0.035, H, 0.035]} /></mesh>
      })}
      {p.flange && <mesh position={[0, y0 + H * 0.78, 0]} material={M.steelDark}><cylinderGeometry args={[r * 1.1, r * 1.1, 0.14, 36]} /></mesh>}
      {/* Roof */}
      <mesh position={[0, y0 + H, 0]} scale={[1, topH / r, 1]} material={M.body}><sphereGeometry args={[r, 32, 8, 0, Math.PI * 2, 0, HALF_PI]} /></mesh>
      <mesh position={[r * 0.45, y0 + H + topH * 0.75, 0]} material={M.steel}><cylinderGeometry args={[r * 0.12, r * 0.12, 0.25, 14]} /></mesh>
      {p.agitator && (
        <group position={[0, y0 + H + topH * 0.8, 0]}>
          <mesh position={[0, 0.12, 0]} material={M.trim}><boxGeometry args={[r * 0.45, 0.24, r * 0.45]} /></mesh>
          <mesh position={[0, 0.24 + r * 0.25, 0]} material={stateMat(live.state)}><cylinderGeometry args={[r * 0.16, r * 0.16, r * 0.5, 18]} /></mesh>
          <Spin active={running} axis="y" speed={3}>
            <mesh position={[0, -(H + topH * 0.8) / 2, 0]} material={M.steel}><cylinderGeometry args={[0.03, 0.03, H + topH * 0.8, 6]} /></mesh>
            {[0.25, 0.65].map(f => [0, HALF_PI].map(a => (
              <mesh key={`${f}:${a}`} position={[0, -(topH * 0.8) - H * (1 - f), 0]} rotation={[0, a, 0.3]} material={M.steelDark}><boxGeometry args={[r * 1.3, 0.04, 0.14]} /></mesh>
            )))}
          </Spin>
        </group>
      )}
      {m.h > 3 && <Ladder x={r + 0.14} z={0} H={y0 + H} />}
      {live.state !== 'idle' && <Lamp live={live} at={[-r * 0.55, y0 + H + topH * 0.6, r * 0.3]} />}
    </Shadowed>
  )
}

/** Horizontal vessel along x on saddles: receivers, storage, boilers. */
export function HorizontalVesselModel({ m, live, c }: ModelProps) {
  const r = Math.min(m.d / 2, m.h / 2) * 0.92
  const L = Math.max(r * 2, m.w - r * 0.7)
  const cy = m.h - r
  const seeThrough = live.level != null
  const boiler = m.kind === 'boiler'
  return (
    <Shadowed>
      <Saddles L={L} r={r} y={cy - r * 0.6} />
      {seeThrough && (
        <group position={[0, cy - r, 0]}>
          <Level level={live.level!}>
            <mesh position={[0, r, 0]} rotation={[0, 0, HALF_PI]} material={productMat(live.color)}><cylinderGeometry args={[r * 0.95, r * 0.95, L, 28]} /></mesh>
          </Level>
        </group>
      )}
      <mesh position={[0, cy, 0]} rotation={[0, 0, HALF_PI]} material={seeThrough ? M.shell : M.body}><cylinderGeometry args={[r, r, L, 36, 1, true]} /></mesh>
      {[-1, 1].map(s => (
        <mesh key={s} position={[s * L / 2, cy, 0]} rotation={[0, 0, -s * HALF_PI]} scale={[1, 0.32, 1]} material={M.body}><sphereGeometry args={[r, 28, 8, 0, Math.PI * 2, 0, HALF_PI]} /></mesh>
      ))}
      {[-0.35, 0.35].map(f => (
        <mesh key={f} position={[L * f, cy + r, 0]} material={M.steel}><cylinderGeometry args={[r * 0.12, r * 0.12, 0.3, 12]} /></mesh>
      ))}
      {boiler && (
        <>
          {/* Burner at the front (-x), the stack at the back */}
          <mesh position={[-L / 2 - r * 0.45, cy, 0]} material={stateMat(live.state)}><boxGeometry args={[r * 0.6, r * 1.1, r * 1.1]} /></mesh>
          <mesh position={[L / 2 - r * 0.3, cy + r + m.h * 0.45, 0]} material={M.steelDark}><cylinderGeometry args={[r * 0.22, r * 0.25, m.h * 0.9, 18]} /></mesh>
        </>
      )}
      {(c.lamp !== false && live.state !== 'idle') && <Lamp live={live} at={[0, cy + r, r * 0.4]} />}
    </Shadowed>
  )
}

/** Tall column on a skirt, with platforms and a ladder. */
export function ColumnModel({ m, live, c }: ModelProps) {
  const r = (Math.min(m.w, m.d) / 2) * 0.8
  const skirt = Math.min(2, m.h * 0.12)
  const topH = r * 0.3
  const H = m.h - skirt - topH
  const every = typeof c.platformEvery === 'number' && c.platformEvery > 1 ? c.platformEvery : 4
  const levels = Math.max(1, Math.floor(H / every))
  return (
    <Shadowed>
      <mesh position={[0, skirt / 2, 0]} material={M.trim}><cylinderGeometry args={[r * 1.02, r * 1.08, skirt, 32]} /></mesh>
      <mesh position={[0, skirt + H / 2, 0]} material={M.body}><cylinderGeometry args={[r, r, H, 36]} /></mesh>
      <mesh position={[0, skirt + H, 0]} scale={[1, topH / r, 1]} material={M.body}><sphereGeometry args={[r, 32, 8, 0, Math.PI * 2, 0, HALF_PI]} /></mesh>
      {Array.from({ length: Math.max(2, Math.round(H / 1.5)) }).map((_, i, a) => (
        <mesh key={i} position={[0, skirt + (H * (i + 0.5)) / a.length, 0]} rotation={[HALF_PI, 0, 0]} material={M.steel}><torusGeometry args={[r * 1.003, 0.025, 6, 40]} /></mesh>
      ))}
      {Array.from({ length: levels }).map((_, i) => {
        const y = skirt + every * (i + 1) - 0.2
        return (
          <group key={i} position={[0, Math.min(y, skirt + H - 0.3), 0]}>
            <mesh rotation={[-HALF_PI, 0, 0]} material={M.grating}><ringGeometry args={[r, r + 0.8, 40, 1, -0.3, Math.PI * 1.2]} /></mesh>
            <mesh position={[0, 1, 0]} rotation={[HALF_PI, 0, 0]} material={M.rail}><torusGeometry args={[r + 0.78, 0.025, 6, 40, Math.PI * 1.2]} /></mesh>
          </group>
        )
      })}
      <Ladder x={r + 0.5} z={0} H={skirt + H} rotY={0} />
      {/* Vapour line from the top down the far side */}
      <mesh position={[-r - 0.3, skirt + H / 2 + topH, -r * 0.2]} material={M.steel}><cylinderGeometry args={[r * 0.14, r * 0.14, H, 14]} /></mesh>
      <mesh position={[-r * 0.5, skirt + H + topH * 0.9, -r * 0.2]} rotation={[0, 0, HALF_PI]} material={M.steel}><cylinderGeometry args={[r * 0.14, r * 0.14, r + 0.6, 14]} /></mesh>
      {live.state !== 'idle' && <Lamp live={live} at={[r * 0.4, skirt + H + topH * 0.7, r * 0.3]} />}
    </Shadowed>
  )
}

// ── Filtration and heat transfer ──

/** Instanced plates between two x positions; `spread` 0..1 opens the pack. */
function PlatePack({ n, x0, x1, closedLen, h, d, y, open, mat }: {
  n: number; x0: number; x1: number; closedLen: number; h: number; d: number; y: number; open: number; mat: THREE.Material
}) {
  const ref = useRef<THREE.InstancedMesh>(null)
  const cur = useRef(-1)
  const dummy = useMemo(() => new THREE.Object3D(), [])
  const t = closedLen / n
  useFrame((_, dt) => {
    const mesh = ref.current
    if (!mesh) return
    const next = cur.current < 0 ? open : cur.current + (open - cur.current) * Math.min(1, dt * 2)
    if (Math.abs(next - cur.current) < 1e-4) return
    cur.current = next
    const len = closedLen + (x1 - x0 - closedLen) * next
    for (let i = 0; i < n; i++) {
      dummy.position.set(x0 + t / 2 + (i * (len - t)) / Math.max(1, n - 1), y, 0)
      dummy.updateMatrix()
      mesh.setMatrixAt(i, dummy.matrix)
    }
    mesh.instanceMatrix.needsUpdate = true
  })
  return (
    <instancedMesh ref={ref} args={[undefined, undefined, n]} material={mat} castShadow receiveShadow>
      <boxGeometry args={[t * 0.82, h, d]} />
    </instancedMesh>
  )
}

/** Membrane / chamber filter press along x: fixed head, plate pack, moving head, hydraulics. */
export function FilterPressModel({ m, live, c }: ModelProps) {
  const L = m.w, D = m.d * 0.8, H = m.h
  const n = Math.max(8, Math.min(90, Math.round(typeof c.count === 'number' ? c.count : 40)))
  const head = L * 0.06
  const legH = H * 0.32
  const plateH = H * 0.55
  const py = legH + plateH / 2 + 0.05
  const x0 = -L / 2 + head, x1 = L / 2 - head * 2.6
  return (
    <Shadowed>
      {[-1, 1].map(s => [-1, 1].map(t => (
        <mesh key={`${s}${t}`} position={[s * (L / 2 - head * 0.5), legH / 2, t * D * 0.4]} material={M.trim}><boxGeometry args={[0.14, legH, 0.14]} /></mesh>
      )))}
      <mesh position={[-L / 2 + head / 2, py, 0]} material={M.body}><boxGeometry args={[head, plateH * 1.08, D * 1.02]} /></mesh>
      <mesh position={[L / 2 - head * 0.5, py, 0]} material={M.body}><boxGeometry args={[head, plateH * 1.08, D * 1.02]} /></mesh>
      {[-1, 1].map(t => (
        <mesh key={t} position={[0, py + plateH * 0.45, t * D * 0.56]} rotation={[0, 0, HALF_PI]} material={M.steel}><cylinderGeometry args={[0.06, 0.06, L, 10]} /></mesh>
      ))}
      <PlatePack n={n} x0={x0} x1={x1} closedLen={(x1 - x0) * 0.62} h={plateH} d={D} y={py} open={live.open} mat={M.bodyLight} />
      {/* Hydraulic cylinder and ram */}
      <mesh position={[L / 2 - head * 1.8, py, 0]} rotation={[0, 0, HALF_PI]} material={stateMat(live.state)}><cylinderGeometry args={[D * 0.14, D * 0.14, head * 1.6, 16]} /></mesh>
      {/* Filtrate tray */}
      <mesh position={[0, legH * 0.55, 0]} material={M.steelDark}><boxGeometry args={[L * 0.86, 0.06, D * 1.2]} /></mesh>
      <Lamp live={live} at={[-L / 2 + head / 2, py + plateH * 0.58, 0]} />
    </Shadowed>
  )
}

/** Shell-and-tube exchanger along x on saddles. */
export function ShellTubeModel({ m }: ModelProps) {
  const r = Math.min(m.d / 2, m.h / 2) * 0.75
  const L = m.w * 0.78
  const cy = m.h - r * 1.15
  return (
    <Shadowed>
      <Saddles L={L} r={r} y={cy - r * 0.5} />
      <mesh position={[0, cy, 0]} rotation={[0, 0, HALF_PI]} material={M.body}><cylinderGeometry args={[r, r, L, 28]} /></mesh>
      {[-1, 1].map(s => (
        <group key={s}>
          <mesh position={[s * (L / 2 + m.w * 0.05), cy, 0]} rotation={[0, 0, HALF_PI]} material={M.steelDark}><cylinderGeometry args={[r * 1.12, r * 1.12, m.w * 0.1, 28]} /></mesh>
          <mesh position={[s * L * 0.36, cy + r + 0.12, 0]} material={M.steel}><cylinderGeometry args={[r * 0.22, r * 0.22, 0.3, 12]} /></mesh>
        </group>
      ))}
      <mesh position={[-(L / 2 + m.w * 0.05), cy + r * 1.2, 0]} material={M.steel}><cylinderGeometry args={[r * 0.2, r * 0.2, r * 0.6, 12]} /></mesh>
    </Shadowed>
  )
}

/** Plate heat exchanger along x: frame plate, plate pack, pressure plate, carrying bars. */
export function PlateExchangerModel({ m, live, c }: ModelProps) {
  const L = m.w, D = Math.min(m.d, m.h * 0.6), H = m.h
  const n = Math.max(10, Math.min(80, Math.round(typeof c.count === 'number' ? c.count : 36)))
  const frame = L * 0.08
  return (
    <Shadowed>
      <mesh position={[-L / 2 + frame / 2, H / 2, 0]} material={M.body}><boxGeometry args={[frame, H, D * 1.1]} /></mesh>
      <mesh position={[L / 2 - 0.08, H * 0.48, 0]} material={M.trim}><boxGeometry args={[0.16, H * 0.96, 0.16]} /></mesh>
      <mesh position={[0, H * 0.97, 0]} material={M.steel}><boxGeometry args={[L, 0.08, 0.1]} /></mesh>
      <mesh position={[0, H * 0.06, 0]} material={M.steel}><boxGeometry args={[L, 0.06, 0.08]} /></mesh>
      <PlatePack n={n} x0={-L / 2 + frame} x1={L * 0.18} closedLen={L * 0.18 + L / 2 - frame} h={H * 0.8} d={D} y={H * 0.5} open={0} mat={M.steel} />
      <mesh position={[L * 0.22, H / 2, 0]} material={M.body}><boxGeometry args={[frame * 0.8, H * 0.92, D * 1.05]} /></mesh>
      {[[0.25, 1], [0.75, 1], [0.25, -1], [0.75, -1]].map(([f, s], i) => (
        <mesh key={i} position={[-L / 2 - 0.12, H * f, s * D * 0.3]} rotation={[0, 0, HALF_PI]} material={M.steel}><cylinderGeometry args={[0.07, 0.07, 0.24, 12]} /></mesh>
      ))}
      {live.state !== 'idle' && <Lamp live={live} at={[-L / 2 + frame / 2, H, 0]} />}
    </Shadowed>
  )
}

// ── Machines ──

/** End-suction centrifugal pump with its motor, along x. */
export function PumpModel({ m, live }: ModelProps) {
  const L = m.w, D = m.d
  const r = Math.min(D, m.h) * 0.3
  const y = 0.1 + r * 1.1
  return (
    <Shadowed>
      <mesh position={[0, 0.05, 0]} material={M.trim}><boxGeometry args={[L * 0.95, 0.1, D * 0.6]} /></mesh>
      <mesh position={[-L * 0.32, y, 0]} rotation={[HALF_PI, 0, 0]} material={M.body}><cylinderGeometry args={[r * 1.1, r * 1.1, r * 0.9, 24]} /></mesh>
      <mesh position={[-L * 0.32, y + r * 1.25, 0]} material={M.steel}><cylinderGeometry args={[r * 0.3, r * 0.3, r * 0.6, 12]} /></mesh>
      <mesh position={[-L * 0.47, y, 0]} rotation={[0, 0, HALF_PI]} material={M.steel}><cylinderGeometry args={[r * 0.36, r * 0.36, L * 0.1, 12]} /></mesh>
      <Coupling x={-L * 0.12} y={y} r={r * 0.3} live={live} />
      <Motor x={L * 0.2} y={y} r={r * 0.85} len={L * 0.42} live={live} />
    </Shadowed>
  )
}

/** Screw compressor package: skid, compressor block, motor, oil separator. */
export function CompressorModel({ m, live }: ModelProps) {
  const L = m.w, D = m.d, H = m.h
  const r = Math.min(D * 0.22, H * 0.25)
  const y = 0.25 + r
  return (
    <Shadowed>
      <mesh position={[0, 0.1, 0]} material={M.trim}><boxGeometry args={[L, 0.2, D]} /></mesh>
      <mesh position={[-L * 0.28, y, D * 0.15]} material={M.body}><boxGeometry args={[L * 0.3, r * 2, r * 2]} /></mesh>
      <Coupling x={-L * 0.08} y={y} r={r * 0.35} live={live} />
      <Motor x={L * 0.22} y={y} r={r} len={L * 0.42} live={live} />
      {/* Oil separator on short legs behind the block */}
      <mesh position={[-L * 0.05, H - r * 0.75, -D * 0.28]} rotation={[0, 0, HALF_PI]} material={M.body}><cylinderGeometry args={[r * 0.75, r * 0.75, L * 0.7, 24]} /></mesh>
      {[-0.3, 0.2].map(f => <mesh key={f} position={[L * f, (H - r * 0.75) / 2, -D * 0.28]} material={M.trim}><boxGeometry args={[0.1, H - r * 0.75, 0.1]} /></mesh>)}
      <mesh position={[L * 0.44, 0.2 + 0.6, D * 0.38]} material={M.bodyLight}><boxGeometry args={[L * 0.1, 1.2, D * 0.18]} /></mesh>
      <Lamp live={live} at={[L * 0.44, 1.4, D * 0.38]} />
    </Shadowed>
  )
}

/** Evaporative condenser or cooling tower: casing, louvres, fans that turn while running. */
export function CondenserModel({ m, live, c }: ModelProps) {
  const L = m.w, D = m.d, H = m.h
  const tower = m.kind === 'cooling_tower'
  const n = Math.max(1, Math.min(6, Math.round(typeof c.count === 'number' ? c.count : tower ? 1 : 2)))
  const casingH = H * (tower ? 0.78 : 0.85)
  const fanR = Math.min(L / n, D) * 0.38
  const stackH = tower ? H - casingH : 0.25
  return (
    <Shadowed>
      <mesh position={[0, 0.2, 0]} material={M.trim}><boxGeometry args={[L, 0.4, D]} /></mesh>
      <mesh position={[0, 0.4 + (casingH - 0.4) / 2, 0]} material={M.bodyLight}><boxGeometry args={[L, casingH - 0.4, D]} /></mesh>
      {Array.from({ length: 5 }).map((_, i) => (
        <mesh key={i} position={[0, 0.6 + i * 0.22, D / 2 + 0.02]} rotation={[0.5, 0, 0]} material={M.trim}><boxGeometry args={[L * 0.92, 0.04, 0.18]} /></mesh>
      ))}
      {Array.from({ length: n }).map((_, i) => {
        const x = -L / 2 + (L * (i + 0.5)) / n
        return (
          <group key={i} position={[x, casingH, 0]}>
            <mesh position={[0, stackH / 2, 0]} material={M.body}><cylinderGeometry args={[fanR * 1.08, fanR * 1.12, stackH, 28, 1, true]} /></mesh>
            <group position={[0, stackH * 0.7, 0]}>
              <Spin active={live.state === 'running'} axis="y" speed={7}>
                {[0, 1, 2, 3, 4].map(k => (
                  <mesh key={k} rotation={[0.25, (k * Math.PI * 2) / 5, 0]} position={[0, 0, 0]} material={M.dark}><boxGeometry args={[fanR * 1.9, 0.02, fanR * 0.22]} /></mesh>
                ))}
              </Spin>
              <mesh material={stateMat(live.state)}><cylinderGeometry args={[fanR * 0.15, fanR * 0.15, 0.16, 12]} /></mesh>
            </group>
          </group>
        )
      })}
      {!tower && <mesh position={[0, casingH - 0.3, -D / 2 - 0.15]} rotation={[0, 0, HALF_PI]} material={M.steel}><cylinderGeometry args={[0.12, 0.12, L * 0.9, 12]} /></mesh>}
      <Lamp live={live} at={[L / 2 - 0.2, casingH + stackH, D / 2 - 0.2]} />
    </Shadowed>
  )
}

/** Rotary filler: base, carousel with containers that turn while running, product bowl, guarding. */
export function FillerModel({ m, live }: ModelProps) {
  const R = Math.min(m.w, m.d) * 0.36
  const n = 18
  return (
    <Shadowed>
      <mesh position={[0, 0.45, 0]} material={M.bodyLight}><boxGeometry args={[m.w * 0.95, 0.9, m.d * 0.95]} /></mesh>
      <group position={[0, 0.9, 0]}>
        <Spin active={live.state === 'running'} axis="y" speed={1.6}>
          <mesh position={[0, 0.03, 0]} material={M.steel}><cylinderGeometry args={[R, R, 0.06, 36]} /></mesh>
          {Array.from({ length: n }).map((_, i) => {
            const a = (i / n) * Math.PI * 2
            return <mesh key={i} position={[Math.cos(a) * R * 0.86, 0.2, Math.sin(a) * R * 0.86]} material={productMat(live.color)}><cylinderGeometry args={[0.07, 0.07, 0.3, 10]} /></mesh>
          })}
        </Spin>
        <mesh position={[0, 0.75, 0]} material={M.steel}><cylinderGeometry args={[0.08, 0.08, 1.2, 10]} /></mesh>
        <mesh position={[0, 1.2, 0]} material={M.steel}><cylinderGeometry args={[R * 0.5, R * 0.42, 0.4, 28]} /></mesh>
      </group>
      <mesh position={[0, 0.9 + (m.h - 0.9) / 2, 0]} material={M.glass}><boxGeometry args={[m.w * 0.95, m.h - 0.9, m.d * 0.95]} /></mesh>
      <Lamp live={live} at={[m.w * 0.42, m.h, m.d * 0.42]} />
    </Shadowed>
  )
}

/** Electrical panel or skid cabinet. */
export function CabinetModel({ m, live }: ModelProps) {
  const doors = Math.max(1, Math.round(m.w / 0.8))
  return (
    <Shadowed>
      <mesh position={[0, m.h / 2, 0]} material={M.bodyLight}><boxGeometry args={[m.w, m.h, m.d]} /></mesh>
      {Array.from({ length: doors - 1 }).map((_, i) => (
        <mesh key={i} position={[-m.w / 2 + (m.w * (i + 1)) / doors, m.h / 2, m.d / 2 + 0.005]} material={M.trim}><boxGeometry args={[0.02, m.h * 0.94, 0.01]} /></mesh>
      ))}
      <mesh position={[0, 0.05, 0]} material={M.trim}><boxGeometry args={[m.w + 0.04, 0.1, m.d + 0.04]} /></mesh>
      {live.state !== 'idle' && <Lamp live={live} at={[m.w * 0.35, m.h, 0]} />}
    </Shadowed>
  )
}

export function BoxModel({ m, live }: ModelProps) {
  return (
    <Shadowed>
      <mesh position={[0, m.h / 2, 0]} material={M.body}><boxGeometry args={[m.w, m.h, m.d]} /></mesh>
      {live.state !== 'idle' && <Lamp live={live} at={[0, m.h, 0]} />}
    </Shadowed>
  )
}

export function EquipmentModel(p: ModelProps) {
  switch (p.m.kind) {
    case 'tank': case 'crystalliser': case 'silo': case 'leaf_filter': return <VesselModel {...p} />
    case 'vessel_h': case 'boiler': return <HorizontalVesselModel {...p} />
    case 'column': return <ColumnModel {...p} />
    case 'filter_press': return <FilterPressModel {...p} />
    case 'heat_exchanger': return <ShellTubeModel {...p} />
    case 'plate_exchanger': return <PlateExchangerModel {...p} />
    case 'pump': return <PumpModel {...p} />
    case 'compressor': return <CompressorModel {...p} />
    case 'condenser': case 'cooling_tower': return <CondenserModel {...p} />
    case 'filler': return <FillerModel {...p} />
    case 'cabinet': return <CabinetModel {...p} />
    default: return <BoxModel {...p} />
  }
}
