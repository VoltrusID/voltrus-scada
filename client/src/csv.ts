/**
 * A text as a CSV field: quoted when it holds a comma, a quote or a line break, and with a leading
 * ' when a spreadsheet would read it as a formula. The server's exports do the same (src/api/data/csv.rs).
 */
export function csvField(text: string): string {
  const guard = /^[=+\-@\t\r]/.test(text) && Number.isNaN(Number(text)) ? "'" : ''
  return /[,"\n\r]/.test(text) ? `"${guard}${text.replace(/"/g, '""')}"` : guard + text
}
