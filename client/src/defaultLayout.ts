import type { LayoutItem, ScreenLayouts, SensorConfig } from './types.ts'
import { isOnOffTag } from './tagKind.ts'

const COLS = { lg: 24, md: 12, sm: 4, xs: 2 } as const
/** Width of a chart card and of an on/off tile. */
const SIZE = { lg: [6, 3], md: [6, 3], sm: [4, 2], xs: [2, 1] } as const
const ROWS = { lg: 4, md: 4, sm: 4, xs: 3 } as const

/**
 * Where the cards go on a screen nobody has arranged: in the order of the
 * tags, on/off tiles half as wide as charts. The last tile of an odd run takes
 * a whole card's width, so what follows still lines up.
 */
export function defaultLayout(sensors: readonly SensorConfig[], bp: keyof typeof COLS): LayoutItem[] {
  const [card, tile] = SIZE[bp]
  let x = 0, y = 0, run = 0
  return sensors.map((s, i) => {
    const small = isOnOffTag(s)
    const next = sensors[i + 1]
    const alone = small && run % 2 === 0 && !(next && isOnOffTag(next))
    run = small ? run + 1 : 0
    const w = small && !alone ? tile : card
    if (x + w > COLS[bp]) { x = 0; y += ROWS[bp] }
    const item = { i: String(s.id), x, y, w, h: ROWS[bp] }
    x += w
    return item
  })
}

export function defaultLayouts(sensors: readonly SensorConfig[]): ScreenLayouts {
  return { lg: defaultLayout(sensors, 'lg'), md: defaultLayout(sensors, 'md'), sm: defaultLayout(sensors, 'sm'), xs: defaultLayout(sensors, 'xs') }
}
