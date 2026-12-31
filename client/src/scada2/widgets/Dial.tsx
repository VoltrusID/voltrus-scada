import { dialArcPath, polarToCartesian } from '../../gaugeMath'
import { niceTicks, scaleFigure, type TagScale } from '../../tagScale'

const LEVEL = { warn: 'var(--warn)', crit: 'var(--crit)' }

/**
 * A round gauge: a quiet track, the value as an arc in its state colour, and
 * outside it a thin line where the tag is out of limits. The figure stands
 * free in the middle, so nothing crosses it.
 */
export function Dial({ scale: s, cx, cy, r, width, start, sweep, ticks }: {
  scale: TagScale; cx: number; cy: number; r: number; width: number
  /** Degrees, counter-clockwise from 3 o'clock; the scale runs clockwise for `sweep` degrees. */
  start: number; sweep: number; ticks: boolean
}) {
  const at = (p: number) => start - sweep * p
  const arc = (from: number, to: number, radius = r) => dialArcPath(cx, cy, radius, at(from), at(to))
  const rim = r + width / 2 + 4.5
  const end = polarToCartesian(cx, cy, r, at(s.pct))
  return (
    <>
      <path d={arc(0, 1)} fill="none" stroke="var(--surface)" strokeWidth={width} strokeLinecap="round" />
      {s.hasValue && s.pct > 0.002 && <path d={arc(0, s.pct)} fill="none" stroke={s.color} strokeWidth={width} strokeLinecap="round" />}
      {s.hasValue && <circle cx={end.x} cy={end.y} r={Math.max(2, width / 2 - 3)} fill="var(--card)" />}
      {s.bands.map(b => <path key={`${b.level}${b.from}`} d={arc(b.from, b.to, rim)} fill="none" stroke={LEVEL[b.level]} strokeWidth={3} />)}
      {ticks && niceTicks(s.min, s.max).map(t => {
        const a = polarToCartesian(cx, cy, r - width / 2 - 4, at(t.at)), b = polarToCartesian(cx, cy, r - width / 2 - 8, at(t.at))
        return <line key={t.at} x1={a.x} y1={a.y} x2={b.x} y2={b.y} stroke="var(--text-muted)" strokeWidth={1.2} strokeLinecap="round" opacity={0.7} />
      })}
    </>
  )
}

/** The figure, sized to the room between the arcs. */
export function DialFigure({ text, x, y, size, room }: { text: string; x: number; y: number; size: number; room: number }) {
  const fits = Math.min(size, room / (Math.max(1, text.length) * 0.58))
  return <text x={x} y={y} textAnchor="middle" fontSize={fits} fontWeight={700} letterSpacing={-fits * 0.035} fill="var(--fg)">{text}</text>
}

export function ScaleEnds({ scale: s, x1, x2, y }: { scale: TagScale; x1: number; x2: number; y: number }) {
  return (
    <g fontSize={11} fill="var(--text-muted)" textAnchor="middle">
      <text x={x1} y={y}>{scaleFigure(s.min)}</text>
      <text x={x2} y={y}>{scaleFigure(s.max)}</text>
    </g>
  )
}
