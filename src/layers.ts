// Pictures placed on the disc as layers, and what is done with them. Lists are bottom first.
import { ringCoverSize, ringHalf } from './ringMap'
import type { ArtworkAnalysis, Layer } from './types'

export const fileName = (p: string) => p.split(/[\\/]/).pop() ?? p

/** The size that lets a picture fill the disc, as one picture usually should. */
const coverSize = (l: Pick<Layer, 'width' | 'height'>) => Math.max(l.width, l.height) / Math.max(1, Math.min(l.width, l.height))

/** What a layer from an older file lacks. */
const NEW_EFFECTS = { pixelated: false, repeat: false, repeatDensity: 100, repeatAngle: 0, repeatStagger: 0, stretchX: 1, stretchY: 1, ring: false }

/** A picture's width and height on the disc, as shares of the diameter (`Composition::new`). */
export function layerExtent(l: Pick<Layer, 'width' | 'height' | 'size' | 'stretchX' | 'stretchY'>): [number, number] {
  const long = Math.max(l.width, l.height, 1)
  const s = (v: number) => (Number.isFinite(v) && v > 0 ? v : 1)
  return [(l.size * s(l.stretchX) * l.width) / long, (l.size * s(l.stretchY) * l.height) / long]
}

/** At most this many pixels on the long edge, a picture is taken for pixel art and starts pixelated. */
const PIXEL_ART_EDGE = 256

/** A new layer for `file`. The first picture fills the disc; later ones arrive smaller, on top. */
export function makeLayer(file: string, a: ArtworkAnalysis, first: boolean): Layer {
  const l: Layer = {
    id: crypto.randomUUID(), path: file, name: fileName(file), width: a.width, height: a.height,
    x: 0, y: 0, size: 0, rotationDeg: 0, invert: a.suggestInvert, contrast: 0, brightness: 0,
    ...NEW_EFFECTS,
    pixelated: Math.max(a.width, a.height) <= PIXEL_ART_EDGE,
  }
  l.size = first ? coverSize(l) : 0.5
  return l
}

/** Move a copy aside so it can be told from what it was copied from. */
export function nudge(l: Layer) {
  l.x += 0.03
  l.y += 0.03
}

/** A layer read back from a file, with what older files lack filled in; null if it is not one. */
export function readLayer(raw: unknown): Layer | null {
  if (!raw || typeof raw !== 'object') return null
  const l = raw as Partial<Layer>
  if (typeof l.path !== 'string' || !l.path) return null
  const num = (v: unknown, d: number) => (typeof v === 'number' && Number.isFinite(v) ? v : d)
  return {
    ...NEW_EFFECTS,
    ...(l as Layer),
    id: typeof l.id === 'string' && l.id ? l.id : crypto.randomUUID(),
    name: typeof l.name === 'string' && l.name ? l.name : fileName(l.path),
    width: num(l.width, 1), height: num(l.height, 1),
    x: num(l.x, 0), y: num(l.y, 0), size: num(l.size, 1), rotationDeg: num(l.rotationDeg, 0),
    invert: !!l.invert, contrast: num(l.contrast, 0), brightness: num(l.brightness, 0),
    stretchX: num(l.stretchX, 1), stretchY: num(l.stretchY, 1),
    ring: !!l.ring,
  }
}

/** The box a picture fills on the disc, as shares of the diameter: a ring's square, else its own size. */
export function layerBox(l: Pick<Layer, 'width' | 'height' | 'size' | 'stretchX' | 'stretchY'> & { ring?: boolean; ringInner?: number }): [number, number] {
  const [w, h] = layerExtent(l)
  if (!l.ring) return [w, h]
  const d = 2 * ringHalf(l, w, h)
  return [d, d]
}

/** `l` back where it starts: centred and unturned, reaching the rim when `first`, else smaller. */
export function resetPlacement(l: Layer, first: boolean) {
  const full = l.ring ? ringCoverSize(l) : coverSize(l)
  Object.assign(l, { x: 0, y: 0, rotationDeg: 0, size: first ? full : l.ring ? full / 2 : 0.5 })
}
