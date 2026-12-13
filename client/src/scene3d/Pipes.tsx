import { memo, useEffect, useMemo, useRef } from 'react'
import { useFrame } from '@react-three/fiber'
import * as THREE from 'three'
import type { ScenePipe, Vec3 } from '../scada2/scene3d'
import { M, flowTexture } from './materials'

/** A polyline with its corners rounded (bend radius limited by the legs). */
export function pipePath(points: Vec3[], bend: number): THREE.CurvePath<THREE.Vector3> {
  const pts = points.map(p => new THREE.Vector3(...p))
  const path = new THREE.CurvePath<THREE.Vector3>()
  if (pts.length < 2) return path
  let from = pts[0]
  for (let i = 1; i < pts.length - 1; i++) {
    const a = pts[i - 1], b = pts[i], c = pts[i + 1]
    const r = Math.min(bend, a.distanceTo(b) / 2, b.distanceTo(c) / 2)
    const p1 = b.clone().add(a.clone().sub(b).normalize().multiplyScalar(r))
    const p2 = b.clone().add(c.clone().sub(b).normalize().multiplyScalar(r))
    if (from.distanceTo(p1) > 1e-4) path.add(new THREE.LineCurve3(from, p1))
    path.add(new THREE.QuadraticBezierCurve3(p1, b, p2))
    from = p2
  }
  const last = pts[pts.length - 1]
  if (from.distanceTo(last) > 1e-4) path.add(new THREE.LineCurve3(from, last))
  return path
}

/** One pipe run: steel tube, and a dashed band in the fluid colour that moves while it flows. */
export const Pipe3D = memo(function Pipe3D({ pipe, flowing, color, speed = 1 }: { pipe: ScenePipe; flowing: boolean; color?: string; speed?: number }) {
  const r = pipe.size / 2
  const { tube, sleeve, length } = useMemo(() => {
    const path = pipePath(pipe.points, Math.max(r * 3, 0.25))
    const length = path.getLength()
    const segs = Math.max(8, Math.min(400, Math.round(length * 6)))
    return {
      tube: new THREE.TubeGeometry(path, segs, r, 10, false),
      sleeve: new THREE.TubeGeometry(path, segs, r * 1.18, 10, false),
      length,
    }
  }, [pipe.points, r])
  useEffect(() => () => { tube.dispose(); sleeve.dispose() }, [tube, sleeve])
  const mat = useMemo(() => {
    const t = flowTexture().clone()
    t.needsUpdate = true
    t.repeat.set(Math.max(1, length / 0.9), 1)
    return new THREE.MeshBasicMaterial({ color: pipe.color, alphaMap: t, transparent: true, depthWrite: false })
  }, [pipe.color, length])
  useEffect(() => { mat.color.set(color ?? pipe.color) }, [mat, color, pipe.color])
  useEffect(() => () => { mat.alphaMap?.dispose(); mat.dispose() }, [mat])
  const sleeveRef = useRef<THREE.Mesh>(null)
  useFrame((_, dt) => {
    if (!flowing || !mat.alphaMap) return
    mat.alphaMap.offset.x -= Math.min(dt, 0.1) * 0.9 * speed
  })
  return (
    <group>
      <mesh geometry={tube} material={M.steel} castShadow receiveShadow />
      <mesh ref={sleeveRef} geometry={sleeve} material={mat} visible={flowing} renderOrder={2} />
    </group>
  )
})
