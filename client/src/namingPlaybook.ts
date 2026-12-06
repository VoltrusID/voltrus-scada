// A Studio project's naming rule (playbook/tag-naming.yaml), served by its runtime with the naming
// convention (docs/studio.md#inspections-the-playbooks-enforced). Pure helpers, shared by the rename wizard.

/** The project playbook's naming rule (`playbook/tag-naming.yaml`), served by a Studio runtime. */
export interface NamingPlaybook {
  pattern: string
  description: string | null
  applies_to: 'key' | 'name'
  file: string
}

/** The wizard's custom pattern for a playbook rule: what it means, then the exact expression. */
export function playbookPattern(p: NamingPlaybook): string {
  return p.description ? `${p.description} (must match the regular expression ${p.pattern})` : `Must match the regular expression ${p.pattern}`
}

/** The tags that break a playbook rule (key or display name, matched in full). */
export function breaksPlaybook(p: NamingPlaybook, tag: { key: string; name: string }): boolean {
  let re: RegExp
  try {
    re = new RegExp(`^(?:${p.pattern})$`)
  } catch {
    return false
  }
  return !re.test(p.applies_to === 'name' ? tag.name : tag.key)
}

