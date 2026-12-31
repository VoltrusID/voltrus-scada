import { useState } from 'react'
import { useModbusDevice, useReplaceModbusRegisters } from './queries/modbus'
import { useSensors } from './queries/sensors'
import { parseConfig, inputStyle } from './styles'
import type { SensorConfig } from './types'

const TYPES = ['float32', 'int32', 'uint32', 'uint16', 'int16', 'int64', 'uint64', 'float64']
const AREAS = ['holding', 'input', 'coil', 'discrete']

/** The name of the register a vertical template's tag reads (`vt_<name>:PH-1` reads `PH-1`), or null for another tag. */
export function templateRegister(tag: SensorConfig, deviceId: string): string | null {
  const prefix = `${deviceId}:`
  return deviceId.startsWith('vt_') && tag.source_type === 'modbus' && tag.device_id === deviceId && tag.key.startsWith(prefix)
    ? tag.key.slice(prefix.length) : null
}

/**
 * The tags of a vertical template that have no register on their Modbus
 * device yet, each with a field for its address. Shows nothing when none is
 * missing.
 */
export function TemplateAddresses({ deviceId }: { deviceId: string }) {
  const { data: tags = [] } = useSensors(true)
  const { data: device } = useModbusDevice(deviceId, deviceId.startsWith('vt_'))
  const save = useReplaceModbusRegisters()
  const [rows, setRows] = useState<Record<string, { address?: string; area?: string }>>({})

  if (!device) return null
  const known = new Set(device.registers.map(r => r.name))
  const missing = tags.flatMap(tag => {
    const name = templateRegister(tag, deviceId)
    if (name == null || known.has(name)) return []
    const config = parseConfig(tag.source_config) as Record<string, unknown>
    return [{
      name,
      label: tag.name,
      area: rows[name]?.area ?? (AREAS.includes(String(config.register_area)) ? String(config.register_area) : 'holding'),
      type: TYPES.includes(String(config.data_type)) ? String(config.data_type) : 'uint16',
      scale: typeof config.scale === 'number' ? config.scale : 1,
      address: (rows[name]?.address ?? '').trim(),
    }]
  })
  if (missing.length === 0) return null

  const filled = missing.filter(m => m.address !== '')
  const invalid = filled.some(m => !/^\d+$/.test(m.address) || Number(m.address) > 65535)
  const edit = (name: string, field: 'address' | 'area', value: string) =>
    setRows(r => ({ ...r, [name]: { ...r[name], [field]: value } }))
  const submit = () => save.mutate({
    deviceId,
    registers: [
      ...device.registers,
      ...filled.map(m => ({ name: m.name, address: Number(m.address), zero_based: true, register_type: m.type, register_area: m.area, scale: m.scale })),
    ],
  })

  const cell: React.CSSProperties = { padding: '4px 8px', fontSize: 12, textAlign: 'left' }
  return (
    <div style={{ background: 'var(--card)', border: '1px solid var(--warn)', borderRadius: 8, padding: 16, marginTop: 16 }}>
      <div style={{ fontSize: 13, fontWeight: 600 }}>Register addresses of {deviceId}</div>
      <p style={{ fontSize: 12, color: 'var(--muted)', margin: '4px 0 8px' }}>
        {missing.length} template tag{missing.length === 1 ? ' has' : 's have'} no address yet. Take them from your PLC's manual or program; addresses count from 0 (40001 is address 0). Leave out what the PLC does not have.
      </p>
      <div style={{ maxHeight: 320, overflow: 'auto' }}>
        <table style={{ width: '100%', borderCollapse: 'collapse' }}>
          <thead><tr>{['Tag', 'Read', 'Type', 'Address'].map(h => <th key={h} style={{ ...cell, color: 'var(--muted)' }}>{h}</th>)}</tr></thead>
          <tbody>
            {missing.map(m => (
              <tr key={m.name}>
                <td style={cell}>{m.label}</td>
                <td style={cell}>
                  <select aria-label={`Register area of ${m.name}`} value={m.area} onChange={e => edit(m.name, 'area', e.target.value)} style={inputStyle}>
                    {AREAS.map(a => <option key={a} value={a}>{a}</option>)}
                  </select>
                </td>
                <td style={{ ...cell, color: 'var(--muted)' }}>{m.type}</td>
                <td style={cell}>
                  <input aria-label={`Address of ${m.name}`} inputMode="numeric" value={rows[m.name]?.address ?? ''} onChange={e => edit(m.name, 'address', e.target.value)} style={{ ...inputStyle, width: 90 }} />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {invalid && <div role="alert" style={{ color: 'var(--crit)', fontSize: 12, marginTop: 8 }}>Addresses are whole numbers from 0 to 65535.</div>}
      {save.isError && <div role="alert" style={{ color: 'var(--crit)', fontSize: 12, marginTop: 8 }}>{save.error.message}</div>}
      <button onClick={submit} disabled={filled.length === 0 || invalid || save.isPending} style={{ marginTop: 12, padding: '8px 20px', borderRadius: 6, border: 'none', background: 'var(--cyan)', color: 'var(--on-accent)', fontWeight: 600, fontSize: 13, cursor: 'pointer', opacity: filled.length === 0 || invalid || save.isPending ? 0.6 : 1 }}>
        Save {filled.length || ''} address{filled.length === 1 ? '' : 'es'}
      </button>
    </div>
  )
}
