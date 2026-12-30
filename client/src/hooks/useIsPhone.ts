import { useEffect, useState } from 'react'

const QUERY = '(max-width: 768px)'

/** Whether the window is phone-sized (the width the header, alarms and toolbars change layout at). */
export function useIsPhone(): boolean {
  const [phone, setPhone] = useState(() => window.innerWidth <= 768)
  useEffect(() => {
    if (typeof window.matchMedia !== 'function') return
    const mq = window.matchMedia(QUERY)
    const handler = (e: MediaQueryListEvent) => setPhone(e.matches)
    mq.addEventListener('change', handler)
    return () => mq.removeEventListener('change', handler)
  }, [])
  return phone
}
