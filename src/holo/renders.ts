// Pictures of the disc at any size: to share, to keep, and for an assistant to look at.
import { nextTick, ref, type Ref } from 'vue'
import { call } from '../api'
import { t } from '../i18n'
import type HoloViewport3D from '../components/HoloViewport3D.vue'
import { composeDiscs, THUMB_DISC } from './designThumb'
import type { HoloPosition } from './scene'
import type { SimulatedLook } from './simulatedDisc'

/** The disc as designed, as solved and seen, or both side by side. */
export type RenderLook = 'design' | 'simulated' | 'both'

export interface RenderAsk {
  look: RenderLook
  px: number
  /** The solved disc tilted to each of these, degrees, a picture each; face on when left out. */
  tiltsDeg?: number[]
}

/** The thumbnails the editor draws with are no longer than this, px; a larger render reads the pictures again. */
const THUMBNAIL_EDGE = 1024

/** `n` tilts evenly from one side to the other. */
export const tiltsAcross = (tiltDeg: number, n: number) => Array.from({ length: n }, (_, k) => tiltDeg * ((2 * k) / Math.max(1, n - 1) - 1))

export function useRenders(ctx: {
  viewport: Ref<InstanceType<typeof HoloViewport3D> | null>
  /** What the solved disc is drawn from, once the solve has caught up; null with nothing to solve. */
  solved: (q: HoloPosition) => Promise<SimulatedLook | null>
  /** The files of the pictures drawn. */
  pictures: () => { path: string; width: number; height: number }[]
}) {
  /** Pictures read again at a render's size, by path: drawn in place of their thumbnails. */
  const sharp = ref<Record<string, string>>({})
  /** The editor leaves out what is picked, so that the picture shows the design alone. */
  const rendering = ref(false)

  async function design(px: number): Promise<HTMLCanvasElement> {
    const large = px > THUMBNAIL_EDGE ? new Set(ctx.pictures().filter((i) => Math.max(i.width, i.height) > THUMBNAIL_EDGE).map((i) => i.path)) : new Set<string>()
    rendering.value = true
    try {
      if (large.size) {
        const read = await Promise.all([...large].map(async (path) => [path, await call<string>('picture_url', { imagePath: path, edge: px }).catch(() => '')] as const))
        sharp.value = Object.fromEntries(read.filter(([, url]) => url))
      }
      await nextTick()
      await ctx.viewport.value?.loaded()
      const shot = ctx.viewport.value?.portraits(px, null)
      if (!shot) throw t('render.noView')
      return shot.design
    } finally {
      sharp.value = {}
      rendering.value = false
    }
  }

  /** The pictures asked for, one at a time. */
  async function* renders(q: HoloPosition, ask: RenderAsk): AsyncGenerator<HTMLCanvasElement> {
    const view = ctx.viewport.value
    if (!view?.maxPx()) throw t('render.noView')
    const px = Math.min(ask.px, view.maxPx())
    if (ask.look === 'design') {
      yield await design(px)
      return
    }
    const look = await ctx.solved(q)
    if (!look) throw t('holo.previewEmpty')
    if (ask.look === 'both') {
      const side = Math.round(px * THUMB_DISC)
      const [seen] = view.seenAt(side, look, [0])
      yield composeDiscs(await design(side), seen, px)
      return
    }
    for (const shot of view.seenAt(px, look, ask.tiltsDeg ?? [0])) {
      yield shot
      // A breath for the page between two of many.
      await new Promise((r) => setTimeout(r))
    }
  }

  return { renders, rendering, sharp }
}
