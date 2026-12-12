import React from 'react'
import { registerWidget, WIDGET_MANIFESTS } from './registry'
import type { WidgetProps } from './types'

/** Where an image part's picture comes from: an embedded data URL, or the project's image library by id. */
export function imageSrc(image: unknown): string | null {
  if (typeof image !== 'string' || !image) return null
  if (/^data:image\/(png|jpeg|gif|bmp|webp|svg\+xml);base64,/i.test(image)) return image
  if (/^[0-9a-f]{8,64}$/i.test(image)) return `/api/v1/images/${image.toLowerCase()}`
  return null
}

const FIT: Record<string, React.CSSProperties['objectFit']> = { stretch: 'fill', contain: 'contain', cover: 'cover', none: 'none' }

/** A bitmap, stretched or fitted to the box; hard pixels when smoothing is off. */
const ImageWidget: React.FC<WidgetProps> = ({ instance, editMode }) => {
  const c = instance.config ?? {}
  const src = imageSrc(c.image)
  if (!src) {
    return editMode ? (
      <div data-testid="part-image-empty" style={{
        width: '100%', height: '100%', display: 'grid', placeItems: 'center', boxSizing: 'border-box',
        border: '1px dashed var(--hmi-stroke)', color: 'var(--text-muted)', fontSize: 12,
      }}>No image</div>
    ) : null
  }
  return (
    <img src={src} alt={typeof c.label === 'string' ? c.label : ''} draggable={false} data-testid="part-image" style={{
      width: '100%', height: '100%', display: 'block', objectFit: FIT[c.fit] ?? 'fill', objectPosition: c.fit === 'none' ? 'left top' : undefined,
      imageRendering: c.smooth === false ? 'pixelated' : undefined, userSelect: 'none', pointerEvents: 'none',
    }} />
  )
}

registerWidget({ manifest: WIDGET_MANIFESTS.image, component: ImageWidget })

export default ImageWidget
