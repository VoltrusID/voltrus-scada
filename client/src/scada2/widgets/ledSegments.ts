/** One seven-segment line, in the digit's own SVG units. */
export interface LedLine { x1: number; y1: number; x2: number; y2: number }

export const LED_DIGIT_W = 22
export const LED_DIGIT_H = 38

/**
 * The seven segments of a digit whose left edge is `ox`, in the order of
 * LED_SEGMENTS: top, upper left, upper right, middle, lower left, lower right, bottom.
 */
export function ledSegmentLines(ox: number): LedLine[] {
  const dw = LED_DIGIT_W
  const dh = LED_DIGIT_H
  const left = ox - 1, right = ox + dw + 1, mid = dh / 2
  return [
    { x1: ox + 3, y1: 1, x2: ox + dw - 3, y2: 1 },
    { x1: left, y1: 3, x2: left, y2: mid - 1 },
    { x1: right, y1: 3, x2: right, y2: mid - 1 },
    { x1: ox + 3, y1: mid, x2: ox + dw - 3, y2: mid },
    { x1: left, y1: mid + 1, x2: left, y2: dh - 3 },
    { x1: right, y1: mid + 1, x2: right, y2: dh - 3 },
    { x1: ox + 3, y1: dh - 1, x2: ox + dw - 3, y2: dh - 1 },
  ]
}

/** Lit segments per character, in the order of ledSegmentLines. */
export const LED_SEGMENTS: Record<string, string> = {
  '0': '1110111', '1': '0010010', '2': '1011101', '3': '1011011', '4': '0111010',
  '5': '1101011', '6': '1101111', '7': '1010010', '8': '1111111', '9': '1111011', '-': '0001000',
}

/** Left edge of every character and the width of them all; a decimal point is narrow. */
export function ledLayout(text: string): { at: number[]; width: number } {
  let x = 0
  const at = [...text].map(c => { const here = x; x += c === '.' ? 9 : LED_DIGIT_W + 9; return here })
  return { at, width: x }
}
