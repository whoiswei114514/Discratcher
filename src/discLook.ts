import type { PresetLook } from './types'

export interface DiscLook {
  /** What the renderer tints the disc with: it is met twice, going in and coming back. */
  dye: [number, number, number]
  /** The colour the disc reads as, 0 to 1 per channel. */
  tint: [number, number, number]
  /** The colour is the disc's own, given with the calibration, not one made up from its code. */
  chosen: boolean
  pitch: number
  seed: number
  /** Etched round the hub, the way the real code is. */
  code: string
}

/** Recording dyes as they read on real discs. */
const DYES: [number, number, number][] = [
  [0.7, 0.62, 0.8], // violet
  [0.52, 0.66, 0.86], // azo blue
  [0.5, 0.78, 0.72], // cyan-green
  [0.84, 0.74, 0.5], // gold
  [0.84, 0.56, 0.72], // magenta
  [0.72, 0.74, 0.78], // silver
]
const DEFAULT_CODE = 'DSCRTCHR-DVDR47-0001 L1'

/** A colour as a calibration stores it, or null for anything else. */
export function parseDiscColor(text: string | undefined): [number, number, number] | null {
  const m = /^#([0-9a-f]{6})$/i.exec(text ?? '')
  if (!m) return null
  const n = Number.parseInt(m[1], 16)
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((c) => c / 255) as [number, number, number]
}

function hash(text: string) {
  let h = 2166136261
  for (const c of text) h = Math.imul(h ^ c.codePointAt(0)!, 16777619)
  return h >>> 0
}

/** The same disc always looks the same, and a different disc looks different. A disc
 *  given a colour wears it; any other takes one of the dyes by its code. */
export function lookOf(preset: PresetLook | null): DiscLook {
  if (!preset) return { dye: DYES[0], tint: DYES[0], chosen: false, pitch: 0.74, seed: 0.3, code: DEFAULT_CODE }
  const h = hash(preset.mediaId || preset.stamperCode)
  const chosen = parseDiscColor(preset.color)
  // Met twice and shown through the screen's gamma, a dye d reads as about d^(2/2.2).
  const dye = chosen ? (chosen.map((c) => c ** 1.1) as [number, number, number]) : DYES[h % DYES.length]
  return {
    dye,
    tint: chosen ?? dye,
    chosen: !!chosen,
    pitch: preset.basePitchUm,
    seed: ((h >>> 16) % 1000) / 1000,
    code: preset.stamperCode || preset.mediaId || DEFAULT_CODE,
  }
}
