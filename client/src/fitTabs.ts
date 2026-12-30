/** Room the "N more" button needs, px. */
export const MORE_WIDTH = 104

/**
 * Which tabs fit in `room` px, by index, given every tab's width. Tabs keep
 * their order and the active one always stays: when it would not fit, the last
 * ones before it make way. Before anything is measured, all are shown.
 */
export function fitTabs(widths: readonly number[], active: number, room: number, count: number): Set<number> {
  const all = new Set(Array.from({ length: count }, (_, i) => i))
  const total = widths.reduce((a, b) => a + b, 0)
  if (widths.length !== count || total === 0 || total <= room) return all
  const left = room - MORE_WIDTH - (active >= 0 ? widths[active] : 0)
  const shown = new Set<number>(active >= 0 ? [active] : [])
  let used = 0
  for (let i = 0; i < count; i++) {
    if (i === active) continue
    if (used + widths[i] > left) break
    used += widths[i]
    shown.add(i)
  }
  return shown
}
