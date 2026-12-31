import type { TagScale } from '../../tagScale'

const LEVEL = { warn: 'var(--warn)', crit: 'var(--crit)' }

/** A straight scale: the value as a filled bar, and a thin line beside it where the tag is out of limits. */
export function ScaleBar({ scale: s, vertical = false, inverted = false, thick = 12 }: {
  scale: TagScale; vertical?: boolean; inverted?: boolean; thick?: number
}) {
  // Along the scale: from the left, or from the bottom when upright.
  const along = (from: number, to: number): React.CSSProperties => {
    const start = `${(inverted ? 1 - to : from) * 100}%`, size = `${(to - from) * 100}%`
    return vertical ? { bottom: start, height: size } : { left: start, width: size }
  }
  const across = (at: number, size: number): React.CSSProperties => (vertical ? { left: at, width: size } : { top: at, height: size })
  return (
    <div style={{ position: 'relative', flexShrink: 0, ...(vertical ? { width: thick + 6, height: '100%' } : { height: thick + 6, width: '100%' }) }}>
      <div style={{ position: 'absolute', overflow: 'hidden', borderRadius: thick / 2, background: 'var(--surface)', ...(vertical ? { top: 0, bottom: 0 } : { left: 0, right: 0 }), ...across(0, thick) }}>
        {s.hasValue && <div style={{ position: 'absolute', borderRadius: thick / 2, background: s.color, transition: 'width .3s ease, height .3s ease', ...across(0, thick), ...along(0, s.pct) }} />}
      </div>
      {s.bands.map(b => <div key={`${b.level}${b.from}`} style={{ position: 'absolute', borderRadius: 1.5, background: LEVEL[b.level], ...across(thick + 3, 3), ...along(b.from, b.to) }} />)}
    </div>
  )
}
