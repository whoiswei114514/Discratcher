// A still picture raised into a relief by its depth and turned about the upright as the disc tilts,
// as a transform model is (`disc_core::depth`). How it was made is remembered while the design is open, so
// its angle can still be changed; saved, it is an animation like any other.
import { reactive, ref, shallowRef } from 'vue'
import { call } from '../api'
import { t } from '../i18n'
import type { ArtworkAnalysis } from '../types'
import { frameRows, isAnimation, MAX_ANIMATION_FRAMES, setFrames } from './animation'
import type { HoloImage } from './scene'

export interface ReliefLook {
  /** How far it turns over the tilt, degrees. */
  angleDeg: number
  /** How near the part is that stays in place, 0 to 1. */
  focus: number
  frames: number
}
/** A view for every pose the solve tilts through, as a model has. */
export const DEFAULT_RELIEF: ReliefLook = { angleDeg: 15, focus: 0.5, frames: MAX_ANIMATION_FRAMES }
/** Its most is `depth::MAX_ANGLE_DEG`. */
export const RELIEF_ANGLE = { min: 1, max: 60, step: 1 }
/** Past this what comes into sight and was never pictured is wide enough to look drawn out, degrees. */
export const WIDE_RELIEF_DEG = 30

interface Made extends ReliefLook {
  /** The picture it was made from, kept by the app: the design's own copy goes once unused. */
  source: string
}

/** Another angle is asked for as fast as a slider moves; frames are drawn once it rests, ms. */
const REST_MS = 180

export function useRelief(ctx: {
  find: (id: string) => HoloImage | undefined
  read: (files: string[]) => Promise<ArtworkAnalysis[]>
  /** Called just before the design changes. */
  step: () => void
  failed: (e: unknown) => void
}) {
  /** By the animation's `frameId`, so undoing brings back how the earlier one was made too. */
  const made = reactive(new Map<string, Made>())
  /** What the controls ask of the animation `frameId`, shown until its frames are drawn. */
  const asked = shallowRef<{ id: string; frameId: string; look: ReliefLook } | null>(null)
  const busy = ref(false)

  /** How `img` was made here, if it was. */
  function reliefOf(img: HoloImage): ReliefLook | null {
    if (!isAnimation(img) || !img.frameId) return null
    if (asked.value?.frameId === img.frameId) return asked.value.look
    return made.get(img.frameId) ?? null
  }

  /** Give the picture `id` depth, or give it anew with `look`: a step of its own once the frames are there. */
  async function makeRelief(id: string, look: ReliefLook): Promise<void> {
    const img = ctx.find(id)
    if (!img || img.text) throw t('depth.gone')
    const known = (isAnimation(img) && made.get(img.frameId!)) || null
    if (!known && isAnimation(img)) throw t('depth.gone')
    const { path, frameId } = img
    busy.value = true
    try {
      const relief = { ...look, rotationDeg: img.rotationDeg }
      const drawn = await call<{ source: string; width: number; height: number; frames: string[] }>('relief_frames', { imagePath: known?.source ?? img.path, relief })
      await ctx.read(drawn.frames)
      // The design may have moved on while the frames were drawn.
      const now = ctx.find(id)
      // Saving meanwhile moves an animation's files, but it stays the one it was.
      if (!now || now.frameId !== frameId || (!frameId && now.path !== path)) throw t('depth.gone')
      ctx.step()
      const [lead] = frameRows(now)
      setFrames(now, drawn.frames.map((path) => ({ ...lead, id: crypto.randomUUID(), path, width: drawn.width, height: drawn.height })))
      made.set(now.frameId!, { angleDeg: look.angleDeg, focus: look.focus, frames: look.frames, source: drawn.source })
    } finally {
      busy.value = false
    }
  }

  let timer = 0
  /** Change how the picture `id` was made; the controls show it at once, the frames follow. */
  function changeRelief(id: string, change: Partial<ReliefLook>) {
    const img = ctx.find(id)
    const now = img && reliefOf(img)
    if (!now) return
    const { angleDeg, focus, frames } = now
    asked.value = { id, frameId: img.frameId!, look: { angleDeg, focus, frames, ...change } }
    clearTimeout(timer)
    timer = window.setTimeout(draw, REST_MS)
  }
  async function draw() {
    const mine = asked.value
    if (!mine) return
    // One at a time: what is asked for meanwhile is drawn next.
    if (busy.value) {
      timer = window.setTimeout(draw, REST_MS)
      return
    }
    // Undone or replaced since it was asked: there is nothing left to draw it for.
    const gone = () => ctx.find(mine.id)?.frameId !== mine.frameId
    try {
      if (!gone()) await makeRelief(mine.id, mine.look)
      // A newer ask was about the animation just replaced: it is about this one now.
      const next = ctx.find(mine.id)?.frameId
      if (asked.value !== mine && asked.value?.frameId === mine.frameId && next) asked.value = { ...asked.value, frameId: next }
    } catch (e) {
      if (!gone()) ctx.failed(e)
    }
    if (asked.value === mine) asked.value = null
  }

  return { reliefOf, makeRelief, changeRelief, reliefBusy: busy }
}
