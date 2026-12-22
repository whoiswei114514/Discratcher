// Words on the disc: an ordinary picture item whose picture the app draws itself, in one straight
// line. `text` on the item is what was typed and how it is drawn, so it can be changed later. Its
// size and, along an arc, its radius are the layer's own placement, read back in mm and set
// through here. An arc is the line bent by a picture's ring (`ringMap.ts`), which keeps the
// letters' shape, so neither size nor radius needs the line drawn again.
import { call } from '../api'
import type { Layer } from '../types'

export const TEXT_FONTS = ['sans', 'serif', 'mono'] as const
export type TextFont = (typeof TEXT_FONTS)[number]

/** What a text picture is drawn from (`model3d::DiscText`). */
export interface DiscText {
  text: string
  font: TextFont
  /** The edge round the letters, as a share of their size. */
  outline: number
  /** The letters' colour in colour mode (`#rrggbb`); absent takes white. */
  color?: string
  /** The letters' outline colour in colour mode (`#rrggbb`); absent takes black. */
  outlineColor?: string
}

/** The colour a text takes in colour mode when it has none of its own, and in luminance mode always. */
export const DEFAULT_TEXT_COLOUR = '#ffffff'

/** Colours that diffract well, offered first; any other colour can be picked. */
export const TEXT_COLOUR_PRESETS = ['#ffffff', '#ff0000', '#ff8000', '#ffd60a', '#22c55e', '#00c7be', '#0a84ff', '#bf5af2'] as const

/** The colour a text's outline takes in colour mode when it has none of its own, and in luminance mode always. */
export const DEFAULT_OUTLINE_COLOUR = '#000000'

/** High-contrast colours that diffract well, offered first; any other colour can be picked. */
export const OUTLINE_COLOUR_PRESETS = ['#000000', '#ffffff', '#ff0000', '#ff8000', '#ffd60a', '#22c55e', '#00c7be', '#0a84ff'] as const

/** `raw` as a `#rrggbb` colour, lower-cased: undefined when it is not one. */
export function asTextColour(raw: unknown): string | undefined {
  return typeof raw === 'string' && /^#[0-9a-f]{6}$/i.test(raw) ? raw.toLowerCase() : undefined
}

/** Where a text lies, in mm and degrees clockwise from the top. */
export interface TextPlace {
  sizeMm: number
  /** The middle of the line's distance from the arc's centre; 0 for a straight line. */
  radiusMm: number
  /** An arc's middle, or how far a straight line is turned. */
  deg: number
  /** Along an arc, the letters' tops point to its centre: the right way up at the bottom. */
  inward: boolean
}

export const MAX_TEXT_LENGTH = 96
export const MAX_TEXT_OUTLINE = 0.3
const FAMILIES: Record<TextFont, string> = {
  sans: 'system-ui, sans-serif',
  serif: 'Georgia, "Songti SC", SimSun, serif',
  mono: 'ui-monospace, Menlo, Consolas, monospace',
}
/** The letters' size in the picture, px, less where the line would pass `MAX_LINE_PX`. */
const LETTER_PX = 192
const MAX_LINE_PX = 4000
/** The picture's height for letters of size 1, without the outline. */
const LINE_HEIGHT = 1.3

/** The picture's height, in letter sizes. */
const lineHeight = (t: DiscText) => LINE_HEIGHT + 2 * t.outline
const wrap = (deg: number) => ((((deg + 180) % 360) + 360) % 360) - 180
const rad = (deg: number) => (deg * Math.PI) / 180

/** A text read back from a file; undefined if it is not one. */
export function readDiscText(raw: unknown): DiscText | undefined {
  const t = raw as Partial<DiscText> | null | undefined
  if (typeof t?.text !== 'string' || !t.text.trim()) return undefined
  const color = asTextColour(t.color)
  const outlineColor = asTextColour(t.outlineColor)
  return {
    text: [...t.text].slice(0, MAX_TEXT_LENGTH).join(''),
    font: TEXT_FONTS.includes(t.font!) ? t.font! : 'sans',
    outline: Number.isFinite(t.outline) ? Math.min(MAX_TEXT_OUTLINE, Math.max(0, t.outline!)) : 0.1,
    ...(color ? { color } : {}),
    ...(outlineColor ? { outlineColor } : {}),
  }
}

/**
 * Draw the line and keep it as a file: letters with an edge on nothing. White with a black
 * edge in luminance mode, so turning back to it never dims them; the text's own colours in
 * colour mode.
 */
export async function drawDiscText(t: DiscText, colour = false): Promise<Pick<Layer, 'path' | 'width' | 'height'>> {
  const canvas = document.createElement('canvas')
  const g = canvas.getContext('2d')!
  const font = (px: number) => `bold ${px}px ${FAMILIES[t.font]}`
  g.font = font(LETTER_PX)
  // Letters that lean past their own width keep a little room at either end.
  const wide = g.measureText(t.text).width / LETTER_PX + 2 * t.outline + 0.2
  const px = Math.min(LETTER_PX, MAX_LINE_PX / wide)
  canvas.width = Math.ceil(wide * px)
  canvas.height = Math.ceil(lineHeight(t) * px)
  g.font = font(px)
  g.textAlign = 'center'
  // Capitals and Chinese sit in the middle of the line.
  g.textBaseline = 'alphabetic'
  const cap = g.measureText('H')
  const at: [string, number, number] = [t.text, canvas.width / 2, (canvas.height + cap.actualBoundingBoxAscent - cap.actualBoundingBoxDescent) / 2]
  g.lineJoin = 'round'
  g.lineWidth = 2 * t.outline * px
  g.strokeStyle = colour ? (asTextColour(t.outlineColor) ?? DEFAULT_OUTLINE_COLOUR) : DEFAULT_OUTLINE_COLOUR
  g.fillStyle = colour ? (asTextColour(t.color) ?? DEFAULT_TEXT_COLOUR) : DEFAULT_TEXT_COLOUR
  if (t.outline > 0) g.strokeText(...at)
  g.fillText(...at)
  const path = await call<string>('text_picture_save', { png: canvas.toDataURL('image/png') })
  return { path, width: canvas.width, height: canvas.height }
}

type Placed = Pick<Layer, 'width' | 'height' | 'x' | 'y' | 'size' | 'rotationDeg' | 'ring' | 'ringInner' | 'ringCopies' | 'ringSpanDeg' | 'ringInward' | 'ringCcw'>

/** Where `l`, the picture of `t`, lies on a disc `acrossMm` across. */
export function textPlace(l: Placed, t: DiscText, acrossMm: number): TextPlace {
  if (!l.ring || !l.ringInner) {
    return { sizeMm: (l.size * acrossMm * l.height) / Math.max(l.width, l.height) / lineHeight(t), radiusMm: 0, deg: wrap(l.rotationDeg), inward: false }
  }
  const radiusMm = (l.size * acrossMm * Math.sqrt(l.ringInner)) / 2
  const half = (l.ringSpanDeg || 360) / 2
  return {
    sizeMm: (radiusMm * Math.log(1 / l.ringInner)) / lineHeight(t),
    radiusMm,
    // A ring starts at the bottom and runs clockwise, or the other way for letters facing in.
    deg: wrap(l.rotationDeg + 180 + (l.ringCcw ? -half : half)),
    inward: !!l.ringInward,
  }
}

/** Lay `l`, the picture of `t`, at `p`; its centre, or its arc's, stays where it is. */
export function layText(l: Placed, t: DiscText, p: TextPlace, acrossMm: number): void {
  const highMm = p.sizeMm * lineHeight(t)
  const wideMm = (highMm * l.width) / l.height
  for (const k of ['ringInner', 'ringCopies', 'ringSpanDeg', 'ringInward', 'ringCcw'] as const) delete l[k]
  l.ring = p.radiusMm > 0
  if (!l.ring) {
    l.size = Math.max(wideMm, highMm) / acrossMm
    l.rotationDeg = wrap(p.deg)
    return
  }
  // `RingBand`: a picture's height spans ln(outer / inner) and its width as much of the circle in
  // the same measure, so at the middle radius both come out at their size in mm.
  const span = Math.min(360, (wideMm / p.radiusMm) * (180 / Math.PI))
  l.ringInner = Math.exp(-highMm / p.radiusMm)
  l.ringCopies = 1
  l.ringSpanDeg = span
  if (p.inward) l.ringInward = l.ringCcw = true
  l.size = (2 * p.radiusMm * Math.exp(highMm / (2 * p.radiusMm))) / acrossMm
  l.rotationDeg = wrap(p.deg - 180 + (p.inward ? span : -span) / 2)
}

/** `l` bent along the circle about the disc's centre that it lies on, or straightened where its arc's middle is. */
export function bendText(l: Placed, t: DiscText, arc: boolean, acrossMm: number, midMm: number): void {
  const p = textPlace(l, t, acrossMm)
  if (arc === p.radiusMm > 0) return
  if (arc) {
    const r = Math.hypot(l.x, l.y) * acrossMm
    const deg = r > 0 ? (Math.atan2(l.x, -l.y) * 180) / Math.PI : 0
    l.x = l.y = 0
    layText(l, t, { ...p, radiusMm: r > 5 ? r : midMm, deg, inward: Math.abs(deg) > 90 }, acrossMm)
  } else {
    l.x += (p.radiusMm * Math.sin(rad(p.deg))) / acrossMm
    l.y -= (p.radiusMm * Math.cos(rad(p.deg))) / acrossMm
    layText(l, t, { ...p, radiusMm: 0, deg: p.inward ? p.deg + 180 : p.deg }, acrossMm)
  }
}
