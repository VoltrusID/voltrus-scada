import { useMutation, useQueryClient } from '@tanstack/react-query'
import { fetchOk } from './fetch'

export interface InTouchDeviceAddress {
  host: string
  port?: number | null
  rack?: number | null
  slot?: number | null
  unit_id?: number | null
}

export interface InTouchImportOptions {
  critical_max_priority: number
  keep_write_access: boolean
  include_memory_tags: boolean
  devices: Record<string, InTouchDeviceAddress>
}

export interface InTouchCount {
  count: number
  text: string
}

export interface InTouchReport {
  source_sections: Record<string, number>
  access_names: Record<string, string>
  imported: {
    devices: Record<string, number>
    tags: Record<string, number>
    tag_total: number
    alarms_critical: number
    alarms_warning: number
    historised: number
    not_historised: number
    scaled: number
    writable: number
    screens: number
  }
  devices: { access_name: string; kind: 's7' | 'modbus' | 'opcua'; tags: number; has_address: boolean }[]
  skipped: { tag: string; section: string; reason: string; detail?: string }[]
  notes: { subject: string; kind: string; detail?: string }[]
  skipped_by_reason: Record<string, InTouchCount>
  notes_by_kind: Record<string, InTouchCount>
}

export interface ProjectImportPlan {
  dry_run: boolean
  totals: { create: number; update: number; delete: number; unchanged: number }
  sections: Record<string, { create: number; update: number; delete: number; unchanged: number }>
  warnings: string[]
}

export interface InTouchPreview {
  project_yaml: string
  report: InTouchReport
  report_markdown: string
  plan: ProjectImportPlan
}

/** Convert a DBDump CSV (and optional dde.cfg) on the server; writes nothing. */
export function useInTouchPreview() {
  return useMutation({
    mutationFn: async (input: { dbdump: File; ddeCfg: File | null; options: InTouchImportOptions }) => {
      const formData = new FormData()
      formData.append('dbdump', input.dbdump)
      if (input.ddeCfg) formData.append('dde_cfg', input.ddeCfg)
      formData.append('options', new Blob([JSON.stringify(input.options)], { type: 'application/json' }))
      const r = await fetchOk('/api/v1/import/intouch', { method: 'POST', body: formData })
      return r.json() as Promise<InTouchPreview>
    },
  })
}

/**
 * Import a project YAML (merge). The import can add screens, devices, tags,
 * alarms and more, so every cached query is refetched afterwards: the new
 * screens show in the tab bar without reloading the page.
 */
export function useApplyProjectYaml() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: async (yaml: string) => {
      const r = await fetchOk('/api/v1/project/import?mode=merge', {
        method: 'POST',
        headers: { 'Content-Type': 'application/yaml' },
        body: yaml,
      })
      return r.json() as Promise<ProjectImportPlan>
    },
    onSuccess: () => qc.invalidateQueries(),
  })
}
