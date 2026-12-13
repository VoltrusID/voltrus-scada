import * as THREE from 'three'
import type { ModelState } from '../scada2/scene3d'

// Materials of the 3D screens, in the ISA-101 light look: grey equipment,
// colour only for state, alarms, product and flow. Module-level, so every
// model shares one material per finish.

const std = (color: string, metalness: number, roughness: number, extra: Partial<THREE.MeshStandardMaterialParameters> = {}) =>
  new THREE.MeshStandardMaterial({ color, metalness, roughness, ...extra })

export const M = {
  body: std('#c9ced4', 0.15, 0.55),        // painted vessels and casings
  bodyLight: std('#dde1e5', 0.1, 0.6),
  steel: std('#aeb5bd', 0.7, 0.35),        // stainless, pipework
  steelDark: std('#6b737c', 0.6, 0.45),
  trim: std('#5b636e', 0.3, 0.55),         // frames, saddles, legs
  motorStopped: std('#8a929c', 0.35, 0.45),
  rail: std('#b8a35a', 0.2, 0.55),         // handrails and ladders, muted safety yellow
  grating: std('#9aa1a9', 0.4, 0.6),
  concrete: std('#d3d6da', 0, 0.95),
  floor: std('#e3e6e9', 0, 1),
  pad: std('#d6d9dd', 0, 0.95),
  dark: std('#3a4048', 0.2, 0.6),
  glass: new THREE.MeshPhysicalMaterial({ color: '#cfe0ee', metalness: 0, roughness: 0.1, transparent: true, opacity: 0.25, depthWrite: false }),
  // Vessel shells with a level are see-through so the contents read from any side.
  shell: new THREE.MeshPhysicalMaterial({
    color: '#d7dce1', metalness: 0.15, roughness: 0.25, transparent: true, opacity: 0.34, depthWrite: false, side: THREE.DoubleSide,
  }),
}

/** State colours on the light background (darker than the dark theme's). */
export const STATE = {
  running: '#2e9f5c', stopped: '#8a929c', fault: '#d32f2f', idle: '#8a929c', stale: '#a64ac0', warn: '#e0a526',
} as const

export const stateColor = (s: ModelState) => STATE[s] ?? STATE.idle

const cache = new Map<string, THREE.Material>()

/** Painted motor or lamp in a state colour (cached). */
export function stateMat(s: ModelState, lampish = false): THREE.MeshStandardMaterial {
  const color = stateColor(s)
  const k = `state:${color}:${lampish}`
  let m = cache.get(k) as THREE.MeshStandardMaterial | undefined
  if (!m) {
    m = lampish
      ? new THREE.MeshStandardMaterial({ color, emissive: new THREE.Color(color), emissiveIntensity: s === 'running' || s === 'fault' ? 0.9 : 0.1, roughness: 0.4 })
      : new THREE.MeshStandardMaterial({ color: s === 'stopped' || s === 'idle' ? '#8a929c' : color, metalness: 0.3, roughness: 0.45 })
    cache.set(k, m)
  }
  return m
}

/** Product (liquid, crystals, cake) in a colour (cached). */
export function productMat(color: string): THREE.MeshStandardMaterial {
  const k = `product:${color}`
  let m = cache.get(k) as THREE.MeshStandardMaterial | undefined
  if (!m) {
    m = new THREE.MeshStandardMaterial({ color, metalness: 0, roughness: 0.3, transparent: true, opacity: 0.92 })
    cache.set(k, m)
  }
  return m
}

/** Dash texture for flowing pipes; each pipe clones it for its own repeat and offset. */
let flowTex: THREE.CanvasTexture | null = null
export function flowTexture(): THREE.CanvasTexture {
  if (flowTex) return flowTex
  const c = document.createElement('canvas')
  c.width = 64
  c.height = 4
  const g = c.getContext('2d')!
  const grad = g.createLinearGradient(0, 0, 64, 0)
  grad.addColorStop(0, '#000')
  grad.addColorStop(0.45, '#fff')
  grad.addColorStop(0.7, '#fff')
  grad.addColorStop(1, '#000')
  g.fillStyle = grad
  g.fillRect(0, 0, 64, 4)
  flowTex = new THREE.CanvasTexture(c)
  flowTex.wrapS = THREE.RepeatWrapping
  flowTex.wrapT = THREE.RepeatWrapping
  return flowTex
}
