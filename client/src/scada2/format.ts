// Value display formats: a printf-style subset, used by the text part's
// `format` property and the `format()` expression function.
//
//   "%.1f m³/h"   12.345  -> "12.3 m³/h"
//   "%05d"        42      -> "00042"
//   "%x"          255     -> "ff"
//   "%s"          "Run"   -> "Run"
//   "%.0f %%"     99.6    -> "100 %"
//
// Conversions: d i (integer, rounded), f F (fixed), e E (exponent), g G
// (shortest), x X (hex), o (octal), b (binary), s (as text). Flags: - (left),
// + (sign), space, 0 (zero pad), # (0x / 0o / 0b prefix). Width and precision
// up to 32. A value that is not a number gives "" for numeric conversions.
// Any other `%` sequence is copied as it is.

export type Formattable = number | string | boolean | null | undefined

const SPEC = /%([-+ 0#]*)(\d{1,2})?(?:\.(\d{1,2}))?([diFfEeGgXxobs%])/g

function pad(s: string, width: number, left: boolean, zero: boolean): string {
  if (s.length >= width) return s
  if (left) return s + ' '.repeat(width - s.length)
  if (zero) {
    const sign = /^[-+ ]/.test(s) ? s[0] : ''
    const prefix = /^[-+ ]?0[xob]/i.test(s) ? s.slice(sign.length, sign.length + 2) : ''
    const body = s.slice(sign.length + prefix.length)
    return sign + prefix + '0'.repeat(width - s.length) + body
  }
  return ' '.repeat(width - s.length) + s
}

function toNumber(v: Formattable): number | null {
  if (typeof v === 'number') return Number.isFinite(v) ? v : null
  if (typeof v === 'boolean') return v ? 1 : 0
  if (typeof v === 'string' && v.trim() !== '' && Number.isFinite(Number(v))) return Number(v)
  return null
}

function one(flags: string, width: number, prec: number | undefined, conv: string, v: Formattable): string {
  if (conv === 's') {
    let s = v == null ? '' : typeof v === 'number' ? String(Math.round(v * 1e6) / 1e6) : String(v)
    if (prec != null) s = s.slice(0, prec)
    return pad(s, width, flags.includes('-'), false)
  }
  const n = toNumber(v)
  if (n == null) return ''
  const plus = flags.includes('+') ? '+' : flags.includes(' ') ? ' ' : ''
  const sign = (body: string, neg: boolean) => (neg ? '-' : plus) + body
  let out: string
  switch (conv) {
    case 'd': case 'i': {
      // Halves round away from zero (-2.5 -> -3), as toFixed does for the other conversions.
      const r = Math.sign(n) * Math.round(Math.abs(n))
      out = sign(String(Math.abs(r)), r < 0)
      break
    }
    case 'f': case 'F':
      out = sign(Math.abs(n).toFixed(prec ?? 6), n < 0 && Number(Math.abs(n).toFixed(prec ?? 6)) !== 0)
      break
    case 'e': case 'E': {
      const s = Math.abs(n).toExponential(prec ?? 6).replace(/e([+-])(\d)$/, 'e$10$2')
      out = sign(conv === 'E' ? s.toUpperCase() : s, n < 0)
      break
    }
    case 'g': case 'G': {
      const p = prec === 0 ? 1 : prec ?? 6
      const s = String(Number(Math.abs(n).toPrecision(p)))
      out = sign(conv === 'G' ? s.toUpperCase() : s, n < 0)
      break
    }
    default: {
      // x X o b: the integer part, negatives as two's complement over 32 bits.
      const r = Math.trunc(n)
      const u = r < 0 ? (r >>> 0) : r
      const base = conv === 'o' ? 8 : conv === 'b' ? 2 : 16
      let s = u.toString(base)
      if (conv === 'X') s = s.toUpperCase()
      if (flags.includes('#') && u !== 0) s = (conv === 'o' ? '0o' : conv === 'b' ? '0b' : conv === 'X' ? '0X' : '0x') + s
      out = s
    }
  }
  return pad(out, width, flags.includes('-'), flags.includes('0') && !flags.includes('-'))
}

/** `fmt` with its first conversion filled from `v` (later ones get the same value). */
export function formatValue(fmt: string, v: Formattable): string {
  if (typeof fmt !== 'string') return ''
  if (fmt.length > 256) fmt = fmt.slice(0, 256)
  return fmt.replace(SPEC, (_m, flags: string, w: string | undefined, p: string | undefined, conv: string) => {
    if (conv === '%') return '%'
    return one(flags, w ? Math.min(32, Number(w)) : 0, p != null ? Math.min(32, Number(p)) : undefined, conv, v)
  })
}

/** Whether a format string has at least one conversion (not counting `%%`). */
export const hasConversion = (fmt: string) => [...fmt.matchAll(SPEC)].some(m => m[4] !== '%')
