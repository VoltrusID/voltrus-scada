import { createContext, useContext } from 'react'
import type { WidgetInstance } from './widgets/types'
import type { OpenAs } from './actions'

// Context between the screen host (ScreenHost.tsx) and the parts it runs
// (WidgetShell), kept apart so neither imports the other.

export interface ScreenHostApi {
  /** Open a screen: `replace` navigates, `overlay` and `popup` open over the main screen. `auto` follows the screen's own kind. */
  open: (id: string, as?: OpenAs, at?: { x?: number; y?: number; area?: string }) => void
  /** Close an open overlay or popup; no id: the one the part sits in. */
  close: (id?: string, from?: string | null) => void
  toggle: (id: string, as?: OpenAs, at?: { x?: number; y?: number }) => void
  isOpen: (id: string) => boolean
  /** Run a part's actions (a click). `from` is the popup the part sits in. */
  run: (w: WidgetInstance, read: (ref: string) => number | null, from: string | null) => void
  /** Momentary writes: press (true) and release (false). */
  momentary: (w: WidgetInstance, pressed: boolean) => void
  /** Write a value to a tag by ref, as the operator (slider). */
  write: (ref: string, value: number) => void
  canOperate: boolean
  /** Ref → tag id over every tag (actions name tags by ref). */
  refIndex: Map<string, number>
  /** Designer preview: replace screens are not opened (the preview stays on the screen being edited). */
  preview: boolean
}

export const HostContext = createContext<ScreenHostApi | null>(null)
/** Id of the overlay or popup screen a subtree is drawn in (null: the main screen). */
export const FrameContext = createContext<string | null>(null)

export const useScreenHost = () => useContext(HostContext)
export const useScreenFrame = () => useContext(FrameContext)
