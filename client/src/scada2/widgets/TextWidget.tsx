import React from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'
import { BLINK_PERIOD_MS, DEFAULT_TEXT, displayText, isNone } from '../parts'

/** Styled text: family, size, weight, italic, alignment in both directions, colour, background. */
const TextWidget: React.FC<WidgetProps> = ({ instance }) => {
  const c = instance.config ?? {}
  const align: 'left' | 'center' | 'right' = c.align === 'center' || c.align === 'right' ? c.align : 'left'
  const valign = c.valign === 'top' ? 'flex-start' : c.valign === 'bottom' ? 'flex-end' : 'center'
  const blinkColour = c.blink === true && c.blinkColor ? c.blinkColor : null
  const weight = c.fontWeight === 'bold' ? 700 : c.fontWeight === 'normal' || c.fontWeight == null ? 400 : Number(c.fontWeight) || 400
  return (
    <div data-testid="part-text" style={{
      width: '100%', height: '100%', display: 'flex', alignItems: valign, boxSizing: 'border-box', overflow: 'hidden',
      justifyContent: align === 'left' ? 'flex-start' : align === 'right' ? 'flex-end' : 'center',
      background: isNone(c.background ?? 'none') ? undefined : c.background,
    }}>
      <span className={blinkColour ? 'vt-blink-color' : undefined} style={{
        fontFamily: c.fontFamily ? `${/[\s,]/.test(c.fontFamily) && !/["']/.test(c.fontFamily) ? `"${c.fontFamily}"` : c.fontFamily}, var(--font-sans, sans-serif)` : undefined,
        fontSize: typeof c.fontSize === 'number' && c.fontSize > 0 ? c.fontSize : 16,
        fontWeight: weight,
        fontStyle: c.italic ? 'italic' : undefined,
        textDecoration: c.underline ? 'underline' : undefined,
        color: c.color || DEFAULT_TEXT,
        textAlign: align,
        whiteSpace: c.wrap ? 'pre-wrap' : 'pre',
        overflowWrap: c.wrap ? 'anywhere' : undefined,
        lineHeight: 1.2,
        width: c.wrap ? '100%' : undefined,
        userSelect: 'none',
        ...(blinkColour ? { ['--vt-blink-color' as any]: blinkColour, animationDuration: `${BLINK_PERIOD_MS[c.blinkSpeed as keyof typeof BLINK_PERIOD_MS] ?? 1000}ms` } : {}),
      }}>{displayText(c)}</span>
    </div>
  )
}

registerWidget({ manifest: WIDGET_MANIFESTS.text, component: TextWidget })

export default TextWidget
