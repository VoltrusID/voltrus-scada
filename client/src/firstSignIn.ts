// Help on the sign-in page for a new customer: where the generated admin
// password is. The server says so (`first_sign_in` on
// GET /api/v1/auth/providers) only to a browser on its own computer and only
// while that password is unused; it sends a word, never the password or a path.

export type PasswordPlace = 'windows_station' | 'macos_station' | 'data_folder'

const PLACES: readonly PasswordPlace[] = ['windows_station', 'macos_station', 'data_folder']

export const PASSWORD_FILE = 'initial-admin-password'

/** The documented path of the file; null: next to the database, wherever that is. */
export const PASSWORD_PATHS: Record<PasswordPlace, string | null> = {
  windows_station: `%ProgramData%\\Voltrus SCADA\\${PASSWORD_FILE}`,
  macos_station: `~/Library/Application Support/Voltrus SCADA/${PASSWORD_FILE}`,
  data_folder: null,
}

function isLoopbackName(hostname: string): boolean {
  return hostname === 'localhost' || hostname === '[::1]' || /^127(\.\d{1,3}){3}$/.test(hostname)
}

/**
 * The help to show, or null. `hostname` is the page's own address: behind a
 * proxy that hides itself the server may take a visitor for a local one, but
 * the browser still knows it is on another name.
 */
export function firstSignInFrom(body: unknown, hostname: string): PasswordPlace | null {
  if (!body || typeof body !== 'object' || !isLoopbackName(hostname)) return null
  const place = (body as { first_sign_in?: unknown }).first_sign_in
  return PLACES.find(p => p === place) ?? null
}
