// The decorative disc's pose tuner, switched on in Settings: sliders for where the disc sits on each
// page, how it answers the pointer and how its face is coloured, and poses saved per page
// that replace the built-in ones.
import { reactive, watch } from 'vue'

export interface PoseTune {
  /** Across, as a share of the window's aspect, so it reads like the `aspect * n` poses. */
  xShare: number
  y: number
  scale: number
  tiltX: number
  tiltY: number
  /** How far the pointer leans the disc, radians. */
  lean: number
  /** How fast the disc follows the pointer, per second. */
  follow: number
  /** How far the disc sways by itself while the pointer is away, as a share of the usual. */
  sway: number
  dim: number
  /** Strength of the light effects: rainbow, highlights. */
  fx: number
  /** Turning speed while idle, radians per second. */
  spin: number
  /** Track pitch the rainbow is worked out from, µm: smaller spreads it further. */
  pitch: number
  /** The dye's colour, and how much of it replaces the disc's own. */
  dyeColor: string
  dyeMix: number
}


const SAVED_KEY = 'discratcher.discPoses'
const BACKDROP_KEY = 'discratcher.backdrop'

/** The page background the disc sits on, one per theme, the same on every page. */
export interface Backdrop {
  tint: string
  /** Brightness, times the tint. */
  gain: number
  /** The glow behind the disc. */
  pool: number
}
/** The background each theme starts with: the light page a touch brighter than the tone curve leaves it. */
export const DEFAULT_BACKDROP: Record<'light' | 'dark', Backdrop> = {
  light: { tint: '#ffffff', gain: 1.05, pool: 1 },
  dark: { tint: '#ffffff', gain: 1, pool: 1 },
}

function read<T>(key: string, fallback: T): T {
  try {
    const v = localStorage.getItem(key)
    return v ? (JSON.parse(v) as T) : fallback
  } catch {
    return fallback
  }
}
function write(key: string, value: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(value))
  } catch {
    // Kept for this session only.
  }
}

export const poseTuner = reactive({
  open: false,
  /** The page's pose when tuning began, saved one included; Reset goes back to it. */
  base: null as PoseTune | null,
  tune: null as PoseTune | null,
  /** Poses saved per page, used in place of the built-in ones. */
  saved: read<Record<string, PoseTune>>(SAVED_KEY, {}),
  backdrop: read<Record<'light' | 'dark', Backdrop>>(BACKDROP_KEY, { light: { ...DEFAULT_BACKDROP.light }, dark: { ...DEFAULT_BACKDROP.dark } }),
})

watch(() => poseTuner.saved, (v) => write(SAVED_KEY, v), { deep: true })
watch(() => poseTuner.backdrop, (v) => write(BACKDROP_KEY, v), { deep: true })

/** As the shader takes it: tint times brightness, then the glow. */
export function backdropUniform(b: Backdrop): [number, number, number, number] {
  const [r, g, bl] = hexToRgb(b.tint)
  return [r * b.gain, g * b.gain, bl * b.gain, b.pool]
}

export function savePose(view: string) {
  if (poseTuner.tune) poseTuner.saved[view] = { ...poseTuner.tune }
  poseTuner.base = poseTuner.tune && { ...poseTuner.tune }
}

/** Drops the page's saved pose: the built-in one comes back, and tuning starts again from it. */
export function forgetPose(view: string) {
  delete poseTuner.saved[view]
  poseTuner.tune = null
}

/** The values as they would be written into DiscStage's poseFor. */
export function poseSource(p: PoseTune) {
  const n = (v: number) => Number(v.toFixed(3))
  return `{ x: aspect * ${n(p.xShare)}, y: ${n(p.y)}, scale: ${n(p.scale)}, tiltX: ${n(p.tiltX)}, tiltY: ${n(p.tiltY)}, lean: ${n(p.lean)}, follow: ${n(p.follow)}, sway: ${n(p.sway)}, dim: ${n(p.dim)}, fx: ${n(p.fx)}, spin: ${n(p.spin)}, pitch: ${n(p.pitch)}, dye: '${p.dyeColor}' @ ${n(p.dyeMix)} }`
}

export function hexToRgb(hex: string): [number, number, number] {
  const v = parseInt(hex.replace('#', ''), 16)
  return [((v >> 16) & 255) / 255, ((v >> 8) & 255) / 255, (v & 255) / 255]
}
export function rgbToHex(c: readonly number[]) {
  return `#${c.map((v) => Math.round(Math.min(1, Math.max(0, v)) * 255).toString(16).padStart(2, '0')).join('')}`
}
