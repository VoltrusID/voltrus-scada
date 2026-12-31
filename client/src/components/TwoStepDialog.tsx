import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { fetchJson, fetchOk } from '../queries/fetch'
import { inputStyle } from '../styles'
import { Dialog } from './Dialog'
import { QrCode } from './QrCode'

interface Status { enabled: boolean; recovery_codes_left: number }
type Step = { at: 'status' } | { at: 'scan'; secret: string; url: string } | { at: 'codes'; codes: string[] }

const post = (path: string, body: object) => fetchOk(`/api/v1/auth/two-step/${path}`, {
  method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
})

const text: React.CSSProperties = { margin: 0, fontSize: 14, lineHeight: 1.5, color: 'var(--text-dim)' }
const label: React.CSSProperties = { display: 'grid', gap: 6, fontSize: 13, color: 'var(--text-dim)' }

/** The field for a code: from the app (digits) or a recovery code (letters too). */
export function CodeInput({ value, onChange, id, style, autoFocus }: { value: string; onChange: (v: string) => void; id?: string; style?: React.CSSProperties; autoFocus?: boolean }) {
  const { t } = useTranslation()
  return (
    <input id={id} value={value} onChange={e => onChange(e.target.value)} placeholder={t('auth.twoStep.codePlaceholder')}
      autoComplete="one-time-code" autoCapitalize="characters" spellCheck={false} maxLength={20} autoFocus={autoFocus}
      style={{ ...inputStyle, fontFamily: 'var(--font-mono)', fontSize: 18, letterSpacing: '.08em', ...style }} />
  )
}

/** Turn two-step sign-in on or off for one's own account. */
export function TwoStepDialog({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation()
  const [status, setStatus] = useState<Status | null>(null)
  const [step, setStep] = useState<Step>({ at: 'status' })
  const [password, setPassword] = useState('')
  const [code, setCode] = useState('')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const [copied, setCopied] = useState(false)

  const load = () => fetchJson<Status>('/api/v1/auth/two-step').then(setStatus).catch(e => setError(e.message || t('auth.twoStep.failed')))
  useEffect(() => { void load() }, []) // eslint-disable-line react-hooks/exhaustive-deps

  const run = (work: () => Promise<void>) => async (e?: React.FormEvent) => {
    e?.preventDefault()
    setBusy(true); setError('')
    try { await work(); setCode('') } catch (err: any) { setError(err?.message || t('auth.twoStep.failed')) } finally { setBusy(false) }
  }
  const start = run(async () => {
    const d = await (await post('start', { password })).json()
    setPassword(''); setStep({ at: 'scan', secret: d.secret, url: d.url })
  })
  const confirm = run(async () => {
    const d = await (await post('confirm', { code })).json()
    setStep({ at: 'codes', codes: d.recovery_codes })
  })
  const off = run(async () => { await post('off', { password, code }); setPassword(''); await load() })

  const failed = error && <p role="alert" style={{ ...text, color: 'var(--crit)' }}>{error}</p>
  const passwordField = (
    <label style={label}>{t('auth.twoStep.password')}
      <input type="password" autoComplete="current-password" value={password} onChange={e => setPassword(e.target.value)} style={inputStyle} />
    </label>
  )

  return (
    // The recovery codes are shown once: a stray click beside them must not close it.
    <Dialog title={t('auth.twoStep.title')} onClose={step.at === 'codes' ? () => {} : onClose} width={440} zIndex={120}>
      {step.at === 'codes' ? (
        <div style={{ display: 'grid', gap: 14 }}>
          <p style={text}>{t('auth.twoStep.recovery')}</p>
          <ul style={{ margin: 0, padding: 14, listStyle: 'none', display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8, borderRadius: 10, background: 'var(--bg)', fontFamily: 'var(--font-mono)', fontSize: 14 }}>
            {step.codes.map(c => <li key={c}>{c}</li>)}
          </ul>
          <div style={{ display: 'flex', gap: 8, justifyContent: 'flex-end' }}>
            <button className="vt-btn" onClick={() => { void navigator.clipboard?.writeText(step.codes.join('\n')).then(() => setCopied(true)) }}>{t(copied ? 'auth.twoStep.copied' : 'auth.twoStep.copy')}</button>
            <button className="vt-btn go" onClick={onClose}>{t('auth.twoStep.saved')}</button>
          </div>
        </div>
      ) : step.at === 'scan' ? (
        <form onSubmit={confirm} style={{ display: 'grid', gap: 14 }}>
          <p style={text}>{t('auth.twoStep.scan')}</p>
          <div style={{ justifySelf: 'center', lineHeight: 0, borderRadius: 10, overflow: 'hidden' }}><QrCode text={step.url} label={t('auth.twoStep.qr')} size={200} /></div>
          <p style={text}>{t('auth.twoStep.manual')} <code style={{ fontFamily: 'var(--font-mono)', color: 'var(--text)', overflowWrap: 'anywhere' }}>{step.secret.match(/.{1,4}/g)?.join(' ')}</code></p>
          <label style={label}>{t('auth.twoStep.confirmDesc')}<CodeInput value={code} onChange={setCode} /></label>
          {failed}
          <button className="vt-btn go" style={{ justifySelf: 'end' }} disabled={busy || !code.trim()}>{t('auth.twoStep.confirm')}</button>
        </form>
      ) : (
        <form onSubmit={status?.enabled ? off : start} style={{ display: 'grid', gap: 14 }}>
          {status && <p style={text}>{status.enabled ? t('auth.twoStep.onDesc', { count: status.recovery_codes_left }) : t('auth.twoStep.offDesc')}</p>}
          {status?.enabled && <p style={text}>{t('auth.twoStep.offNeeds')}</p>}
          {status && passwordField}
          {status?.enabled && <label style={label}>{t('auth.twoStep.code')}<CodeInput value={code} onChange={setCode} /></label>}
          {failed}
          {status && (
            <button className={`vt-btn${status.enabled ? '' : ' go'}`} style={{ justifySelf: 'end', ...(status.enabled ? { color: 'var(--crit)' } : {}) }}
              disabled={busy || !password || (status.enabled && !code.trim())}>{t(status.enabled ? 'auth.twoStep.turnOff' : 'auth.twoStep.turnOn')}</button>
          )}
        </form>
      )}
    </Dialog>
  )
}
