// A tilt animation: a picture item with `frames` after its own layer. Every frame is a picture
// placed and toned on its own (`model3d::Frame`), and shows in turn as the disc tilts.
//
// The first frame is the item's own layer, so the item's id cannot also name that frame's row:
// `frameId` does, and an animation always has one. It is the editor's own and is not saved.
import type { Layer } from '../types'
import { tiltOrDefault, transformTiltDeg } from './constants'
import type { HoloImage } from './scene'

/** Frames an animation can hold: one for each pose the solve tilts through (`turntable::TRANSFORM_VIEWS`). */
export const MAX_ANIMATION_FRAMES = 40

export const isAnimation = (i: HoloImage) => !!i.frames?.length

/** The picture's frames in order, its own layer first; a still picture is its own only frame. */
export const framesOf = (i: HoloImage): Layer[] => [i, ...(i.frames ?? [])]

/** Copies of the frames in order, each under its own id: the rows of the list, and what `setFrames` takes. */
export function frameRows(img: HoloImage): Layer[] {
  const {
    kind: _k,
    colour: _c,
    exposure: _e,
    frames,
    tiltDeg: _t,
    frameId,
    multiplex: _m,
    stripWidthMm: _sw,
    suppression: _su,
    spin: _sp,
    colourSolver: _cs,
    deadZoneFill: _dz,
    sourceKey: _sk,
    ...own
  } = img
  return [{ ...own, id: frameId ?? crypto.randomUUID() }, ...(frames ?? []).map((f) => ({ ...f }))]
}

/** Give `img` these frames, in order. With one left it is a still picture again. */
export function setFrames(img: HoloImage, [first, ...rest]: Layer[]) {
  // What a layer leaves out takes its default, so nothing of the old first frame may stay.
  const { id, kind, colour, exposure, tiltDeg, multiplex, stripWidthMm, suppression, spin, colourSolver, deadZoneFill, sourceKey } = img
  for (const k of Object.keys(img)) Reflect.deleteProperty(img, k)
  Object.assign(img, first, { id, kind, colour })
  if (exposure !== undefined) img.exposure = exposure
  if (colourSolver !== undefined) img.colourSolver = colourSolver
  if (deadZoneFill !== undefined) img.deadZoneFill = deadZoneFill
  if (sourceKey !== undefined) img.sourceKey = sourceKey
  if (!rest.length) return
  img.frames = rest
  img.frameId = first.id
  if (tiltDeg !== undefined) img.tiltDeg = tiltDeg
  if (multiplex !== undefined) img.multiplex = multiplex
  if (stripWidthMm !== undefined) img.stripWidthMm = stripWidthMm
  if (suppression !== undefined) img.suppression = suppression
  if (spin !== undefined) img.spin = spin
}

/**
 * The whole animation as one layer: it reads as `lead`, one of its frames, and a change to it
 * changes every frame alike. They move and turn by as much as `lead` does and grow by the same
 * share, keeping their places among themselves; anything else they take as it is set.
 */
export function wholeOf(img: HoloImage, lead: Layer = img): Layer {
  return new Proxy(lead, {
    set(_, key, value) {
      const was = Reflect.get(lead, key)
      for (const f of framesOf(img)) {
        const own = Reflect.get(f, key)
        let next = value
        if (f.id !== lead.id) {
          if (key === 'x' || key === 'y' || key === 'rotationDeg') next = own + value - was
          else if ((key === 'size' || key === 'stretchX' || key === 'stretchY') && was > 0) next = (own * value) / was
        }
        Reflect.set(f, key, next)
      }
      return true
    },
  })
}

// ---- Frames across the tilt. `t` runs 0 to 1 over the sweep, as the preview's does. ----
const LAST_POSE = MAX_ANIMATION_FRAMES - 1

/** Which of `n` frames shows at `t`: each pose shows frame `pose * n / poses` (`turntable::solve_animation`). */
export const frameAt = (t: number, n: number) => Math.min(n - 1, Math.floor((Math.round(t * LAST_POSE) * n) / MAX_ANIMATION_FRAMES))

/** Where in the sweep frame `k` of `n` shows: the middle of its poses. */
export function frameTime(k: number, n: number): number {
  const first = Math.ceil((k * MAX_ANIMATION_FRAMES) / n)
  const last = Math.ceil(((k + 1) * MAX_ANIMATION_FRAMES) / n) - 1
  return Math.round((first + last) / 2) / LAST_POSE
}

/** The tilt frame `k` of an animation shows at, in degrees. */
export const frameTilt = (i: HoloImage, k: number) => transformTiltDeg(tiltOrDefault(i.tiltDeg), frameTime(k, framesOf(i).length))
