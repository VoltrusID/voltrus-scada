// An on/off tag (a pump running, a valve open) reads better as a state with a
// picture than as a line chart of ones and zeros. What it is comes from its name.

export type OnOffWords = 'running' | 'open' | 'tripped' | 'on'
export interface OnOffKind {
  /** Library symbol (scada2/hmi/symbols.tsx) that pictures it, or null for a plain lamp. */
  symbol: string | null
  words: OnOffWords
}

interface TagLike { name: string; unit: string; min_val: number; max_val: number; decimals: number; chart_type: string }

/** 0/1, whole numbers, no unit, on the default chart (a chart type someone picked is kept). */
export function isOnOffTag(s: TagLike): boolean {
  return s.min_val === 0 && s.max_val === 1 && s.decimals === 0 && !s.unit.trim() && (s.chart_type || 'sparkline') === 'sparkline'
}

// First match wins. English, Indonesian, German and Chinese, the languages of the UI.
const KINDS: [RegExp, OnOffKind][] = [
  // A fault bit of a pump says nothing about the pump running.
  [/\b(trip(ped)?|fault|alarm|fail(ure|ed)?|gangguan|störung)\b|故障|报警/i, { symbol: null, words: 'tripped' }],
  [/\b(dosing|dosierpumpe|dosis)\b|加药/i, { symbol: 'dosing_pump', words: 'running' }],
  [/\b(blower|fan|kipas|gebläse|ventilator)\b|风机/i, { symbol: 'fan', words: 'running' }],
  [/\b(compressor|kompresor|kompressor)\b|压缩机/i, { symbol: 'compressor', words: 'running' }],
  [/\b(conveyor|konveyor|förderband)\b|输送/i, { symbol: 'conveyor', words: 'running' }],
  [/\b(valve|katup|ventil)\b|阀/i, { symbol: 'valve', words: 'open' }],
  [/(\b(pump|pompa)|pumpe)\b|泵/i, { symbol: 'pump', words: 'running' }],
  [/\b(motor|mixer|agitator|drive|rake|pengaduk|rührwerk|antrieb)\b|电机|搅拌/i, { symbol: 'motor', words: 'running' }],
]

export function onOffKind(name: string): OnOffKind {
  return KINDS.find(([re]) => re.test(name))?.[1] ?? { symbol: null, words: 'on' }
}
