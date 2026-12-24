// What an AI assistant can do with the design, one function for each tool of
// `src-tauri/src/mcp_tools.json`. Every change is checked as a design file is, goes in as one
// undo step and shows at once. Nothing here reaches a drive, and nothing here may.
import type { Ref } from 'vue'
import { call } from '../api'
import type { AiTools, Content } from '../mcp'
import { makeLayer } from '../layers'
import { useStudio } from '../stores/studio'
import type { ArtworkAnalysis } from '../types'
import { frameRows, framesOf, isAnimation, setFrames } from './animation'
import { drawDiscText, layText, readDiscText, textPlace, type DiscText, type TextPlace } from './discText'
import { defaultModelMotion } from './motion'
import { DEFAULT_RELIEF, RELIEF_ANGLE, type ReliefLook } from './relief'
import { tiltsAcross, type RenderAsk } from './renders'
import {
  cloneScene,
  DEFAULT_PARALLAX,
  defaultInkStyle,
  defaultObjectPlacement,
  fileBaseName,
  isModel,
  isPicture,
  makeObjectId,
  positionOf,
  removeItem,
  sceneDiscSize,
  validateScene,
  type HoloImage,
  type HoloItem,
  type HoloPosition,
  type HoloScene,
} from './scene'
import { framesIn, openVideo, takeFrames } from './video'

export interface AiDesigner {
  scene: Ref<HoloScene>
  /** No design is open. */
  home: Ref<boolean>
  dirty: Ref<boolean>
  position: Ref<HoloPosition>
  name: () => string
  folder: () => string | null
  radii: () => { inner: number; outer: number }
  readPictures: (files: string[]) => Promise<ArtworkAnalysis[]>
  /** Reads every file a scene names; gives those that cannot be. */
  readFiles: (scene: HoloScene) => Promise<string[]>
  /** The scene in place of the one open, as one step. */
  replace: (scene: HoloScene) => void
  canUndo: () => boolean
  undo: () => void
  start: (name: string, size: 8 | 12) => Promise<void>
  goTo: (positionId: string) => void
  /** Bring the designer into view, unless a job is. */
  show: () => void
  hasDepthModel: () => Promise<boolean>
  makeRelief: (id: string, look: ReliefLook) => Promise<void>
  tiltDeg: (q: HoloPosition) => number
  renders: (q: HoloPosition, ask: RenderAsk) => AsyncGenerator<HTMLCanvasElement>
}

type Args = Record<string, unknown>
const say = (value: unknown): Content[] => [{ type: 'text', text: typeof value === 'string' ? value : JSON.stringify(value) }]
const num = (v: unknown, or: number, lo: number, hi: number) => (typeof v === 'number' && Number.isFinite(v) ? Math.min(hi, Math.max(lo, v)) : or)
const record = (v: unknown): Args => (v && typeof v === 'object' && !Array.isArray(v) ? (v as Args) : {})
const needText = (v: unknown, what: string): string => {
  if (typeof v !== 'string' || !v.trim()) throw `${what} is needed`
  return v
}

/** What a picture is laid on for looking at: a render is clear round the disc. */
const BACKDROP = '#202024'
/** As small as an assistant needs it. */
function jpeg(canvas: HTMLCanvasElement): Content {
  const out = document.createElement('canvas')
  out.width = canvas.width
  out.height = canvas.height
  const g = out.getContext('2d')!
  g.fillStyle = BACKDROP
  g.fillRect(0, 0, out.width, out.height)
  g.drawImage(canvas, 0, 0)
  return { type: 'image', data: out.toDataURL('image/jpeg', 0.9).split(',')[1], mimeType: 'image/jpeg' }
}

const NEW_TEXT: TextPlace = { sizeMm: 6, radiusMm: 0, deg: 0, inward: false }

function placeOf(raw: unknown, was: TextPlace): TextPlace {
  const p = record(raw)
  return {
    sizeMm: num(p.sizeMm, was.sizeMm, 1, 60),
    radiusMm: num(p.radiusMm, was.radiusMm, 0, 60),
    deg: num(p.deg, was.deg, -360, 360),
    inward: typeof p.inward === 'boolean' ? p.inward : was.inward,
  }
}

/** How many of each thing a scene holds, to tell what a check left out. */
function counts(raw: unknown) {
  const positions = (record(raw).positions as Args[] | undefined) ?? []
  const all = (key: string) => positions.flatMap((q) => (Array.isArray(q?.[key]) ? (q[key] as Args[]) : []))
  return { positions: positions.length, items: all('items').length, crops: all('crops').length, frames: all('items').reduce((n, i) => n + (Array.isArray(i?.frames) ? i.frames.length : 0), 0) }
}

/** Checked as a design file is; what a file would silently lose is refused, saying what. */
export function checkedScene(raw: unknown): HoloScene {
  const scene = validateScene(raw)
  const [asked, kept] = [counts(raw), counts(scene)]
  for (const k of Object.keys(asked) as (keyof typeof asked)[]) {
    if (asked[k] !== kept[k]) throw `${asked[k] - kept[k]} of the ${k} cannot be used: each needs an id of its own, and an item or a mask crop needs its kind and path`
  }
  if (scene.positions.length > 24) throw 'A design holds at most 24 view groups'
  for (const q of scene.positions) {
    if (q.spin && q.items.some(isModel)) throw 'A view group with spin holds pictures only'
    for (const i of q.items) {
      if (isPicture(i) && framesOf(i).length > 40) throw 'An animation holds at most 40 frames'
      if (isPicture(i) && framesOf(i).some((f) => !(f.size > 0 && f.size <= 20 && f.stretchX > 0 && f.stretchY > 0))) throw 'size and stretch must be above 0'
    }
  }
  return scene
}

export function createAiTools(d: AiDesigner): AiTools {
  const s = useStudio()
  const text = () => JSON.stringify(cloneScene(d.scene.value))
  function open() {
    if (d.home.value) throw 'No design is open. Start one with new_design, or ask the person to open theirs.'
  }
  function group(id: unknown): HoloPosition {
    if (id == null) return d.position.value
    const q = d.scene.value.positions.find((p) => p.id === id)
    if (!q) throw `No view group ${String(id)}`
    return q
  }
  function find(scene: HoloScene, id: unknown): HoloItem {
    const at = needText(id, 'id')
    const item = positionOf(scene, at)?.items.find((i) => i.id === at)
    if (!item) throw `No item ${at}`
    return item
  }

  /** Make one change: on a copy, checked, its files read, and only then in the design. */
  async function change(edit: (draft: HoloScene) => void): Promise<void> {
    const before = text()
    const draft = JSON.parse(before) as HoloScene
    edit(draft)
    const next = checkedScene(draft)
    // A field of the wrong kind would only fail once solved, in front of the person.
    await call('scene_check', { scene: next })
    const missing = await d.readFiles(next)
    if (missing.length) throw `Cannot be read: ${missing.join(', ')}`
    if (text() !== before) throw 'The person changed the design meanwhile. Read it again and retry.'
    d.replace(next)
    d.show()
  }
  const itemNow = (id: string) => say({ item: find(d.scene.value, id) })

  /** `set` over `item`; what it is and its id are not to be changed, nor what goes with its file. */
  function merge(item: HoloItem, set: unknown) {
    const { id: _i, kind: _k, frames: _f, frameId: _d, text: _t, ...rest } = record(set)
    if (isModel(item) && rest.style) rest.style = { ...item.style, ...record(rest.style) }
    Object.assign(item, rest)
  }

  async function newPicture(path: string, q: HoloPosition): Promise<HoloImage> {
    const [a] = await d.readPictures([path])
    return { ...makeLayer(path, a, !q.items.some(isPicture)), invert: false, kind: 'picture', colour: true }
  }

  async function newItem(a: Args, q: HoloPosition): Promise<HoloItem> {
    if (a.kind === 'text') {
      const words = readDiscText({ outline: 0.1, ...record(a.words) })
      if (!words) throw 'words.text is needed'
      const colour = record(a.set).colour === true
      const drawn = await drawDiscText(words, colour)
      const [read] = await d.readPictures([drawn.path])
      const across = 2 * d.radii().outer
      const place = placeOf(a.place, NEW_TEXT)
      const middle = (d.radii().inner + d.radii().outer) / 2 / across
      const img: HoloImage = { ...makeLayer(drawn.path, read, false), ...drawn, name: words.text, invert: false, pixelated: false, y: place.radiusMm ? 0 : -middle, kind: 'picture', colour, text: words }
      layText(img, words, place, across)
      return img
    }
    const path = needText(a.path, 'path')
    if (a.kind === 'picture') return newPicture(path, q)
    if (a.kind === 'model') {
      return {
        kind: 'model', id: makeObjectId(), path, name: fileBaseName(path), visible: true,
        style: defaultInkStyle(), motion: defaultModelMotion(), mode: 'transform', parallax: DEFAULT_PARALLAX, tiltDeg: 0,
        ...defaultObjectPlacement(s.preset, q.items.filter(isModel).length, sceneDiscSize(d.scene.value)),
      }
    }
    if (a.kind === 'video') {
      if (q.spin) throw 'A view group with spin has no tilt for a video to follow'
      const video = await openVideo(path)
      try {
        const v = record(a.video)
        const startS = num(v.startS, 0, 0, video.durationS)
        const endS = num(v.endS, video.durationS, startS, video.durationS)
        const frames = await takeFrames(video, { startS, endS, frames: num(v.frames, framesIn(endS - startS), 2, 40) }, () => {})
        const img = await newPicture(frames[0].path, q)
        img.name = video.name
        const [lead] = frameRows(img)
        setFrames(img, frames.map((f) => ({ ...lead, ...f, id: crypto.randomUUID() })))
        return img
      } finally {
        video.close()
      }
    }
    throw 'kind is one of picture, video, model, text'
  }

  function askOf(a: Args, px: number, most: number): RenderAsk & { q: HoloPosition; tiltsDeg: number[] } {
    open()
    const q = group(a.group)
    const look = a.look === 'design' ? 'design' : 'simulated'
    const n = Math.round(num(a.frames, 0, 0, most))
    if (look === 'design') {
      if (n) throw 'A sequence is of the simulated disc'
      // The editor draws the group it is on upright.
      if (q.id !== d.position.value.id) d.goTo(q.id)
    }
    const tiltsDeg = n >= 2 ? tiltsAcross(d.tiltDeg(q), n) : [num(a.tiltDeg, 0, -30, 30)]
    return { q, look, px, tiltsDeg }
  }

  const getDesign = (): Content[] => {
    if (d.home.value) return say({ open: false, note: 'No design is open. Start one with new_design, or ask the person to open theirs.' })
    const { inner, outer } = d.radii()
    return say({
      open: true, name: d.name(), folder: d.folder(), unsavedChanges: d.dirty.value,
      ring: { innerMm: Math.round(inner * 10) / 10, outerMm: Math.round(outer * 10) / 10 },
      shownGroup: d.position.value.id, scene: cloneScene(d.scene.value),
    })
  }

  return {
    get_design: async () => getDesign(),
    async get_setup() {
      const p = s.preset
      return say({
        drives: s.drives.map((x) => ({ model: [x.vendor, x.product].filter(Boolean).join(' '), chosen: s.drive?.key === x.key, disc: x.mediaPresent ? { type: x.mediaType, mediaId: x.mediaId, state: x.disc } : null })),
        calibration: p ? { disc: p.brand || p.mediaId || p.stamperCode, media: p.media ?? 'dvd', innerRadiusMm: p.innerRadiusMm, outerRadiusMm: p.outerRadiusMm } : null,
        note: 'Burning is started by the person, in the app.',
      })
    },
    async new_design(a) {
      if (!d.home.value && d.dirty.value) throw 'The design open has unsaved changes. Ask the person to save or close it first.'
      await d.start(typeof a.name === 'string' ? a.name.trim().slice(0, 80) : '', a.discSizeCm === 8 ? 8 : 12)
      d.show()
      return getDesign()
    },
    async add_item(a) {
      open()
      const q = group(a.group)
      const item = await newItem(a, q)
      if (a.kind === 'video' && isPicture(item)) {
        // Every frame is placed alike.
        const { colour: _c, ...set } = record(a.set)
        for (const f of framesOf(item)) Object.assign(f, { ...set, id: f.id, path: f.path })
      } else if (a.kind === 'text') {
        const { x, y } = record(a.set)
        merge(item, { ...(x != null ? { x } : {}), ...(y != null ? { y } : {}) })
      } else {
        merge(item, { ...record(a.set), path: (item as { path: string }).path })
      }
      await change((draft) => {
        const into = draft.positions.find((x) => x.id === q.id)
        if (!into) throw 'That view group is gone'
        into.items.unshift(item)
      })
      return itemNow(item.id)
    },
    async update_item(a) {
      open()
      const now = JSON.parse(JSON.stringify(find(d.scene.value, a.id))) as HoloItem
      const was = JSON.stringify(now)
      if (a.words != null || a.place != null || (isPicture(now) && now.text && 'colour' in record(a.set))) {
        if (!isPicture(now) || !now.text) throw 'words and place are for a text'
        const words = readDiscText({ ...now.text, ...record(a.words) }) as DiscText | undefined
        if (!words) throw 'words.text is needed'
        const across = 2 * d.radii().outer
        const place = placeOf(a.place, textPlace(now, now.text, across))
        const colour = typeof record(a.set).colour === 'boolean' ? (record(a.set).colour as boolean) : now.colour
        const drawn = await drawDiscText(words, colour)
        await d.readPictures([drawn.path])
        // Bent, it goes round the disc's own centre.
        if (place.radiusMm && !now.ring) now.x = now.y = 0
        Object.assign(now, drawn, { name: words.text, text: words, colour })
        layText(now, words, place, across)
      }
      const set = record(a.set)
      if (isPicture(now) && isAnimation(now)) {
        const { path: _p, width: _w, height: _h, colour: _c, tiltDeg, ...alike } = set
        for (const f of framesOf(now)) Object.assign(f, { ...alike, id: f.id })
        if (typeof tiltDeg === 'number') now.tiltDeg = tiltDeg
      } else {
        merge(now, set)
        if (isPicture(now) && typeof set.path === 'string') {
          const [read] = await d.readPictures([set.path])
          Object.assign(now, { width: read.width, height: read.height })
          delete now.text
        }
      }
      await change((draft) => {
        const q = positionOf(draft, now.id)
        const at = q?.items.findIndex((i) => i.id === now.id) ?? -1
        if (!q || at < 0 || JSON.stringify(q.items[at]) !== was) throw 'The person changed this item meanwhile. Read it again and retry.'
        q.items[at] = now
      })
      return itemNow(now.id)
    },
    async remove_items(a) {
      open()
      const ids = Array.isArray(a.ids) ? a.ids : []
      if (!ids.length) throw 'ids is needed'
      await change((draft) => {
        for (const id of ids) removeItem(draft, find(draft, id).id)
      })
      return say(`Removed ${ids.length}.`)
    },
    async set_design(a) {
      open()
      const scene = record(a.scene)
      if (!Array.isArray(scene.positions) || !scene.positions.length) throw 'scene.positions is needed: give the whole scene'
      await change((draft) => {
        for (const k of Object.keys(draft)) Reflect.deleteProperty(draft, k)
        Object.assign(draft, { version: 3, ...scene })
      })
      return getDesign()
    },
    async make_parallax(a) {
      open()
      const item = find(d.scene.value, a.id)
      if (!isPicture(item) || isAnimation(item) || item.text) throw 'Only a still picture can be given depth'
      if (positionOf(d.scene.value, item.id)?.spin) throw 'A view group with spin has no tilt to follow'
      if (!(await d.hasDepthModel())) throw 'The depth model is not installed. Ask the person to select the picture in the app and press the button that gives it depth, which offers to install it.'
      await d.makeRelief(item.id, { angleDeg: num(a.angleDeg, DEFAULT_RELIEF.angleDeg, RELIEF_ANGLE.min, RELIEF_ANGLE.max), focus: num(a.focus, DEFAULT_RELIEF.focus, 0, 1), frames: Math.round(num(a.frames, DEFAULT_RELIEF.frames, 3, 40)) })
      d.show()
      const made = find(d.scene.value, item.id) as HoloImage
      return say({ id: made.id, frames: framesOf(made).length, note: 'It is a grey tilt animation now. Look at it with render and frames.' })
    },
    async undo() {
      open()
      if (!d.canUndo()) throw 'Nothing to undo'
      d.undo()
      d.show()
      return say('Undone.')
    },
    async render(a) {
      const { q, ...ask } = askOf(a, Math.round(num(a.size, 640, 128, 1536)), 8)
      const out: Content[] = []
      let k = 0
      for await (const shot of d.renders(q, ask)) {
        if (ask.tiltsDeg.length > 1) out.push(...say(`Tilt ${ask.tiltsDeg[k].toFixed(1)} degrees`))
        out.push(jpeg(shot))
        k++
      }
      return out
    },
    async export_render(a) {
      const { q, ...ask } = askOf(a, Math.round(num(a.size, 2048, 256, 4096)), 120)
      const files = await saveShots(d.renders(q, ask), null, `${d.name()}-${ask.look}`)
      return say({ files, side: ask.px })
    },
  }
}

/** Write renders as numbered PNG files in a new folder named `name`, in `parent` or the app's own; `each` is told after each. */
export async function saveShots(shots: AsyncGenerator<HTMLCanvasElement>, parent: string | null, name: string, each?: (done: number, folder: string) => void): Promise<string[]> {
  const files: string[] = []
  let dir = ''
  for await (const shot of shots) {
    dir ||= await call<string>('render_folder', { parent, name })
    const path = `${dir}${dir.includes('\\') ? '\\' : '/'}${String(files.length + 1).padStart(4, '0')}.png`
    await call('render_save', { path, png: shot.toDataURL('image/png') })
    files.push(path)
    each?.(files.length, dir)
  }
  return files
}
