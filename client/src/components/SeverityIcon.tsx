/** Severity by shape as well as colour: a diamond is critical, a triangle is a warning. Muted once acknowledged. */
export function SeverityIcon({ severity, muted = false, size = 22, blink = false }: { severity: string; muted?: boolean; size?: number; blink?: boolean }) {
  const critical = severity === 'critical'
  const color = muted ? 'var(--text-muted)' : critical ? 'var(--crit)' : 'var(--warn)'
  return (
    <svg className={blink ? 'hmi-blink' : undefined} width={size} height={size} viewBox="0 0 24 24" fill={critical && !muted ? color : 'none'} stroke={color} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" style={{ flexShrink: 0 }} aria-hidden>
      {critical
        ? <><path d="M12 2.5 21.5 12 12 21.5 2.5 12Z" /><path d="M12 8v4.5M12 16h.01" stroke={muted ? color : 'var(--card)'} /></>
        : <><path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3" /><path d="M12 9v4M12 17h.01" /></>}
    </svg>
  )
}
