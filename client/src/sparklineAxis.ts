/**
 * Y axis of a card's sparkline: the data with 2 units of headroom on each
 * side, at least 4 units tall. On a tag whose whole range is narrow (a 0–1
 * power factor) those fixed units made a flat 0.97 read on a -1.1..2.9 axis,
 * so the headroom shrinks with the tag's range below 40 units.
 */
export function sparklineAxis(
  rawMin: number, rawMax: number, rangeMin?: number, rangeMax?: number,
): { yMin: number; yMax: number; decimals: number } {
  const range = rangeMin !== undefined && rangeMax !== undefined && Number.isFinite(rangeMin) && Number.isFinite(rangeMax)
    ? rangeMax - rangeMin : NaN
  const k = range > 0 ? Math.min(1, range / 40) : 1
  let yMin = rawMin - 2 * k, yMax = rawMax + 2 * k
  if (yMax - yMin < 4 * k) { yMin -= k; yMax += k }
  return { yMin, yMax, decimals: axisDecimals((yMax - yMin) / 4) }
}

/** Decimals that tell apart axis labels `step` apart: 1 down to a step of 0.1, at most 4. */
export function axisDecimals(step: number): number {
  if (!(step > 0) || step >= 0.1) return 1
  return Math.min(4, Math.ceil(-Math.log10(step) - 1e-9))
}
