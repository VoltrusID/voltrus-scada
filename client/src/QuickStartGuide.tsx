import { useState } from 'react'
import { useWizardCreate } from './queries/wizard'
import type { WizardResult } from './queries/wizard'

type QuickStartStep = 1 | 2

interface QuickStartGuideProps {
  /** Show the new dashboard. */
  onOpenDashboard: (screenId: string | null) => void
}

export function QuickStartGuide({ onOpenDashboard }: QuickStartGuideProps) {
  const [step, setStep] = useState<QuickStartStep>(1)
  const [ip, setIp] = useState('192.168.1.100')
  const [port, setPort] = useState(502)
  const [unitId, setUnitId] = useState(1)
  const [area, setArea] = useState('holding')
  const [start, setStart] = useState(0)
  const [end, setEnd] = useState(499)
  const [includeZero, setIncludeZero] = useState(false)
  const [result, setResult] = useState<WizardResult | null>(null)

  const createM = useWizardCreate()

  const loading = createM.isPending
  const error = createM.error?.message

  const isValidIp = /^\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}$/.test(ip)
      && ip.split('.').every((octet) => { const n = parseInt(octet, 10); return n >= 0 && n <= 255 })

  const validRange = start >= 0 && end <= 65535 && start <= end
  const canConnect = isValidIp && validRange && !loading

  const handleConnect = () => {
    createM.mutate(
      {
        template_id: null,
        template_source: 'vertical',
        industry: '',
        device: {
          id: null,
          protocol: 'modbus',
          address: ip,
          port,
          unit_id: unitId,
          auto_scan: true,
          scan: {
            register_area: area,
            start_address: start,
            end_address: end,
            scan_delay_ms: 10,
            include_zero: includeZero,
          },
        },
        instance_counts: { n: 4 },
        generate_dashboard: true,
        generate_alarms: true,
      },
      {
        onSuccess: (data) => {
          setResult(data)
          setStep(2)
        },
      },
    )
  }

  const inputStyle: React.CSSProperties = {
    borderRadius: 6,
    border: '1px solid var(--border)',
    background: 'var(--bg)',
    color: 'var(--fg)',
    padding: '8px 12px',
    fontSize: 13,
    width: '100%',
    boxSizing: 'border-box',
  }

  const cardStyle: React.CSSProperties = {
    background: 'var(--card)',
    border: '1px solid var(--border)',
    borderRadius: 10,
    padding: 16,
  }

  const primaryBtn: React.CSSProperties = {
    background: 'var(--cyan)',
    color: 'var(--on-accent)',
    borderRadius: 6,
    border: 'none',
    fontWeight: 600,
    padding: '10px 20px',
    cursor: 'pointer',
    fontSize: 14,
  }

  const successBtn: React.CSSProperties = {
    background: '#16a34a',
    color: '#fff',
    borderRadius: 6,
    border: 'none',
    fontWeight: 600,
    padding: '10px 20px',
    cursor: 'pointer',
    fontSize: 14,
  }

  const labelStyle: React.CSSProperties = {
    fontSize: 12,
    color: 'var(--muted)',
    marginBottom: 4,
    display: 'block',
  }

  // Progress bar
  const progressBar = (
    <div style={{ display: 'flex', gap: 4, marginBottom: 24 }}>
      {[1, 2].map((s) => (
        <div
          key={s}
          style={{
            flex: 1,
            height: 6,
            borderRadius: 3,
            background: s <= step ? 'var(--cyan)' : 'var(--border)',
            transition: 'background 0.2s',
          }}
        />
      ))}
    </div>
  )

  // Step 1: Connect
  if (step === 1) {
    return (
      <div style={{ padding: 16, maxWidth: 480, margin: '0 auto' }}>
        <h2 style={{ fontSize: 18, fontWeight: 600, margin: '0 0 4px' }}>Quick Start</h2>
        <p style={{ color: 'var(--muted)', fontSize: 13, margin: '0 0 20px' }}>
          Connect to your Modbus PLC in under a minute. Voltrus reads the addresses you give, makes a tag of every value it finds and builds a dashboard.
        </p>

        {progressBar}

        <div style={{ ...cardStyle, marginBottom: 16 }}>
          <div style={{ fontSize: 14, fontWeight: 600, marginBottom: 16 }}>Connect to your PLC</div>

          <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
            <div>
              <label style={labelStyle}>IP Address</label>
              <input
                value={ip}
                onChange={(e) => setIp(e.target.value)}
                placeholder="192.168.1.100"
                style={inputStyle}
              />
            </div>

            <div style={{ display: 'flex', gap: 12 }}>
              <div style={{ flex: 1 }}>
                <label style={labelStyle}>Port</label>
                <input
                  type="number"
                  value={port}
                  onChange={(e) => setPort(parseInt(e.target.value) || 502)}
                  style={inputStyle}
                />
              </div>
              <div style={{ flex: 1 }}>
                <label style={labelStyle}>Unit ID</label>
                <input
                  type="number"
                  value={unitId}
                  onChange={(e) => setUnitId(parseInt(e.target.value) || 1)}
                  min={0}
                  max={255}
                  style={inputStyle}
                />
              </div>
            </div>

            <div style={{ display: 'flex', gap: 12 }}>
              <div style={{ flex: 2 }}>
                <label htmlFor="quick-area" style={labelStyle}>Read</label>
                <select id="quick-area" value={area} onChange={(e) => setArea(e.target.value)} style={inputStyle}>
                  <option value="holding">Holding registers</option>
                  <option value="input">Input registers</option>
                  <option value="coil">Coils</option>
                  <option value="discrete">Discrete inputs</option>
                </select>
              </div>
              <div style={{ flex: 1 }}>
                <label htmlFor="quick-start" style={labelStyle}>From address</label>
                <input id="quick-start" type="number" value={start} min={0} max={65535} onChange={(e) => setStart(parseInt(e.target.value) || 0)} style={inputStyle} />
              </div>
              <div style={{ flex: 1 }}>
                <label htmlFor="quick-end" style={labelStyle}>To address</label>
                <input id="quick-end" type="number" value={end} min={0} max={65535} onChange={(e) => setEnd(parseInt(e.target.value) || 0)} style={inputStyle} />
              </div>
            </div>
            <div style={{ fontSize: 12, color: validRange ? 'var(--muted)' : 'var(--crit)' }}>
              {validRange
                ? "Addresses count from 0 (40001 is address 0). Your PLC's manual lists the ones it uses."
                : 'Addresses go from 0 to 65535, and the first may not come after the last.'}
            </div>
            <label style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 13 }}>
              <input type="checkbox" checked={includeZero} onChange={(e) => setIncludeZero(e.target.checked)} />
              Also add registers that read 0
            </label>
          </div>
        </div>

        {error && (
          <div role="alert" style={{ color: '#ef4444', fontSize: 13, marginBottom: 12 }}>{error}</div>
        )}

        <button
          onClick={handleConnect}
          disabled={!canConnect}
          style={{
            ...primaryBtn,
            width: '100%',
            opacity: canConnect ? 1 : 0.6,
            cursor: loading ? 'wait' : canConnect ? 'pointer' : 'not-allowed',
          }}
        >
          {loading ? 'Connecting and reading…' : 'Connect & Auto-Discover'}
        </button>
      </div>
    )
  }

  // Step 2: what was set up
  return result && (
      <div style={{ padding: 16, maxWidth: 480, margin: '0 auto' }}>
        <h2 style={{ fontSize: 18, fontWeight: 600, margin: '0 0 4px' }}>Quick Start</h2>
        <p style={{ color: 'var(--muted)', fontSize: 13, margin: '0 0 20px' }}>
          Your PLC is connected and being read as <strong>{result.device_id}</strong>.
        </p>

        {progressBar}

        <div style={{ ...cardStyle, marginBottom: 16, borderColor: result.success ? '#16a34a' : '#f59e0b' }}>
          <div style={{ fontSize: 14, fontWeight: 600, marginBottom: 16 }}>Discovery Results</div>

          <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 12, marginBottom: 16 }}>
            <div style={{ background: 'var(--bg)', borderRadius: 8, padding: 12, textAlign: 'center', border: '1px solid var(--border)' }}>
              <div style={{ fontSize: 28, fontWeight: 700, color: '#22c55e' }}>{result.tags_discovered}</div>
              <div style={{ fontSize: 12, color: 'var(--muted)', marginTop: 4 }}>Values Found</div>
            </div>
            <div style={{ background: 'var(--bg)', borderRadius: 8, padding: 12, textAlign: 'center', border: '1px solid var(--border)' }}>
              <div style={{ fontSize: 28, fontWeight: 700, color: 'var(--cyan)' }}>{result.tags_created}</div>
              <div style={{ fontSize: 12, color: 'var(--muted)', marginTop: 4 }}>Tags Created</div>
            </div>
          </div>

          {result.alarms_created > 0 && (
            <div style={{ fontSize: 13, color: 'var(--muted)', marginBottom: 4 }}>
              <strong>{result.alarms_created}</strong> alarms generated
            </div>
          )}
          {result.screens_created > 0 && (
            <div style={{ fontSize: 13, color: 'var(--muted)', marginBottom: 4 }}>
              <strong>{result.screens_created}</strong> dashboard screen{result.screens_created !== 1 ? 's' : ''} created
            </div>
          )}
          {result.flows_created > 0 && (
            <div style={{ fontSize: 13, color: 'var(--muted)', marginBottom: 4 }}>
              <strong>{result.flows_created}</strong> flow{result.flows_created !== 1 ? 's' : ''} configured
            </div>
          )}

          {result.next_steps.map((n, i) => (
            <div key={i} style={{ fontSize: 13, color: 'var(--muted)', marginBottom: 4 }}>{n}</div>
          ))}

          {result.warnings.length > 0 && (
            <div style={{ marginTop: 12 }}>
              <div style={{ fontSize: 13, fontWeight: 600, color: '#f59e0b', marginBottom: 6 }}>Warnings</div>
              {result.warnings.map((w, i) => (
                <div key={i} style={{ fontSize: 12, color: 'var(--muted)', padding: '2px 0' }}>
                  {'\u2022'} {w}
                </div>
              ))}
            </div>
          )}
        </div>

        <button
          onClick={() => onOpenDashboard(result.screen_id)}
          style={{ ...successBtn, width: '100%' }}
        >
          Open the dashboard
        </button>
      </div>
  )
}
