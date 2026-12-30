import { useState } from 'react'
import { useApplyProjectTemplate, useProjectTemplates } from '../queries/project_templates'
import type { ProjectTemplateApplied } from '../queries/project_templates'
import { useRole } from '../RoleContext'

/**
 * New project from an industry template: a whole simulated plant (devices,
 * tags, alarms, screens, recipes) applied as a merge import (docs/templates.md).
 */
export function IndustryTemplates() {
  const { isAdmin } = useRole()
  const templatesQ = useProjectTemplates()
  const applyM = useApplyProjectTemplate()
  const [result, setResult] = useState<{ id: string; dryRun: boolean; data: ProjectTemplateApplied } | null>(null)

  const run = (id: string, dryRun: boolean) => {
    setResult(null)
    applyM.mutate({ id, dryRun }, { onSuccess: (data) => setResult({ id, dryRun, data }) })
  }

  const card: React.CSSProperties = { background: 'var(--card)', border: '1px solid var(--border)', borderRadius: 10, padding: 20, marginBottom: 12 }
  const btn = (primary: boolean): React.CSSProperties => ({
    padding: '8px 18px', borderRadius: 6, border: primary ? 'none' : '1px solid var(--border)', cursor: 'pointer',
    fontSize: 13, fontWeight: 600, background: primary ? 'var(--cyan)' : 'var(--card)', color: primary ? 'var(--on-accent)' : 'var(--fg)',
  })

  if (templatesQ.isLoading) return <div style={{ color: 'var(--muted)', fontSize: 13 }}>Loading templates…</div>
  if (templatesQ.error) return <div style={{ color: 'var(--crit, #ef4444)', fontSize: 13 }}>{templatesQ.error.message}</div>
  const templates = templatesQ.data?.templates ?? []

  return (
    <div>
      <h2 style={{ fontSize: 18, fontWeight: 600, margin: '0 0 4px' }}>New project from an industry template</h2>
      <p style={{ color: 'var(--muted)', fontSize: 13, margin: '0 0 16px' }}>
        A complete plant: devices, tags with units and ranges, alarms, history, screens, popups and recipes.
        It runs on a simulated PLC, so you can try it before connecting anything. Applying adds to what is
        already here (merge) and publishes the template's screens.
      </p>
      {templates.map(t => (
        <div key={t.id} style={card} data-testid={`template-${t.id}`}>
          <div style={{ display: 'flex', justifyContent: 'space-between', gap: 12, alignItems: 'baseline' }}>
            <div style={{ fontSize: 16, fontWeight: 600 }}>{t.name}</div>
            <div style={{ fontSize: 12, color: 'var(--muted)' }}>{t.industry}</div>
          </div>
          <p style={{ fontSize: 13, margin: '8px 0' }}>{t.description}</p>
          <ul style={{ fontSize: 13, margin: '0 0 8px', paddingLeft: 18 }}>
            {t.highlights.map(h => <li key={h}>{h}</li>)}
          </ul>
          <div style={{ fontSize: 12, color: 'var(--muted)', marginBottom: 12 }}>
            {t.counts.tags} tags · {t.counts.alarms} alarm limits · {t.counts.screens} screens · {t.counts.popups} popups · {t.counts.recipes} recipes
          </div>
          {isAdmin ? (
            <div style={{ display: 'flex', gap: 8 }}>
              <button style={btn(false)} disabled={applyM.isPending} onClick={() => run(t.id, true)}>Preview changes</button>
              <button style={btn(true)} disabled={applyM.isPending} onClick={() => run(t.id, false)}>Create project</button>
            </div>
          ) : (
            <div style={{ fontSize: 12, color: 'var(--muted)' }}>An administrator can create a project from this template.</div>
          )}
          {applyM.isPending && applyM.variables?.id === t.id && (
            <div style={{ fontSize: 13, color: 'var(--muted)', marginTop: 10 }}>Working…</div>
          )}
          {applyM.error && applyM.variables?.id === t.id && (
            <div style={{ fontSize: 13, color: 'var(--crit, #ef4444)', marginTop: 10 }}>{applyM.error.message}</div>
          )}
          {result?.id === t.id && (
            <div style={{ marginTop: 12, fontSize: 13 }} data-testid="template-result">
              <div style={{ fontWeight: 600, marginBottom: 4 }}>
                {result.dryRun ? 'This would' : 'Done:'} create {result.data.plan.totals.create}, update {result.data.plan.totals.update}
                {result.dryRun ? '' : ` (${result.data.plan.published?.length ?? 0} screens published)`}
              </div>
              <div style={{ color: 'var(--muted)' }}>
                {Object.entries(result.data.plan.sections ?? {})
                  .filter(([, c]) => c.create + c.update > 0)
                  .map(([name, c]) => `${name}: +${c.create}${c.update ? ` ~${c.update}` : ''}`)
                  .join(' · ')}
              </div>
              {result.data.plan.warnings?.length > 0 && (
                <ul style={{ color: 'var(--muted)', margin: '6px 0 0', paddingLeft: 18 }}>
                  {result.data.plan.warnings.slice(0, 5).map(w => <li key={w}>{w}</li>)}
                </ul>
              )}
              {!result.dryRun && (
                <a href={`/?screen=${encodeURIComponent(t.start_screen)}&view=scada`} style={{ display: 'inline-block', marginTop: 8 }}>
                  Open the plant overview
                </a>
              )}
            </div>
          )}
        </div>
      ))}
    </div>
  )
}
