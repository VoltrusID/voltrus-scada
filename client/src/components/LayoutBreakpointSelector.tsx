interface Props {
  layoutBreakpoint: string | null
  onChange: (bp: string | null) => void
}

export function LayoutBreakpointSelector({ layoutBreakpoint, onChange }: Props) {
  return (
    <div style={{ display: 'flex', alignItems: 'center', gap: 8, paddingTop: 16 }}>
      <span style={{ fontSize: 13, color: 'var(--text-dim)', fontWeight: 500 }}>Edit layout:</span>
      {(['lg', 'md', 'sm', 'xs'] as const).map((bp) => {
        const labels: Record<string, string> = { lg: 'Desktop (24col)', md: 'Tablet (12col)', sm: 'Mobile (4col)', xs: 'Small (2col)' }
        return (
          <button key={bp} onClick={() => onChange(layoutBreakpoint === bp ? null : bp)} className={`vt-btn sm${layoutBreakpoint === bp ? ' on' : ''}`} aria-pressed={layoutBreakpoint === bp}>{labels[bp]}</button>
        )
      })}
      {layoutBreakpoint && <span style={{ fontSize: 12.5, color: 'var(--cyan)', marginLeft: 4 }}>Editing {layoutBreakpoint.toUpperCase()} layout — drag/resize to customize</span>}
    </div>
  )
}
