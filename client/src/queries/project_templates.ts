import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { fetchJson, fetchOk } from './fetch'
import type { ProjectImportPlan } from './import_intouch'

/** A built-in industry template (docs/templates.md). */
export interface ProjectTemplateSummary {
  id: string
  name: string
  industry: string
  description: string
  highlights: string[]
  start_screen: string
  counts: { devices: number; tags: number; screens: number; popups: number; alarms: number; recipes: number }
}

export interface ProjectTemplateApplied {
  template: ProjectTemplateSummary
  plan: ProjectImportPlan & { published?: string[]; publish_requested?: string[] }
}

export function useProjectTemplates() {
  return useQuery({
    queryKey: ['project-templates'],
    queryFn: () => fetchJson<{ templates: ProjectTemplateSummary[] }>('/api/v1/project-templates'),
  })
}

/** Plan (`dryRun`) or apply a template as a merge import; applying publishes its screens. */
export function useApplyProjectTemplate() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: async ({ id, dryRun }: { id: string; dryRun: boolean }) => {
      const q = dryRun ? 'dry_run=true' : 'publish=true'
      const r = await fetchOk(`/api/v1/project-templates/${encodeURIComponent(id)}/apply?${q}`, { method: 'POST' })
      return r.json() as Promise<ProjectTemplateApplied>
    },
    onSuccess: (_data, vars) => {
      if (!vars.dryRun) qc.invalidateQueries()
    },
  })
}
