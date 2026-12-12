import { useState } from 'react'
import { useInTouchPreview, useApplyProjectYaml } from './queries/import_intouch'
import type { InTouchDeviceAddress, InTouchImportOptions, InTouchPreview, ProjectImportPlan } from './queries/import_intouch'
import { inputStyle, btnStyle } from './styles'

type Step = 'upload' | 'preview' | 'done'

const cardStyle: React.CSSProperties = {
  background: 'var(--card)',
  border: '1px solid var(--border)',
  borderRadius: 10,
  padding: 20,
}
const thStyle: React.CSSProperties = {
  textAlign: 'left', padding: '6px 10px', fontSize: 11, color: 'var(--muted)',
  textTransform: 'uppercase', letterSpacing: '.05em', fontWeight: 600,
  borderBottom: '1px solid var(--border)',
}
const tdStyle: React.CSSProperties = { padding: '6px 10px', fontSize: 13, borderBottom: '1px solid var(--border)' }
const labelStyle: React.CSSProperties = { fontSize: 12, color: 'var(--muted)', display: 'flex', flexDirection: 'column', gap: 4 }
const sectionTitle: React.CSSProperties = { fontSize: 12, fontWeight: 600, color: 'var(--muted)', textTransform: 'uppercase', marginBottom: 8 }

function download(name: string, text: string, type: string) {
  const url = URL.createObjectURL(new Blob([text], { type }))
  const a = document.createElement('a')
  a.href = url
  a.download = name
  a.click()
  URL.revokeObjectURL(url)
}

function Stat({ label, value, color }: { label: string; value: number; color?: string }) {
  return (
    <div style={{ ...cardStyle, flex: 1, minWidth: 120, textAlign: 'center', padding: 14 }}>
      <div style={{ fontSize: 24, fontWeight: 700, color: color ?? 'var(--fg)' }}>{value}</div>
      <div style={{ fontSize: 11, color: 'var(--muted)', textTransform: 'uppercase', letterSpacing: '.05em', marginTop: 4 }}>{label}</div>
    </div>
  )
}

const numberOrNull = (v: string): number | null => (v.trim() === '' ? null : Number(v))

/**
 * Import an InTouch tag database: upload the DBDump CSV (and dde.cfg), review
 * the migration report and the dry-run plan, give the device addresses, then
 * import the generated project (docs/import-intouch.md).
 */
export function InTouchImportWizard({ onClose }: { onClose: () => void }) {
  const [step, setStep] = useState<Step>('upload')
  const [dbdump, setDbdump] = useState<File | null>(null)
  const [ddeCfg, setDdeCfg] = useState<File | null>(null)
  const [options, setOptions] = useState<InTouchImportOptions>({
    critical_max_priority: 100,
    keep_write_access: false,
    include_memory_tags: true,
    devices: {},
  })
  const [preview, setPreview] = useState<InTouchPreview | null>(null)
  const [applied, setApplied] = useState<ProjectImportPlan | null>(null)
  const previewMut = useInTouchPreview()
  const applyMut = useApplyProjectYaml()

  const runPreview = (opts = options) => {
    if (!dbdump) return
    previewMut.mutate({ dbdump, ddeCfg, options: opts }, {
      onSuccess: (res) => { setPreview(res); setStep('preview') },
    })
  }

  const setAddress = (name: string, patch: Partial<InTouchDeviceAddress>) => {
    setOptions(o => ({
      ...o,
      devices: { ...o.devices, [name]: { ...(o.devices[name] ?? { host: '' }), ...patch } },
    }))
  }

  const runImport = () => {
    if (!preview) return
    applyMut.mutate(preview.project_yaml, {
      onSuccess: (plan) => { setApplied(plan); setStep('done') },
    })
  }

  const error = previewMut.error ?? applyMut.error
  const report = preview?.report

  const content = (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
      {step === 'upload' && (
        <div style={{ ...cardStyle, display: 'flex', flexDirection: 'column', gap: 14 }}>
          <div style={{ fontSize: 13, color: 'var(--muted)' }}>
            Run DBDump in InTouch WindowMaker (File, DBDump) and upload the CSV it writes. Add the
            application's <code>dde.cfg</code> when the CSV has no access names. Nothing is written
            until you confirm the import on the next step.
          </div>
          <label style={labelStyle}>
            DBDump CSV
            <input type="file" accept=".csv,text/csv" onChange={e => setDbdump(e.target.files?.[0] ?? null)} />
          </label>
          <label style={labelStyle}>
            dde.cfg (optional)
            <input type="file" accept=".cfg" onChange={e => setDdeCfg(e.target.files?.[0] ?? null)} />
          </label>
          <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'flex-end' }}>
            <label style={labelStyle}>
              Critical alarm priorities: 1 to
              <input
                type="number" min={1} max={999} style={{ ...inputStyle, width: 100 }}
                value={options.critical_max_priority}
                onChange={e => setOptions(o => ({ ...o, critical_max_priority: Number(e.target.value) || 1 }))}
              />
            </label>
            <label style={{ fontSize: 13, display: 'flex', gap: 6, alignItems: 'center' }}>
              <input type="checkbox" checked={options.keep_write_access}
                onChange={e => setOptions(o => ({ ...o, keep_write_access: e.target.checked }))} />
              Keep InTouch write access (default: tags are read-only)
            </label>
            <label style={{ fontSize: 13, display: 'flex', gap: 6, alignItems: 'center' }}>
              <input type="checkbox" checked={options.include_memory_tags}
                onChange={e => setOptions(o => ({ ...o, include_memory_tags: e.target.checked }))} />
              Import memory tags as internal tags
            </label>
          </div>
          <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
            <button style={btnStyle} disabled={!dbdump || previewMut.isPending} onClick={() => runPreview()}>
              {previewMut.isPending ? 'Reading…' : 'Preview'}
            </button>
          </div>
        </div>
      )}

      {error && (
        <div role="alert" style={{ ...cardStyle, borderColor: 'var(--crit)', color: 'var(--crit)', fontSize: 13 }}>
          {error.message}
        </div>
      )}

      {step === 'preview' && preview && report && (
        <>
          <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap' }}>
            <Stat label="Tags imported" value={report.imported.tag_total} color="var(--green)" />
            <Stat label="Skipped" value={report.skipped.length} color={report.skipped.length ? 'var(--warn)' : undefined} />
            <Stat label="To review" value={report.notes.length} />
            <Stat label="Alarms" value={report.imported.alarms_critical + report.imported.alarms_warning} />
            <Stat label="Historised" value={report.imported.historised} />
            <Stat label="Screens" value={report.imported.screens} />
          </div>

          <div style={cardStyle}>
            <div style={sectionTitle}>Devices</div>
            <div style={{ fontSize: 12, color: 'var(--muted)', marginBottom: 8 }}>
              The DBDump does not hold PLC addresses. Devices without one are created disabled; fill them in
              and refresh the preview, or set them later on the device.
            </div>
            <table style={{ width: '100%', borderCollapse: 'collapse' }}>
              <thead>
                <tr>
                  <th style={thStyle}>Access name</th><th style={thStyle}>Kind</th><th style={thStyle}>Tags</th>
                  <th style={thStyle}>Address</th><th style={thStyle}>Port</th><th style={thStyle}>Rack / slot / unit</th>
                </tr>
              </thead>
              <tbody>
                {report.devices.map(d => {
                  const a = options.devices[d.access_name] ?? { host: '' }
                  return (
                    <tr key={d.access_name}>
                      <td style={tdStyle}>{d.access_name}</td>
                      <td style={tdStyle}>{d.kind}</td>
                      <td style={tdStyle}>{d.tags}</td>
                      <td style={tdStyle}>
                        <input
                          aria-label={`Address of ${d.access_name}`} style={{ ...inputStyle, width: 200 }}
                          placeholder={d.kind === 'opcua' ? 'opc.tcp://host:4840' : '10.0.0.10'}
                          value={a.host} onChange={e => setAddress(d.access_name, { host: e.target.value })}
                        />
                      </td>
                      <td style={tdStyle}>
                        {d.kind !== 'opcua' && (
                          <input
                            aria-label={`Port of ${d.access_name}`} style={{ ...inputStyle, width: 70 }} type="number"
                            placeholder={d.kind === 's7' ? '102' : '502'} value={a.port ?? ''}
                            onChange={e => setAddress(d.access_name, { port: numberOrNull(e.target.value) })}
                          />
                        )}
                      </td>
                      <td style={tdStyle}>
                        {d.kind === 's7' && (
                          <span style={{ display: 'flex', gap: 4 }}>
                            <input aria-label={`Rack of ${d.access_name}`} style={{ ...inputStyle, width: 50 }} type="number" placeholder="0"
                              value={a.rack ?? ''} onChange={e => setAddress(d.access_name, { rack: numberOrNull(e.target.value) })} />
                            <input aria-label={`Slot of ${d.access_name}`} style={{ ...inputStyle, width: 50 }} type="number" placeholder="1"
                              value={a.slot ?? ''} onChange={e => setAddress(d.access_name, { slot: numberOrNull(e.target.value) })} />
                          </span>
                        )}
                        {d.kind === 'modbus' && (
                          <input aria-label={`Unit id of ${d.access_name}`} style={{ ...inputStyle, width: 50 }} type="number" placeholder="1"
                            value={a.unit_id ?? ''} onChange={e => setAddress(d.access_name, { unit_id: numberOrNull(e.target.value) })} />
                        )}
                      </td>
                    </tr>
                  )
                })}
              </tbody>
            </table>
            <div style={{ display: 'flex', justifyContent: 'flex-end', marginTop: 10 }}>
              <button style={btnStyle} disabled={previewMut.isPending} onClick={() => runPreview()}>
                {previewMut.isPending ? 'Refreshing…' : 'Refresh preview'}
              </button>
            </div>
          </div>

          <div style={{ display: 'flex', gap: 16, flexWrap: 'wrap' }}>
            <div style={{ ...cardStyle, flex: 1, minWidth: 320 }}>
              <div style={sectionTitle}>Skipped, by reason</div>
              {Object.keys(report.skipped_by_reason).length === 0
                ? <div style={{ fontSize: 13 }}>Nothing was skipped.</div>
                : (
                  <table style={{ width: '100%', borderCollapse: 'collapse' }}>
                    <tbody>
                      {Object.entries(report.skipped_by_reason).map(([k, v]) => (
                        <tr key={k}><td style={tdStyle}>{v.text}</td><td style={{ ...tdStyle, textAlign: 'right' }}>{v.count}</td></tr>
                      ))}
                    </tbody>
                  </table>
                )}
            </div>
            <div style={{ ...cardStyle, flex: 1, minWidth: 320 }}>
              <div style={sectionTitle}>To review</div>
              {Object.keys(report.notes_by_kind).length === 0
                ? <div style={{ fontSize: 13 }}>Nothing to review.</div>
                : (
                  <table style={{ width: '100%', borderCollapse: 'collapse' }}>
                    <tbody>
                      {Object.entries(report.notes_by_kind).map(([k, v]) => (
                        <tr key={k}><td style={tdStyle}>{v.text}</td><td style={{ ...tdStyle, textAlign: 'right' }}>{v.count}</td></tr>
                      ))}
                    </tbody>
                  </table>
                )}
            </div>
          </div>

          <div style={cardStyle}>
            <div style={sectionTitle}>What the import changes (dry run)</div>
            <div style={{ fontSize: 13 }}>
              {preview.plan.totals.create} to create, {preview.plan.totals.update} to update,{' '}
              {preview.plan.totals.unchanged} unchanged. Existing entities the file does not name are left alone.
            </div>
            {preview.plan.warnings.length > 0 && (
              <ul style={{ fontSize: 12, color: 'var(--muted)', margin: '8px 0 0', paddingLeft: 18 }}>
                {preview.plan.warnings.map((w, i) => <li key={i}>{w}</li>)}
              </ul>
            )}
          </div>

          <div style={{ display: 'flex', gap: 8, justifyContent: 'flex-end', flexWrap: 'wrap' }}>
            <button style={btnStyle} onClick={() => setStep('upload')}>Back</button>
            <button style={btnStyle} onClick={() => download('intouch-migration-report.md', preview.report_markdown, 'text/markdown')}>
              Download report
            </button>
            <button style={btnStyle} onClick={() => download('intouch-project.yaml', preview.project_yaml, 'application/yaml')}>
              Download project
            </button>
            <button
              style={{ ...btnStyle, borderColor: 'var(--green)', color: 'var(--green)' }}
              disabled={applyMut.isPending} onClick={runImport}
            >
              {applyMut.isPending ? 'Importing…' : `Import ${report.imported.tag_total} tags`}
            </button>
          </div>
        </>
      )}

      {step === 'done' && applied && (
        <div style={cardStyle}>
          <div style={{ fontSize: 15, fontWeight: 600, marginBottom: 8 }}>Imported</div>
          <div style={{ fontSize: 13, marginBottom: 8 }}>
            {applied.totals.create} created, {applied.totals.update} updated. A configuration snapshot was taken
            before the import.
          </div>
          <div style={{ fontSize: 13, color: 'var(--muted)' }}>
            S7 and OPC UA devices start polling after the next server restart. Enable each device once its address
            is right; the generated "Imported: …" screens show the live values.
          </div>
          <div style={{ display: 'flex', justifyContent: 'flex-end', marginTop: 12 }}>
            <button style={btnStyle} onClick={onClose}>Close</button>
          </div>
        </div>
      )}
    </div>
  )

  return (
    <div style={{ position: 'fixed', inset: 0, background: 'var(--bg)', zIndex: 50, display: 'flex', flexDirection: 'column', padding: 24 }}>
      <div style={{ maxWidth: 1200, width: '100%', margin: '0 auto', display: 'flex', flexDirection: 'column', height: '100%' }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 12, marginBottom: 16, flexShrink: 0 }}>
          <button onClick={onClose} aria-label="Close InTouch import" style={{ ...btnStyle, display: 'flex', alignItems: 'center', gap: 6 }}>
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><path d="M19 12H5M12 19l-7-7 7-7" /></svg>Back
          </button>
          <h1 style={{ fontSize: 20, fontWeight: 700 }}>Import from InTouch</h1>
        </div>
        <div style={{ flex: 1, overflow: 'auto' }}>{content}</div>
      </div>
    </div>
  )
}
