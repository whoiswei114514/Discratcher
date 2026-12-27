// What an AI assistant can do with the design, one function for each tool of
// `src-tauri/src/mcp_tools.json`. Every change is checked as a design file is, goes in as one
// undo step and shows at once. What reaches beyond the design is in `discTools.ts`.
import type { Ref } from 'vue'
import { call } from '../api'
import { burnSpeeds } from '../disc'
import { t } from '../i18n'
import type { AiTools, Content } from '../mcp'
import { fileName, makeLayer } from '../layers'
import { useStudio } from '../stores/studio'
import type { ArtworkAnalysis } from '../types'
import { frameRows, framesOf, isAnimation, MAX_ANIMATION_FRAMES, setFrames } from './animation'
import { cylindricalToLampMm, LAMP_MAX_UP_MM, LAMP_MIN_UP_MM, LAMP_REACH_MM, lampMmToCylindrical } from './constants'
import { designNameError, joinFolderPath, type DesignFolderState } from './designFolder'
import { drawDiscText, layText, readDiscText, textPlace, type DiscText, type TextPlace } from './discText'
import { lampPresetOf, namedLamps } from './lampMatch'
import { defaultModelMotion, MOTION_PRESET_IDS, readMotion, type MotionVar } from './motion'
import { loadRecents, recentDesigns } from './recents'
import { previewPreset } from './referenceDiscs'
import { DEFAULT_RELIEF, RELIEF_ANGLE, type ReliefLook } from './relief'
import { tiltsAcross, type RenderAsk } from './renders'
import {
  asVolumeLabel,
  cloneCrop,
  cloneScene,
  CROP_MODES,
  CROP_SIDES,
  DEFAULT_PARALLAX,
  defaultInkStyle,
  defaultObjectPlacement,
  fileBaseName,
  freePhi,
  isModel,
  isPicture,
  itemUnderNewIds,
  lightOf,
  makeCircleCrop,
  makeMaskCrop,
  makeObjectId,
  makePolygonCrop,
  makePosition,
  makeSectorCrop,
  positionOf,
  removeItem,
  sceneDiscSize,
  tidyData,
  validateScene,
  wrapDeg,
  type HoloCrop,
  type HoloImage,
  type HoloItem,
  type HoloLight,
  type HoloPosition,
  type HoloScene,
} from './scene'
import type { LocalTemplate } from './templates'
import { drawZones } from './zonesPicture'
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
  /** Where colour works on the disc in use (`colourReachOf`). */
  colourReach: () => [number, number]
  readPictures: (files: string[]) => Promise<ArtworkAnalysis[]>
  /** Reads every file a scene names; gives those that cannot be. */
  readFiles: (scene: HoloScene) => Promise<string[]>
  /** The scene in place of the one open, as one step. */
  replace: (scene: HoloScene) => void
  canUndo: () => boolean
  undo: () => void
  canRedo: () => boolean
  redo: () => void
  /** Files the design opened names that could not be found: it was opened without them. */
  missingFiles: () => string[]
  /** A dialog about saving, leaving or starting a design is waiting for the person. */
  asking: () => boolean
  /** Opens the design in the folder `dir` as the start list does. It tells the person when it cannot; the scene is then still the one before. */
  open: (dir: string) => Promise<void>
  /** Starts a design called `title` from a template on this machine. */
  openTemplate: (name: string, title: string) => Promise<void>
  /** Saves into the folder `dir` as the save button does; false when that failed, which the person is told. */
  save: (dir: string) => Promise<boolean>
  /** The folder new designs are saved in. */
  location: () => Promise<string>
  start: (name: string, size: 8 | 12) => Promise<void>
  goTo: (positionId: string) => void
  /** Bring the designer into view, unless a job is. */
  show: () => void
  /** Why the open design cannot be made into a disc; empty when it can. */
  notBurnable: () => string
  /** The burn page for the open design; nothing is written yet. */
  openBurnPage: () => void
  /** Starts making the open design's image at `path`. */
  exportIso: (path: string) => void
  hasDepthModel: () => Promise<boolean>
  makeRelief: (id: string, look: ReliefLook) => Promise<void>
  tiltDeg: (q: HoloPosition) => number
  renders: (q: HoloPosition, ask: RenderAsk) => AsyncGenerator<HTMLCanvasElement>
}

type Args = Record<string, unknown>
export const say = (value: unknown): Content[] => [{ type: 'text', text: typeof value === 'string' ? value : JSON.stringify(value) }]
const num = (v: unknown, or: number, lo: number, hi: number) => (typeof v === 'number' && Number.isFinite(v) ? Math.min(hi, Math.max(lo, v)) : or)
const record = (v: unknown): Args => (v && typeof v === 'object' && !Array.isArray(v) ? (v as Args) : {})
export const needText = (v: unknown, what: string): string => {
  if (typeof v !== 'string' || !v.trim()) throw `${what} is needed`
  return v
}

/** What a setting may be: a number between two, one of a list, or of a kind. */
type Rule = { from: number; to: number; whole?: true } | readonly unknown[] | 'boolean' | 'string' | 'object' | 'list'
/** `raw` when each of its fields is known and as its rule says, so that nothing is quietly dropped or bent. */
export function checked(raw: unknown, rules: Record<string, Rule>, what: string): Args {
  if (raw == null) return {}
  if (typeof raw !== 'object' || Array.isArray(raw)) throw `${what} is an object`
  for (const [k, v] of Object.entries(raw)) {
    const rule = Object.hasOwn(rules, k) ? rules[k] : null
    if (!rule) throw `${what} has no ${k}. It takes ${Object.keys(rules).join(', ')}`
    if (typeof rule === 'string') {
      if (rule === 'list' ? !Array.isArray(v) : rule === 'object' ? !v || typeof v !== 'object' || Array.isArray(v) : typeof v !== rule) throw `${k} is a ${rule}`
    } else if ('from' in rule) {
      if (typeof v !== 'number' || !(v >= rule.from && v <= rule.to) || (rule.whole && !Number.isInteger(v))) throw `${k} is a ${rule.whole ? 'whole ' : ''}number from ${rule.from} to ${rule.to}`
    } else if (!rule.includes(v)) throw `${k} is one of ${rule.join(', ')}`
  }
  return raw as Args
}
const INDEX: Rule = { from: 0, to: 9999, whole: true }
/** `x` put at `index` of `list`, or at the end. */
const put = <T>(list: T[], x: T, index: unknown) => void list.splice(typeof index === 'number' ? index : list.length, 0, x)

const LIGHT: Record<string, Rule> = {
  preset: 'string',
  azimuthDeg: { from: 0, to: 360 },
  radiusMm: { from: 0, to: LAMP_REACH_MM },
  upMm: { from: LAMP_MIN_UP_MM, to: LAMP_MAX_UP_MM },
  distanceMm: { from: 150, to: 600 },
}
/** The light `raw` asks for, over `now`: a lamp by name, then whatever is given beside it. */
function lightFrom(raw: unknown, now: HoloLight): HoloLight {
  const a = checked(raw, LIGHT, 'light') as { preset?: string; azimuthDeg?: number; radiusMm?: number; upMm?: number; distanceMm?: number }
  const named = a.preset == null ? now : namedLamps().find((l) => l.id === a.preset)
  if (!named) throw `No lamp ${a.preset}. get_setup lists them`
  const at = lampMmToCylindrical(named.lampMm)
  const moved = a.azimuthDeg != null || a.radiusMm != null || a.upMm != null
  return {
    lampMm: moved ? cylindricalToLampMm(a.radiusMm ?? at.radiusMm, a.azimuthDeg ?? at.azimuthDeg, a.upMm ?? at.upMm) : [...named.lampMm],
    distanceMm: Math.round(a.distanceMm ?? named.distanceMm),
  }
}
/** A light in the terms `lightFrom` takes. */
const lightWords = (l: HoloLight) => ({ ...lampMmToCylindrical(l.lampMm), distanceMm: l.distanceMm })

const CROP: Record<string, Rule> = { visible: 'boolean', mode: CROP_MODES }
const CROP_SHAPE: Record<string, Rule> = {
  ...CROP,
  x: { from: -1, to: 1 }, y: { from: -1, to: 1 }, size: { from: 0.02, to: 3 },
  stretchX: { from: 0.1, to: 4 }, stretchY: { from: 0.1, to: 4 }, rotationDeg: { from: -180, to: 180 },
}
const CROP_RULES: Record<HoloCrop['kind'], Record<string, Rule>> = {
  sector: { ...CROP, side: CROP_SIDES, deg: { from: 5, to: 180 }, offsetDeg: { from: -180, to: 180 } },
  circle: CROP_SHAPE,
  polygon: { ...CROP_SHAPE, sides: { from: 3, to: 12, whole: true } },
  mask: { ...CROP_SHAPE, channel: ['luma', 'alpha'] },
}
function setCrop(crop: HoloCrop, raw: unknown) {
  const set = checked(raw, CROP_RULES[crop.kind], `a ${crop.kind} crop`)
  Object.assign(crop, set)
  if (crop.kind !== 'sector' || crop.side !== 'both' || crop.deg <= 90) return
  if (set.deg != null) throw 'deg is at most 90 with side both'
  crop.deg = 90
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
    if (JSON.stringify(next.data) !== JSON.stringify(d.scene.value.data)) await dataRing(next)
    const missing = await d.readFiles(next)
    if (missing.length) throw `Cannot be read: ${missing.join(', ')}`
    if (text() !== before) throw 'The person changed the design meanwhile. Read it again and retry.'
    d.replace(next)
    d.show()
  }
  function findCrop(scene: HoloScene, id: unknown): { q: HoloPosition; crop: HoloCrop } {
    const at = needText(id, 'id')
    for (const q of scene.positions) for (const crop of q.crops) if (crop.id === at) return { q, crop }
    throw `No crop ${at}`
  }
  const groupNow = (id: string) => {
    const { items, ...q } = group(id)
    return { ...q, items: items.map((i) => i.id), ...groupWords(q as HoloPosition) }
  }
  /** The number a view group's tab shows, and the light it is under. */
  const groupWords = (q: HoloPosition) => {
    const light = lightOf(d.scene.value, q)
    return { number: d.scene.value.positions.findIndex((x) => x.id === q.id) + 1, light: { own: !!q.lampMm, preset: lampPresetOf(light), ...lightWords(light) } }
  }
  /** What the files in the inner ring take; a ring that cannot hold them is an error. */
  const dataRing = async (scene: HoloScene) => (scene.data ? call<{ files: number; bytes: number; neededMm: number; outerMm: number } | null>('holo_data_area', { data: scene.data, preset: previewPreset(s.preset, sceneDiscSize(scene)) }) : null)
  /** Another design may take the place of the one open, or be saved: nothing the person has yet to answer is in the way. */
  function free() {
    if (d.asking()) throw 'The person has a dialog open about a design. Ask them to finish with it first.'
  }
  function leave() {
    free()
    if (!d.home.value && d.dirty.value) throw 'The design open has unsaved changes. Ask the person to save or close it first.'
  }

  const itemNow = (id: string) => say({ item: find(d.scene.value, id) })

  /** `set` over `item`; what it is and its id are not to be changed, nor what goes with its file. */
  function merge(item: HoloItem, set: unknown) {
    const { id: _i, kind: _k, frames: _f, frameId: _d, text: _t, ...rest } = record(set)
    if (isModel(item) && rest.mode != null && rest.mode !== 'real' && rest.mode !== 'transform') throw 'mode is one of real, transform'
    if (isModel(item) && rest.motion != null) {
      const m = checked(rest.motion, { preset: MOTION_PRESET_IDS, matrix: 'list', vars: 'list', samples: 'list' }, 'motion')
      const motion = readMotion(String(m.preset), (m.matrix as string[] | undefined) ?? null, (m.vars as MotionVar[] | undefined) ?? [])
      if (!motion) throw 'motion does not work out: check its preset, matrix and vars'
      rest.motion = motion
    }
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

  function groupIn(draft: HoloScene, id: string): HoloPosition {
    const q = draft.positions.find((x) => x.id === id)
    if (!q) throw 'That view group is gone'
    return q
  }

  /** Puts `item` in the view group `id`, on top unless `index` says where. */
  function placeIn(draft: HoloScene, id: string, item: HoloItem, index: unknown) {
    const q = groupIn(draft, id)
    if (q.spin && isPicture(item) && isAnimation(item)) throw 'A view group with spin has no tilt for an animation to follow'
    put(q.items, item, index)
  }

  /** Changes `now`, an item not in the design itself, as `words`, `place`, `frames` and `set` say. */
  async function revise(now: HoloItem, a: Args): Promise<void> {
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
    if (a.frames != null) await reframe(now, a.frames)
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
  }

  /** Gives a picture these frames, in order: its own by id, others read from files and placed as the one before. */
  async function reframe(img: HoloItem, raw: unknown): Promise<void> {
    if (!isPicture(img) || img.text) throw 'frames are for a picture'
    if (positionOf(d.scene.value, img.id)?.spin) throw 'A view group with spin has no tilt for frames to follow'
    if (!Array.isArray(raw) || !raw.length || raw.length > MAX_ANIMATION_FRAMES) throw `frames is a list of 1 to ${MAX_ANIMATION_FRAMES}`
    const rows = frameRows(img)
    const asked = raw.map((f) => checked(f, { id: 'string', path: 'string', set: 'object' }, 'a frame'))
    const paths = [...new Set(asked.flatMap((f) => (typeof f.path === 'string' ? [f.path] : [])))]
    const read = new Map((await d.readPictures(paths)).map((r, k) => [paths[k], r]))
    const next: typeof rows = []
    for (const f of asked) {
      // The first frame is the item's own picture, so it goes by the item's id too.
      const own = f.id == null ? null : f.id === img.id ? rows[0] : rows.find((r) => r.id === f.id)
      if (f.id != null && !own) throw `No frame ${f.id}`
      if (!own && f.path == null) throw 'A frame needs an id or a path'
      const { id: _i, path: _p, width: _w, height: _h, ...set } = record(f.set)
      const file = f.path == null ? {} : { path: f.path as string, name: fileName(f.path as string), width: read.get(f.path as string)!.width, height: read.get(f.path as string)!.height }
      const again = !own || next.some((r) => r.id === own.id)
      next.push({ ...(own ?? next[next.length - 1] ?? rows[0]), ...file, ...set, ...(again ? { id: crypto.randomUUID() } : {}) })
    }
    setFrames(img, next)
  }

  const GROUP: Record<string, Rule> = { phiDeg: { from: -360, to: 360 }, spin: 'boolean', neutral: { from: 0, to: 3 }, light: 'object', sharedLight: 'boolean', index: INDEX }
  /** Changes the view group `q` of `draft` as `a`, already checked, says. */
  function setGroup(draft: HoloScene, q: HoloPosition, a: Args) {
    if (a.spin === true && !q.spin) {
      if (q.items.some((i) => isModel(i) || isAnimation(i))) throw 'A view group with spin holds still pictures only'
      Object.assign(q, { spin: true, phiDeg: 0 })
    } else if (a.spin === false) delete q.spin
    if (a.phiDeg != null) {
      if (q.spin) throw 'A view group with spin has no phiDeg'
      q.phiDeg = wrapDeg(a.phiDeg as number)
    }
    if (a.neutral != null) q.neutral = a.neutral as number
    if (a.light != null && a.sharedLight === true) throw 'Give light or sharedLight, not both'
    if (a.light != null || (a.sharedLight === false && !q.lampMm)) Object.assign(q, lightFrom(a.light, lightOf(draft, q)))
    if (a.sharedLight === true) {
      delete q.lampMm
      delete q.distanceMm
    }
    if (a.index != null) {
      draft.positions = draft.positions.filter((x) => x !== q)
      put(draft.positions, q, a.index)
    }
  }

  async function newMask(path: string): Promise<HoloCrop> {
    const [a] = await d.readPictures([path])
    return makeMaskCrop(path, a)
  }

  function askOf(a: Args, px: number, most: number): RenderAsk & { q: HoloPosition; tiltsDeg: number[] } {
    open()
    const q = group(a.group)
    const zones = a.zones != null
    if (zones && a.look === 'simulated') throw 'zones are drawn over the design look'
    const look = a.look === 'design' || zones ? 'design' : 'simulated'
    const n = Math.round(num(a.frames, 0, 0, most))
    if (look === 'design') {
      if (n || a.turnDeg != null) throw 'frames and turnDeg are for the simulated disc'
      // The editor draws the group it is on upright.
      if (q.id !== d.position.value.id) d.goTo(q.id)
    }
    const tiltsDeg = n >= 2 ? tiltsAcross(d.tiltDeg(q), n) : [num(a.tiltDeg, 0, -30, 30)]
    // Turned by hand it is still under the group's light, as in the app's preview.
    const { turnDeg } = checked({ turnDeg: a.turnDeg ?? 0 }, { turnDeg: { from: -360, to: 360 } }, 'render')
    const turned = turnDeg ? { ...q, spin: false, phiDeg: (q.spin ? 0 : q.phiDeg) + (turnDeg as number) } : q
    return { q: turned, look, px, tiltsDeg }
  }

  const getDesign = async (): Promise<Content[]> => {
    if (d.home.value) return say({ open: false, note: 'No design is open. Start one with new_design, or ask the person to open theirs.' })
    const { outer } = d.radii()
    const data = await dataRing(d.scene.value).catch(() => null)
    const inner = Math.max(d.radii().inner, data?.outerMm ?? 0)
    const missing = d.missingFiles()
    return say({
      open: true, name: d.name(), folder: d.folder(), unsavedChanges: d.dirty.value,
      ring: { innerMm: Math.round(inner * 10) / 10, outerMm: Math.round(outer * 10) / 10 },
      ...(data ? { dataRing: data } : {}),
      ...(missing.length ? { missingFiles: missing, note: 'Opened without these files; saving now leaves them out for good. Tell the person.' } : {}),
      shownGroup: d.position.value.id,
      groups: d.scene.value.positions.map((q) => ({ id: q.id, ...groupWords(q) })),
      scene: cloneScene(d.scene.value),
    })
  }

  return {
    get_design: async () => getDesign(),
    async get_setup() {
      const p = s.preset
      return say({
        drives: s.drives.map((x) => ({ model: [x.vendor, x.product].filter(Boolean).join(' '), chosen: s.drive?.key === x.key, disc: x.mediaPresent ? { type: x.mediaType, mediaId: x.mediaId, state: x.disc, burnSpeeds: burnSpeeds(x) } : null })),
        calibration: p ? { id: p.id, disc: p.brand || p.mediaId || p.stamperCode, media: p.media ?? 'dvd', innerRadiusMm: p.innerRadiusMm, outerRadiusMm: p.outerRadiusMm } : null,
        lamps: namedLamps().map((l) => ({ preset: l.id, name: l.builtIn ? t(l.name) : l.name, ...lightWords(l) })),
      })
    },
    async new_design(a) {
      leave()
      await d.start(typeof a.name === 'string' ? a.name.trim().slice(0, 80) : '', a.discSizeCm === 8 ? 8 : 12)
      d.show()
      return getDesign()
    },
    async add_item(a) {
      open()
      const q = group(a.group)
      const { index } = checked({ index: a.index ?? 0 }, { index: INDEX }, 'add_item')
      if (a.copyOf != null) {
        const from = find(d.scene.value, a.copyOf)
        const home = positionOf(d.scene.value, from.id)!
        const to = a.group == null ? home : q
        const copy = itemUnderNewIds(from)
        await revise(copy, a)
        await change((draft) => placeIn(draft, to.id, copy, a.index ?? (to === home ? to.items.findIndex((i) => i.id === from.id) : 0)))
        return itemNow(copy.id)
      }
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
      await change((draft) => placeIn(draft, q.id, item, index))
      return itemNow(item.id)
    },
    async update_item(a) {
      open()
      const now = JSON.parse(JSON.stringify(find(d.scene.value, a.id))) as HoloItem
      const was = JSON.stringify(now)
      await revise(now, a)
      if (a.index != null) checked({ index: a.index }, { index: INDEX }, 'update_item')
      const to = a.group == null ? null : group(a.group).id
      await change((draft) => {
        const q = positionOf(draft, now.id)
        const at = q?.items.findIndex((i) => i.id === now.id) ?? -1
        if (!q || at < 0 || JSON.stringify(q.items[at]) !== was) throw 'The person changed this item meanwhile. Read it again and retry.'
        if (to == null && a.index == null) {
          q.items[at] = now
          return
        }
        q.items.splice(at, 1)
        placeIn(draft, to ?? q.id, now, a.index ?? (to == null || to === q.id ? at : 0))
      })
      return itemNow(now.id)
    },
    async remove_items(a) {
      open()
      const ids = Array.isArray(a.ids) ? a.ids : []
      if (!ids.length) throw 'ids is needed'
      await change((draft) => {
        for (const id of ids) {
          if (draft.positions.some((q) => q.id === id)) {
            if (draft.positions.length < 2) throw 'A design keeps at least one view group'
            draft.positions = draft.positions.filter((q) => q.id !== id)
          } else if (draft.positions.some((q) => q.crops.some((c) => c.id === id))) {
            for (const q of draft.positions) q.crops = q.crops.filter((c) => c.id !== id)
          } else removeItem(draft, find(draft, id).id)
        }
      })
      return say(`Removed ${ids.length}.`)
    },
    async add_group(a) {
      open()
      const { copyOf, ...set } = checked(a, { ...GROUP, copyOf: 'string' }, 'add_group')
      const from = copyOf == null ? null : group(copyOf)
      const q = makePosition(freePhi(d.scene.value.positions))
      await change((draft) => {
        if (from) {
          const src = groupIn(draft, from.id)
          Object.assign(q, { ...src, id: q.id, phiDeg: src.spin ? 0 : q.phiDeg, crops: src.crops.map((c) => cloneCrop(c, true)), items: src.items.map(itemUnderNewIds) })
          put(draft.positions, q, draft.positions.indexOf(src) + 1)
        } else draft.positions.push(q)
        setGroup(draft, q, set)
      })
      d.goTo(q.id)
      return say({ group: groupNow(q.id) })
    },
    async update_group(a) {
      open()
      const { id, ...set } = checked(a, { ...GROUP, id: 'string' }, 'update_group')
      const at = group(needText(id, 'id')).id
      await change((draft) => setGroup(draft, groupIn(draft, at), set))
      // Seen as it now stands: its turn may be another.
      d.goTo(at)
      return say({ group: groupNow(at) })
    },
    async add_crop(a) {
      open()
      const { copyOf, kind, path, set, index } = checked(a, { group: 'string', copyOf: 'string', kind: Object.keys(CROP_RULES), path: 'string', set: 'object', index: INDEX }, 'add_crop')
      let to = group(a.group)
      let at = index
      let crop: HoloCrop
      if (copyOf != null) {
        const from = findCrop(d.scene.value, copyOf)
        if (a.group == null) to = from.q
        if (to === from.q) at ??= to.crops.indexOf(from.crop) + 1
        crop = cloneCrop(from.crop, true)
      } else if (kind === 'mask') crop = await newMask(needText(path, 'path'))
      else if (kind) crop = kind === 'sector' ? makeSectorCrop() : kind === 'circle' ? makeCircleCrop() : makePolygonCrop()
      else throw 'kind or copyOf is needed'
      setCrop(crop, set)
      await change((draft) => put(groupIn(draft, to.id).crops, crop, at))
      d.goTo(to.id)
      return say({ crop: findCrop(d.scene.value, crop.id).crop })
    },
    async update_crop(a) {
      open()
      const { id, path, set, index } = checked(a, { id: 'string', path: 'string', set: 'object', index: INDEX }, 'update_crop')
      const now = findCrop(d.scene.value, id)
      if (path != null && now.crop.kind !== 'mask') throw 'path is for a mask'
      const fresh = path == null ? null : await newMask(needText(path, 'path'))
      await change((draft) => {
        const { q, crop } = findCrop(draft, id)
        if (fresh?.kind === 'mask') Object.assign(crop, { path: fresh.path, name: fresh.name, width: fresh.width, height: fresh.height, channel: fresh.channel })
        setCrop(crop, set)
        if (index == null) return
        q.crops = q.crops.filter((c) => c !== crop)
        put(q.crops, crop, index)
      })
      d.goTo(now.q.id)
      return say({ crop: findCrop(d.scene.value, id).crop })
    },
    async update_design(a) {
      open()
      const set = checked(a, { description: 'string', volumeLabel: 'string', discSizeCm: [8, 12], deadZoneCarriers: 'boolean', light: 'object', data: 'object' }, 'update_design')
      const data = checked(set.data, { paths: 'list', outerMm: { from: 0, to: Math.floor(d.radii().outer - 2) } }, 'data')
      const paths = data.paths as unknown[] | undefined
      if (paths?.some((p) => typeof p !== 'string' || !/^(\/|\\\\|[a-z]:[\\/])/i.test(p))) throw 'data.paths are absolute paths'
      const label = (set.volumeLabel as string | undefined)?.trim()
      if (label != null && asVolumeLabel(label) !== label) throw 'volumeLabel is at most 16 characters, without emoji'
      const description = (set.description as string | undefined)?.trim()
      if (description != null && description.length > 200) throw 'description is at most 200 characters'
      await change((draft) => {
        if (description != null) draft.description = description
        if (label != null) draft.volumeLabel = label
        if (set.discSizeCm != null) draft.discSizeCm = set.discSizeCm as 8 | 12
        if (set.deadZoneCarriers != null) draft.deadZoneCarriers = set.deadZoneCarriers as boolean
        if (set.light != null) Object.assign(draft, lightFrom(set.light, lightOf(draft, makePosition(0))))
        if (set.data != null) {
          const outerMm = data.outerMm === 0 ? undefined : ((data.outerMm as number | undefined) ?? draft.data?.outerMm)
          draft.data = tidyData({ sources: paths ? [...new Set(paths as string[])].map((path) => ({ path })) : (draft.data?.sources ?? []), outerMm })
        }
      })
      return getDesign()
    },
    async set_design(a) {
      open()
      const scene = record(a.scene)
      if (!Array.isArray(scene.positions) || !scene.positions.length) throw 'scene.positions is needed: give the whole scene'
      // Every tool goes by id, so none may name two things.
      const ids = scene.positions.flatMap((q) => [record(q), ...[record(q).items, record(q).crops].flatMap((l) => (Array.isArray(l) ? l.map(record) : []))].map((x) => x.id))
      if (new Set(ids).size !== ids.length) throw 'Every view group, item and crop needs an id of its own, across the whole design'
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
    async redo() {
      open()
      if (!d.canRedo()) throw 'Nothing to redo'
      d.redo()
      d.show()
      return say('Redone.')
    },
    async list_designs() {
      await loadRecents()
      const templates = await call<LocalTemplate[]>('design_templates').catch(() => [])
      return say({
        recent: recentDesigns.value.map((r) => ({ dir: r.dir, name: fileName(r.dir), openedAt: new Date(r.openedMs).toISOString(), found: r.found })),
        templates: templates.map((x) => ({ template: x.name, name: x.source?.name ?? x.name, description: x.description ?? undefined })),
        openNow: d.home.value ? null : d.folder(),
      })
    },
    async open_design(a) {
      const { dir, template } = checked(a, { dir: 'string', template: 'string' }, 'open_design')
      if ((dir == null) === (template == null)) throw 'Give dir or template, from list_designs'
      leave()
      if (template != null) {
        const known = (await call<LocalTemplate[]>('design_templates')).find((x) => x.name === template)
        if (!known) throw 'No such template. list_designs gives them'
        leave()
        await d.openTemplate(known.name, known.source?.name ?? known.name)
      } else {
        // Only what the person has opened or saved here, not any folder on the computer.
        await loadRecents()
        const known = recentDesigns.value.find((r) => r.dir === dir)
        if (!known) throw 'Not one of the recent designs. list_designs gives them; any other the person has to open.'
        if (!known.found) throw 'That design has been moved or deleted. Ask the person to find it on the start list.'
        leave()
        const was = d.scene.value
        await d.open(known.dir)
        if (d.scene.value === was) throw 'The design could not be opened. Discratcher shows the person why.'
      }
      d.show()
      return getDesign()
    },
    async save_design(a) {
      open()
      free()
      const { name } = checked(a, { name: 'string' }, 'save_design')
      const [folder, wanted] = [d.folder(), (name as string | undefined)?.trim()]
      let dir = folder
      if (!folder || (wanted != null && wanted !== d.name())) {
        // A folder of its own, as the save dialog makes; what is already there is never written over.
        const called = wanted ?? d.name()
        const wrong = designNameError(called)
        if (wrong) throw wrong
        const location = await d.location()
        if (!location) throw 'There is no folder to save in yet. Ask the person to save it once.'
        dir = joinFolderPath(location, called)
        const there = await call<DesignFolderState>('design_folder_state', { dir })
        if (there !== 'missing' && there !== 'empty') throw `${dir} is already there. Give another name.`
        free()
      }
      if (!(await d.save(dir!))) throw 'The design could not be saved. Discratcher shows the person why.'
      return say({ saved: true, name: d.name(), folder: d.folder() })
    },
    async render(a) {
      const zones = checked({ zones: a.zones ?? 'depth' }, { zones: ['depth', 'colour'] }, 'render').zones as 'depth' | 'colour'
      const { q, ...ask } = askOf(a, Math.round(num(a.size, 640, 128, 1536)), 8)
      const out: Content[] = []
      let k = 0
      for await (const shot of d.renders(q, ask)) {
        if (ask.tiltsDeg.length > 1) out.push(...say(`Tilt ${ask.tiltsDeg[k].toFixed(1)} degrees`))
        if (a.zones != null) {
          const data = await dataRing(d.scene.value).catch(() => null)
          const { inner, outer } = d.radii()
          drawZones(shot, { kind: zones, light: lightOf(d.scene.value, q), innerMm: Math.max(inner, data?.outerMm ?? 0), outerMm: outer, spin: !!q.spin, colourReach: d.colourReach() })
        }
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
