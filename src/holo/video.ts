// Frames taken from a video for a tilt animation. The page plays the file and draws it at each
// moment, so what the system can play is what can be added; nothing else has to be installed.
import { call } from '../api'
import { t } from '../i18n'
import { fileName } from '../layers'
import { MAX_ANIMATION_FRAMES } from './animation'

/** Which part of a video becomes frames, and how many. */
export interface VideoClip {
  startS: number
  endS: number
  frames: number
}

export interface OpenVideo {
  el: HTMLVideoElement
  name: string
  durationS: number
  /** Frees the file; the element shows nothing after. */
  close: () => void
}

const KINDS: Record<string, string> = { mp4: 'video/mp4', m4v: 'video/mp4', mov: 'video/quicktime', webm: 'video/webm' }
export const VIDEO_EXT_RE = /\.(mp4|m4v|mov|webm)$/i
/** Long enough for a large file on a slow disk, ms. */
const OPEN_WAIT_MS = 20000
const SEEK_WAIT_MS = 10000
/** How long a sought frame is given to reach the element, ms, where the page cannot be told. */
const SHOWN_WAIT_MS = 200
/** A frame's long edge, px: past the disc's cells, more shows nothing. */
const FRAME_EDGE = 1024
/** Without its real rate, frames no closer than these are taken for different ones. */
const FRAMES_A_SECOND = 24
/** No clip is shorter, s. */
export const MIN_CLIP_S = 0.1

/** Settles with `event`, or fails with the video's error or after `ms`. */
function heard(el: HTMLVideoElement, event: string, ms: number): Promise<void> {
  return new Promise((resolve, reject) => {
    const done = (then: () => void) => () => {
      clearTimeout(timer)
      el.removeEventListener(event, ok)
      el.removeEventListener('error', bad)
      then()
    }
    const ok = done(resolve)
    const bad = done(() => reject(t('video.unreadable')))
    const timer = setTimeout(bad, ms)
    el.addEventListener(event, ok)
    el.addEventListener('error', bad)
  })
}

/** Keeps `el` on the page, out of sight: WebKit does not seek a video that is off it. */
export function park(el: HTMLVideoElement) {
  el.style.cssText = 'position:fixed;left:0;top:0;width:2px;height:2px;opacity:0.01;pointer-events:none'
  document.body.append(el)
}

export async function openVideo(path: string): Promise<OpenVideo> {
  const bytes = await call<ArrayBuffer>('read_video', { path })
  const url = URL.createObjectURL(new Blob([bytes], { type: KINDS[path.split('.').pop()?.toLowerCase() ?? ''] ?? 'video/mp4' }))
  const el = document.createElement('video')
  el.muted = true
  el.playsInline = true
  el.preload = 'auto'
  const close = () => {
    el.remove()
    el.removeAttribute('src')
    el.load()
    URL.revokeObjectURL(url)
  }
  park(el)
  try {
    const loaded = heard(el, 'loadeddata', OPEN_WAIT_MS)
    el.src = url
    el.load()
    await loaded
    if (!Number.isFinite(el.duration)) {
      // A recording streamed to a file does not say how long it is until its end is looked for.
      const sought = heard(el, 'seeked', SEEK_WAIT_MS)
      el.currentTime = 1e7
      await sought
    }
    const durationS = Number.isFinite(el.duration) ? el.duration : el.currentTime
    if (!el.videoWidth || !(durationS > 0)) throw t('video.unreadable')
    return { el, name: fileName(path), durationS, close }
  } catch (e) {
    close()
    throw e
  }
}

/** A frame for every pose the solve tilts through, or as many as `seconds` of video hold. */
export const framesIn = (seconds: number) => Math.min(MAX_ANIMATION_FRAMES, Math.max(2, Math.floor(seconds * FRAMES_A_SECOND)))

/** Show the moment `at`; resolves once it can be drawn. */
export async function seek(el: HTMLVideoElement, at: number): Promise<void> {
  if (Math.abs(el.currentTime - at) < 1e-3 && !el.seeking && el.readyState >= 2) return
  const shown = new Promise<void>((done) => {
    const timer = setTimeout(done, SEEK_WAIT_MS)
    const finish = () => {
      clearTimeout(timer)
      done()
    }
    if (el.requestVideoFrameCallback) el.requestVideoFrameCallback(finish)
    // An element that is off the page may never be told: a moment after the seek is then enough.
    el.addEventListener('seeked', () => setTimeout(finish, SHOWN_WAIT_MS), { once: true })
  })
  const sought = heard(el, 'seeked', SEEK_WAIT_MS)
  el.currentTime = at
  await sought
  await shown
}

export interface VideoFrame { path: string; width: number; height: number }

/** The clip's frames in order, each saved as a picture. `going` is told after each and stops it by throwing. */
export async function takeFrames(v: OpenVideo, clip: VideoClip, going: (done: number, of: number) => void): Promise<VideoFrame[]> {
  const n = Math.min(MAX_ANIMATION_FRAMES, Math.max(2, Math.round(clip.frames)))
  const from = Math.min(Math.max(0, clip.startS), Math.max(0, v.durationS - MIN_CLIP_S))
  const to = Math.min(v.durationS, Math.max(from + MIN_CLIP_S, clip.endS))
  const { videoWidth: w, videoHeight: h } = v.el
  const k = Math.min(1, FRAME_EDGE / Math.max(w, h))
  const canvas = document.createElement('canvas')
  canvas.width = Math.max(1, Math.round(w * k))
  canvas.height = Math.max(1, Math.round(h * k))
  const g = canvas.getContext('2d')!
  g.imageSmoothingQuality = 'high'
  park(v.el)
  const out: VideoFrame[] = []
  for (let i = 0; i < n; i++) {
    // The middle of each frame's share, so the last one stops short of the end, where some files have nothing.
    await seek(v.el, from + ((to - from) * (i + 0.5)) / n)
    g.drawImage(v.el, 0, 0, canvas.width, canvas.height)
    const path = await call<string>('frame_save', { picture: canvas.toDataURL('image/jpeg', 0.92) })
    out.push({ path, width: canvas.width, height: canvas.height })
    going(i + 1, n)
  }
  return out
}
