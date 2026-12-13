import { readDiscText, type DiscText } from './discText'
import { fileName, readLayer } from '../layers'
import type { ArtworkAnalysis, DiscGeometryPreset, Layer } from '../types'
import {
  DEFAULT_DATA_INNER_MM,
  DEFAULT_DATA_OUTER_MM,
  DEFAULT_OBJECT_DEPTH_MM,
  DEFAULT_OBJECT_SCALE_MM,
  DEFAULT_DISTANCE_MM,
  LAMP_HELD_MM,
  MINI_DISC_THRESHOLD_MM,
  defaultDataOuterMm,
  type DiscSizeCm,
  type Vec3,
} from './constants'
import {
  cloneMotion,
  defaultMotion,
  IDENTITY_MATRIX_STRINGS,
  readMotion,
  VAR_NAME,
  type HoloMotion,
  type MotionVar,
} from './motion'

/**
 * 2: modes moved from positions to models, and positions order their models and pictures.
 * 3: each position holds its models and pictures itself, top first.
 */
export const SCENE_VERSION = 3 as const

/** How a model's views are made: real parallax, or transform animation. */
export type HoloMode = 'real' | 'transform'

export interface HoloInkStyle {
  lines: number
  shading: number
  texture: number
}

export const DEFAULT_INK_STYLE: HoloInkStyle = { lines: 0.85, shading: 0.25, texture: 0.8 }
export const DEFAULT_CROP_DEG = 30
export const DEFAULT_PARALLAX = 2

export function defaultInkStyle(): HoloInkStyle {
  return { ...DEFAULT_INK_STYLE }
}

export type SequenceMultiplex = 'angle' | 'radialStrips' | 'hogelGrid' | 'sectors'
export type PictureColourSolver = 'enhanced' | 'original'
export type DeadZoneFill = 'background' | 'spinFill'

export interface HoloSceneObject {
  kind: 'model'
  id: string
  path: string
  name: string
  visible: boolean
  positionMm: Vec3
  rotationDeg: Vec3
  /** Size along each of the model's own axes, mm. */
  scaleMm: Vec3
  style: HoloInkStyle
  motion: HoloMotion
  mode: HoloMode
  /** Parallax boost in real mode. */
  parallax: number
  /** How far the disc tilts either way in transform mode, degrees; 0 takes the default. */
  tiltDeg: number
  /** Solve this 3D object in colour rather than monochrome parallax. */
  colour?: boolean
  /** Optional external live-link source key (plugin workspace sync). */
  sourceKey?: string
}

/** Which ends of a position's crop axis are kept: the top, the bottom, or both (`model3d::CropSide`). */
export type CropSide = 'both' | 'up' | 'down'
export const CROP_SIDES: readonly CropSide[] = ['up', 'down', 'both']
/** What a crop does to what the crops before it keep: adds its shape, or cuts it out (`model3d::CropMode`). */
export type CropMode = 'add' | 'subtract'
export const CROP_MODES: readonly CropMode[] = ['add', 'subtract']
/** The crop axis's offset turns at most this far either way, degrees. */
export const MAX_CROP_OFFSET_DEG = 180

export type MaskChannel = 'luma' | 'alpha'
export type CropKind = 'sector' | 'polygon' | 'circle' | 'mask'

export interface HoloCropBase {
  id: string
  name: string
  visible: boolean
  mode: CropMode
}

export interface HoloSectorCrop extends HoloCropBase {
  kind: 'sector'
  /** Half-angle kept either side of the crop axis, degrees. */
  deg: number
  side: CropSide
  offsetDeg: number
}

export interface HoloCircleCrop extends HoloCropBase {
  kind: 'circle'
  /** Centre as a share of the disc diameter (`-0.5..0.5`), y down. */
  x: number
  y: number
  /** Diameter as a share of the disc diameter. */
  size: number
  stretchX: number
  stretchY: number
  rotationDeg: number
}

export interface HoloPolygonCrop extends HoloCropBase {
  kind: 'polygon'
  sides: number
  x: number
  y: number
  size: number
  stretchX: number
  stretchY: number
  rotationDeg: number
}

export interface HoloMaskCrop extends HoloCropBase {
  kind: 'mask'
  path: string
  width: number
  height: number
  x: number
  y: number
  size: number
  stretchX: number
  stretchY: number
  rotationDeg: number
  channel: MaskChannel
}

export type HoloCrop = HoloSectorCrop | HoloCircleCrop | HoloPolygonCrop | HoloMaskCrop
export type HoloShapeCrop = HoloCircleCrop | HoloPolygonCrop | HoloMaskCrop

export function makeCropId(): string {
  return `crop-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`
}

export function makeSectorCrop(deg = DEFAULT_CROP_DEG, side: CropSide = 'both', offsetDeg = 0): HoloSectorCrop {
  return { id: makeCropId(), name: '', visible: true, mode: 'add', kind: 'sector', deg, side, offsetDeg }
}

export function makeCircleCrop(): HoloCircleCrop {
  return { id: makeCropId(), name: '', visible: true, mode: 'add', kind: 'circle', x: 0, y: -0.35, size: 0.34, stretchX: 1, stretchY: 1, rotationDeg: 0 }
}

export function makePolygonCrop(sides = 6): HoloPolygonCrop {
  return { id: makeCropId(), name: '', visible: true, mode: 'add', kind: 'polygon', sides: Math.min(12, Math.max(3, Math.round(sides))), x: 0, y: -0.35, size: 0.36, stretchX: 1, stretchY: 1, rotationDeg: 0 }
}

export function makeMaskCrop(file: string, a: ArtworkAnalysis): HoloMaskCrop {
  return {
    id: makeCropId(),
    name: fileName(file),
    visible: true,
    mode: 'add',
    kind: 'mask',
    path: file,
    width: Math.max(1, a.width),
    height: Math.max(1, a.height),
    x: 0,
    y: 0,
    size: 1,
    stretchX: 1,
    stretchY: 1,
    rotationDeg: 0,
    channel: a.hasAlpha ? 'alpha' : 'luma',
  }
}

export function cloneCrop(crop: HoloCrop, freshId = false): HoloCrop {
  return { ...crop, ...(freshId ? { id: makeCropId() } : {}) }
}

/** One way the disc is turned to be looked at, with its own models, pictures, and crops. */
export interface HoloPosition {
  id: string
  name: string
  /** Which angle of the disc is at the top, clockwise in degrees. */
  phiDeg: number
  /**
   * Crop shapes on this position, worked in list order: each adds its shape or cuts it out, so a
   * later one has the last word. The first starts from nothing when it adds and from the whole
   * ring when it cuts; none keeps the whole ring.
   */
  crops: HoloCrop[]
  /** How hard every view is held white rather than sharper and in colour; absent takes each model's mode's default. */
  neutral?: number
  /**
   * Solved for a disc that keeps turning: every cell as it passes `spinLookDeg` of the lamp, so the turn does not
   * matter and `phiDeg` stays 0. Holds pictures only.
   */
  spin?: boolean
  /** Its models and pictures, top first: where two want the same disc, the higher wins. */
  items: HoloItem[]
}

/**
 * A picture placed as on the carve page in its position's own frame: upright with the position at
 * the top (`disc_core::holo::model3d::SceneImage`).
 *
 * `exposure`: for a colour picture, target brightness scale; absent takes `DEFAULT_PICTURE_EXPOSURE`.
 * `frames`: the frames after its own picture; with any it is a grey tilt animation
 * (`animation.ts`), tilting `tiltDeg` either way (absent or 0 takes the default).
 * `text`: the words the app drew the picture from (`discText.ts`).
 */
export type HoloImage = Layer & {
  kind: 'picture'
  colour: boolean
  exposure?: number
  text?: DiscText
  frames?: Layer[]
  tiltDeg?: number
  frameId?: string
  multiplex?: SequenceMultiplex
  stripWidthMm?: number
  suppression?: number
  spin?: boolean
  colourSolver?: PictureColourSolver
  deadZoneFill?: DeadZoneFill
  sourceKey?: string
}

/** What a position shows: a model, or a flat/animated picture. */
export type HoloItem = HoloSceneObject | HoloImage

/** True when an animated picture requests colour, spin, spatial H1/H2, or sector multiplexing. */
export function isAdvancedAnimation(i: HoloImage): boolean {
  return (
    !!i.frames?.length &&
    (!!i.colour ||
      (i.multiplex !== undefined && i.multiplex !== 'angle') ||
      !!i.spin ||
      i.suppression != null ||
      (i.deadZoneFill !== undefined && i.deadZoneFill !== 'background'))
  )
}

/** An item with the id of the position holding it: a read-only view for drawing and picking. */
export type Placed<T> = T & { positionId: string }

export interface HoloScene {
  version: typeof SCENE_VERSION
  /** Disc diameter the design is made for (12 cm standard or 8 cm mini); absent loads as 12 cm. */
  discSizeCm?: DiscSizeCm
  /** Ways the disc is turned to be looked at, each with what it shows. */
  positions: HoloPosition[]
  lampMm?: Vec3
  /** How far the eye is from the disc, mm. With `lampMm`, the lighting the design is solved for. */
  distanceMm?: number
  /** Optional viewer eye XY offset in scene space (mm), e.g. `[0, 70]` for phone flash. */
  eyeOffsetMm?: [number, number]
  /** Write a small high-contrast rim fiducial pointing toward the design lamp azimuth. */
  fiducial?: boolean
  /** A line about the design, saved with it; absent when empty. */
  description?: string
  /** The name the disc shows when it is put in a computer; absent takes the app's own. */
  volumeLabel?: string
  /** Files written in the inner ring (`data_area::DataArea`); absent when the disc is all picture. */
  data?: HoloDataArea
  /**
   * Solve and burn with the dead-zone carriers too (`model3d::Scene::dead_zone_carriers`): an
   * experiment for colour near the dead diameter that changes the codebook for the whole design.
   */
  deadZoneCarriers?: boolean
}

export function sceneDiscSize(scene: Pick<HoloScene, 'discSizeCm'> | null | undefined): DiscSizeCm {
  return scene?.discSizeCm === 8 ? 8 : 12
}

export interface HoloDataArea {
  /** Files and folders by path, not copied into the design: videos are large. */
  sources: { path: string }[]
  /** Where the ring ends, set by hand, mm; absent sizes it to the files. */
  outerMm?: number
}

/** What a disc's name holds at most: a Joliet volume identifier's 16 UCS-2 characters. */
export const MAX_VOLUME_LABEL = 16

/** `raw` as a disc can carry it: characters outside UCS-2, emoji among them, are left out. */
export function asVolumeLabel(raw: unknown): string {
  return typeof raw === 'string' ? raw.replace(/[\p{Cc}\p{Cs}\u{10000}-\u{10ffff}]/gu, '').trim().slice(0, MAX_VOLUME_LABEL).trim() : ''
}

/** The area, or nothing when it holds nothing and asks for no ring. */
export function tidyData(d: HoloDataArea | undefined): HoloDataArea | undefined {
  if (!d || (!d.sources.length && d.outerMm == null)) return undefined
  return { sources: d.sources.map((s) => ({ path: s.path })), ...(d.outerMm != null ? { outerMm: d.outerMm } : {}) }
}

/**
 * Convert a 3D point or direction vector from scene space (+x right, +y up, +z toward viewer)
 * into the disc picture frame used by Rust `design::solve` / `design::render` (+x right, +y DOWN,
 * +z toward viewer).
 *
 * The disc picture frame is y DOWN, so a naive copy mirrors the model; the 3D editor display
 * must match what the burned disc shows. Keep this conversion isolated here (mirroring
 * `disc_core::holo::model3d::scene_to_disc`).
 */
export function sceneToDiscVec3(v: Vec3): Vec3 {
  return [v[0], -v[1], v[2]]
}

/** Viewer eye position in scene space (6 o'clock side, looking down at `tiltDeg`, swaying along x). */
export function viewerEyeSceneMm(distanceMm: number, tiltDeg: number, headXMm: number): Vec3 {
  const a = (tiltDeg * Math.PI) / 180
  return [headXMm, -distanceMm * Math.sin(a), distanceMm * Math.cos(a)]
}

/** Viewer eye position converted into the disc picture frame via `sceneToDiscVec3`. */
export function viewerEyeDiscMm(distanceMm: number, tiltDeg: number, headXMm: number): Vec3 {
  return sceneToDiscVec3(viewerEyeSceneMm(distanceMm, tiltDeg, headXMm))
}

export function discRadiiMm(preset: DiscGeometryPreset | null | undefined, sizeCm?: DiscSizeCm): { inner: number; outer: number } {
  if (sizeCm != null) {
    if (preset && preset.media !== 'cd' && (preset.outerRadiusMm < MINI_DISC_THRESHOLD_MM ? 8 : 12) === sizeCm) {
      return { inner: preset.innerRadiusMm, outer: preset.outerRadiusMm }
    }
    return { inner: DEFAULT_DATA_INNER_MM, outer: defaultDataOuterMm(sizeCm) }
  }
  if (!preset || preset.media === 'cd') {
    return { inner: DEFAULT_DATA_INNER_MM, outer: DEFAULT_DATA_OUTER_MM }
  }
  return { inner: preset.innerRadiusMm, outer: preset.outerRadiusMm }
}

/** Where a new object starts: in the best region, clear of those already there. */
export function defaultObjectPlacement(
  preset: DiscGeometryPreset | null | undefined,
  existingCount = 0,
  sizeCm?: DiscSizeCm,
): Pick<HoloSceneObject, 'positionMm' | 'rotationDeg' | 'scaleMm'> {
  const { inner, outer } = discRadiiMm(preset, sizeCm)
  const rMid = 0.5 * (inner + outer)
  // The first stands at the top, the next at the bottom, then beside them.
  const spots: [number, number][] = [
    [0, rMid],
    [0, -rMid],
    [-16, rMid - 4],
    [16, rMid - 4],
  ]
  const [x, y] = spots[existingCount % spots.length]
  return {
    positionMm: [round1(x), round1(y), DEFAULT_OBJECT_DEPTH_MM],
    rotationDeg: [0, 0, 0],
    scaleMm: [DEFAULT_OBJECT_SCALE_MM, DEFAULT_OBJECT_SCALE_MM, DEFAULT_OBJECT_SCALE_MM],
  }
}

function cloneItem(i: HoloItem): HoloItem {
  if (i.kind === 'picture') return { ...i, ...(i.text ? { text: { ...i.text } } : {}), ...(i.frames ? { frames: i.frames.map((f) => ({ ...f })) } : {}) }
  return {
    ...i,
    positionMm: [...i.positionMm] as Vec3,
    rotationDeg: [...i.rotationDeg] as Vec3,
    scaleMm: [...i.scaleMm] as Vec3,
    style: { ...i.style },
    motion: cloneMotion(i.motion),
  }
}

export function cloneScene(scene: HoloScene): HoloScene {
  return {
    version: SCENE_VERSION,
    discSizeCm: sceneDiscSize(scene),
    ...(scene.lampMm ? { lampMm: [...scene.lampMm] as Vec3 } : {}),
    ...(scene.distanceMm != null ? { distanceMm: scene.distanceMm } : {}),
    ...(scene.eyeOffsetMm ? { eyeOffsetMm: [...scene.eyeOffsetMm] as [number, number] } : {}),
    ...(scene.fiducial ? { fiducial: true } : {}),
    ...(scene.description ? { description: scene.description } : {}),
    ...(scene.volumeLabel ? { volumeLabel: scene.volumeLabel } : {}),
    ...(tidyData(scene.data) ? { data: tidyData(scene.data) } : {}),
    ...(scene.deadZoneCarriers ? { deadZoneCarriers: true } : {}),
    positions: scene.positions.map((p) => ({ ...p, crops: p.crops.map((c) => cloneCrop(c)), items: p.items.map(cloneItem) })),
  }
}

export function emptyScene(discSizeCm: DiscSizeCm = 12): HoloScene {
  return { version: SCENE_VERSION, discSizeCm, positions: [makePosition(0)] }
}

export function makePosition(phiDeg: number, crops: HoloCrop[] = []): HoloPosition {
  return { id: makeObjectId(), name: '', phiDeg, crops: crops.map((c) => cloneCrop(c)), items: [] }
}

export const isModel = (i: HoloItem): i is HoloSceneObject => i.kind === 'model'
export const isPicture = (i: HoloItem): i is HoloImage => i.kind === 'picture'

/** Every position's models, the scene's own objects. */
export const allModels = (scene: HoloScene): HoloSceneObject[] => scene.positions.flatMap((q) => q.items.filter(isModel))
/** Every position's pictures, the scene's own objects. */
export const allPictures = (scene: HoloScene): HoloImage[] => scene.positions.flatMap((q) => q.items.filter(isPicture))
/** Every model, with the position holding it, for drawing. */
export const placedModels = (scene: HoloScene): Placed<HoloSceneObject>[] =>
  scene.positions.flatMap((q) => q.items.filter(isModel).map((o) => ({ ...o, positionId: q.id })))
/** Every picture, with the position holding it, for drawing. */
export const placedPictures = (scene: HoloScene): Placed<HoloImage>[] =>
  scene.positions.flatMap((q) => q.items.filter(isPicture).map((i) => ({ ...i, positionId: q.id })))

/** The position holding the item `id`. */
export const positionOf = (scene: HoloScene, id: string): HoloPosition | undefined => scene.positions.find((q) => q.items.some((i) => i.id === id))

export function findModel(scene: HoloScene, id: string | null | undefined): HoloSceneObject | undefined {
  return id ? allModels(scene).find((o) => o.id === id) : undefined
}

/** Takes the item `id` out of whichever position holds it. */
export function removeItem(scene: HoloScene, id: string): void {
  for (const q of scene.positions) q.items = q.items.filter((i) => i.id !== id)
}

/**
 * Everything in these positions that names a file of the design, by its `path`: models, pictures
 * with the frames after their own, and crop masks. Whatever reads, checks or moves files goes
 * through here, so none is left behind.
 */
export function filesIn(positions: HoloPosition[]): { models: HoloSceneObject[]; pictures: (Layer | HoloMaskCrop)[] } {
  const items = positions.flatMap((q) => q.items)
  return {
    models: items.filter(isModel),
    pictures: [
      ...items.filter(isPicture).flatMap((i) => [i, ...(i.frames ?? [])]),
      ...positions.flatMap((q) => q.crops.filter((c): c is HoloMaskCrop => c.kind === 'mask')),
    ],
  }
}

/** The item under ids of its own, sharing nothing with `item`: a picture's frames get theirs too. */
export function itemUnderNewIds(item: HoloItem): HoloItem {
  const copy = cloneItem(item)
  if (copy.kind === 'model') return { ...copy, id: makeObjectId() }
  const fresh = { ...copy, id: crypto.randomUUID() }
  return copy.frames
    ? { ...fresh, frameId: crypto.randomUUID(), frames: copy.frames.map((f) => ({ ...f, id: crypto.randomUUID() })) }
    : fresh
}

export const wrapDeg = (d: number) => ((Math.round(d * 10) / 10) % 360 + 360) % 360

/**
 * An angle for a new position. Every position has two best regions, opposite each other, so
 * the widest gap is looked for over half a turn, and the side with more room is taken.
 */
export function freePhi(all: HoloPosition[]): number {
  const positions = all.filter((p) => !p.spin)
  const at = positions.map((p) => wrapDeg(p.phiDeg) % 180).sort((a, b) => a - b)
  if (!at.length) return 0
  let best = { gap: -1, mid: 0 }
  at.forEach((a, i) => {
    const gap = (i + 1 < at.length ? at[i + 1] : at[0] + 180) - a
    if (gap > best.gap + 1e-6) best = { gap, mid: a + gap / 2 }
  })
  const room = (d: number) => Math.min(...positions.map((p) => Math.abs(((d - p.phiDeg + 540) % 360) - 180)))
  return wrapDeg(room(best.mid + 180) > room(best.mid) + 1e-6 ? best.mid + 180 : best.mid)
}

export function makeObjectId(): string {
  return `obj-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`
}

export function fileBaseName(path: string): string {
  const file = path.split(/[\\/]/).pop() ?? path
  return file.replace(/\.[^.]+$/, '') || file
}

export function round1(v: number): number {
  return Math.round(v * 10) / 10
}

/** Plain-word depth description for the selected object: 浮出 8 mm / 贴在盘面 / 嵌入 6 mm. */
export function formatDepthWords(
  zMm: number,
  translate: (key: string, params?: Record<string, string | number>) => string,
): string {
  const rounded = Math.round(zMm)
  if (rounded > 0) return translate('holo.depthFloat', { n: rounded })
  if (rounded < 0) return translate('holo.depthSunk', { n: Math.abs(rounded) })
  return translate('holo.depthFlush')
}

function asVec3(raw: unknown, fallback: Vec3): Vec3 {
  if (!Array.isArray(raw) || raw.length !== 3) return [...fallback]
  const out = raw.map((n, i) => (typeof n === 'number' && Number.isFinite(n) ? n : fallback[i]))
  return [out[0], out[1], out[2]]
}

function asStyle(raw: unknown): HoloInkStyle {
  const s = raw && typeof raw === 'object' ? (raw as Record<string, unknown>) : null
  const pick = (k: keyof HoloInkStyle) => {
    const v = s?.[k]
    return typeof v === 'number' && Number.isFinite(v) ? Math.min(1, Math.max(0, v)) : DEFAULT_INK_STYLE[k]
  }
  return { lines: pick('lines'), shading: pick('shading'), texture: pick('texture') }
}

function asSamples(raw: unknown): number[][] | null {
  if (!Array.isArray(raw) || raw.length === 0) return null
  const out: number[][] = []
  for (const row of raw) {
    if (!Array.isArray(row) || row.length !== 16) return null
    if (!row.every((v) => typeof v === 'number' && Number.isFinite(v))) return null
    out.push([...(row as number[])])
  }
  return out
}

function asMotion(raw: unknown): HoloMotion {
  if (!raw || typeof raw !== 'object') return defaultMotion()
  const m = raw as Record<string, unknown>
  const preset = typeof m.preset === 'string' ? m.preset : 'none'
  const matrix =
    Array.isArray(m.matrix) && m.matrix.length === 16 && m.matrix.every((v) => typeof v === 'string')
      ? [...(m.matrix as string[])]
      : null
  const vars: MotionVar[] = Array.isArray(m.vars)
    ? (m.vars as unknown[]).flatMap((v) => {
        const x = v as Record<string, unknown> | null
        return x && typeof x.name === 'string' && VAR_NAME.test(x.name) && typeof x.value === 'number' && Number.isFinite(x.value)
          ? [{ name: x.name, value: x.value }]
          : []
      })
    : []
  const read = readMotion(preset, matrix, vars)
  if (read) return read
  // A custom matrix that no longer evaluates keeps what was solved from it.
  const samples = asSamples(m.samples)
  if (preset === 'custom' && samples) return { preset, matrix: matrix ?? [...IDENTITY_MATRIX_STRINGS], vars, samples }
  return defaultMotion()
}

const asMode = (v: unknown): HoloMode => (v === 'transform' ? 'transform' : 'real')
const asParallax = (v: unknown) => (typeof v === 'number' && Number.isFinite(v) ? Math.min(6, Math.max(1, round1(v))) : DEFAULT_PARALLAX)
const asTilt = (v: unknown) => (typeof v === 'number' && Number.isFinite(v) ? Math.min(30, Math.max(0, v)) : 0)

function asCrop(raw: unknown): HoloCrop | null {
  if (!raw || typeof raw !== 'object') return null
  const c = raw as Record<string, unknown>
  const num = (v: unknown, d: number, lo: number, hi: number) =>
    typeof v === 'number' && Number.isFinite(v) ? Math.min(hi, Math.max(lo, v)) : d
  const id = typeof c.id === 'string' && c.id ? c.id : makeCropId()
  const name = typeof c.name === 'string' ? c.name : ''
  const visible = typeof c.visible === 'boolean' ? c.visible : true
  // A mask saved inverted, from before crops had a mode, cut its shape out.
  const mode: CropMode = c.mode === 'subtract' || (c.kind === 'mask' && c.invert === true) ? 'subtract' : 'add'
  if (c.kind === 'sector') {
    const side: CropSide = CROP_SIDES.includes(c.side as CropSide) ? (c.side as CropSide) : 'both'
    return {
      id,
      name,
      visible,
      mode,
      kind: 'sector',
      deg: num(c.deg, DEFAULT_CROP_DEG, 5, side === 'both' ? 90 : 180),
      side,
      offsetDeg: num(c.offsetDeg, 0, -MAX_CROP_OFFSET_DEG, MAX_CROP_OFFSET_DEG),
    }
  }
  if (c.kind === 'circle') {
    return {
      id,
      name,
      visible,
      mode,
      kind: 'circle',
      x: num(c.x, 0, -1, 1),
      y: num(c.y, -0.35, -1, 1),
      size: num(c.size, 0.34, 0.02, 3),
      stretchX: num(c.stretchX, 1, 0.1, 4),
      stretchY: num(c.stretchY, 1, 0.1, 4),
      rotationDeg: num(c.rotationDeg, 0, -180, 180),
    }
  }
  if (c.kind === 'polygon') {
    return {
      id,
      name,
      visible,
      mode,
      kind: 'polygon',
      sides: Math.round(num(c.sides, 6, 3, 12)),
      x: num(c.x, 0, -1, 1),
      y: num(c.y, -0.35, -1, 1),
      size: num(c.size, 0.36, 0.02, 3),
      stretchX: num(c.stretchX, 1, 0.1, 4),
      stretchY: num(c.stretchY, 1, 0.1, 4),
      rotationDeg: num(c.rotationDeg, 0, -180, 180),
    }
  }
  if (c.kind === 'mask' && typeof c.path === 'string' && c.path.trim()) {
    return {
      id,
      name: name || fileName(c.path),
      visible,
      mode,
      kind: 'mask',
      path: c.path,
      width: Math.round(num(c.width, 1, 1, 65536)),
      height: Math.round(num(c.height, 1, 1, 65536)),
      x: num(c.x, 0, -1, 1),
      y: num(c.y, 0, -1, 1),
      size: num(c.size, 1, 0.02, 3),
      stretchX: num(c.stretchX, 1, 0.1, 4),
      stretchY: num(c.stretchY, 1, 0.1, 4),
      rotationDeg: num(c.rotationDeg, 0, -180, 180),
      channel: c.channel === 'alpha' ? 'alpha' : 'luma',
    }
  }
  return null
}

function asModel(item: unknown): HoloSceneObject | null {
  if (!item || typeof item !== 'object') return null
  const o = item as Record<string, unknown>
  if (typeof o.path !== 'string' || !o.path.trim()) return null
  const scale: Vec3 = [DEFAULT_OBJECT_SCALE_MM, DEFAULT_OBJECT_SCALE_MM, DEFAULT_OBJECT_SCALE_MM]
  return {
    kind: 'model',
    id: typeof o.id === 'string' && o.id ? o.id : makeObjectId(),
    path: o.path,
    name: typeof o.name === 'string' && o.name ? o.name : fileBaseName(o.path),
    visible: typeof o.visible === 'boolean' ? o.visible : true,
    positionMm: asVec3(o.positionMm, [0, -41, DEFAULT_OBJECT_DEPTH_MM]),
    rotationDeg: asVec3(o.rotationDeg, [0, 0, 0]),
    // One size in older files is the same on all three axes.
    scaleMm: (typeof o.scaleMm === 'number' ? asVec3([o.scaleMm, o.scaleMm, o.scaleMm], scale) : asVec3(o.scaleMm, scale)).map((v) => Math.min(200, Math.max(1, v))) as Vec3,
    style: asStyle(o.style),
    motion: asMotion(o.motion),
    mode: asMode(o.mode),
    parallax: asParallax(o.parallax),
    tiltDeg: asTilt(o.tiltDeg),
    ...(typeof o.colour === 'boolean' ? { colour: o.colour } : {}),
    ...(typeof o.sourceKey === 'string' && o.sourceKey ? { sourceKey: o.sourceKey } : {}),
  }
}

const asMultiplex = (v: unknown): SequenceMultiplex | undefined =>
  v === 'angle' || v === 'radialStrips' || v === 'hogelGrid' || v === 'sectors' ? v : undefined

const asColourSolver = (v: unknown): PictureColourSolver | undefined =>
  v === 'enhanced' || v === 'original' ? v : undefined

const asDeadZoneFill = (v: unknown): DeadZoneFill | undefined =>
  v === 'background' || v === 'spinFill' ? v : undefined

function asPicture(item: unknown): HoloImage | null {
  const read = readLayer(item) as (Layer & { positionId?: unknown; text?: unknown }) | null
  if (!read) return null
  // Which position holds it is where it is listed, no longer a field of its own.
  const { positionId: _, text: words, ...l } = read
  const raw = item as Record<string, unknown>
  // Each frame is a picture of its own, placed and toned on its own.
  const frames = Array.isArray(raw.frames) ? raw.frames.map((f) => readLayer(f)).filter((f): f is Layer => !!f) : []
  const text = frames.length ? undefined : readDiscText(words)
  return {
    ...l,
    kind: 'picture',
    colour: !!raw.colour && !text,
    ...(text ? { text } : {}),
    ...(typeof raw.exposure === 'number' && Number.isFinite(raw.exposure) ? { exposure: Math.min(2.0, Math.max(0.1, raw.exposure)) } : {}),
    ...(frames.length ? { frames, frameId: crypto.randomUUID() } : {}),
    ...(typeof raw.tiltDeg === 'number' && raw.tiltDeg > 0 ? { tiltDeg: asTilt(raw.tiltDeg) } : {}),
    ...(asMultiplex(raw.multiplex) && raw.multiplex !== 'angle' ? { multiplex: asMultiplex(raw.multiplex) } : {}),
    ...(typeof raw.stripWidthMm === 'number' && Number.isFinite(raw.stripWidthMm)
      ? { stripWidthMm: Math.min(4.0, Math.max(0.2, raw.stripWidthMm)) }
      : {}),
    ...(typeof raw.suppression === 'number' && Number.isFinite(raw.suppression)
      ? { suppression: Math.min(3.0, Math.max(0, raw.suppression)) }
      : {}),
    ...(raw.spin === true ? { spin: true } : {}),
    ...(asColourSolver(raw.colourSolver) && raw.colourSolver !== 'enhanced' ? { colourSolver: asColourSolver(raw.colourSolver) } : {}),
    ...(asDeadZoneFill(raw.deadZoneFill) && raw.deadZoneFill !== 'background' ? { deadZoneFill: asDeadZoneFill(raw.deadZoneFill) } : {}),
    ...(typeof raw.sourceKey === 'string' && raw.sourceKey ? { sourceKey: raw.sourceKey } : {}),
  }
}

function asLegacySequence(item: unknown): HoloImage | null {
  if (!item || typeof item !== 'object') return null
  const raw = item as Record<string, unknown>
  if (!Array.isArray(raw.frames) || !raw.frames.length || typeof raw.frames[0] !== 'string') return null
  const framePaths = raw.frames.filter((p): p is string => typeof p === 'string' && !!p)
  if (!framePaths.length) return null
  const base = readLayer({ ...raw, path: framePaths[0] }) as (Layer & { positionId?: unknown }) | null
  if (!base) return null
  const { positionId: _, ...l } = base
  const tailFrames: Layer[] = framePaths.slice(1).map((path) => ({
    ...l,
    id: crypto.randomUUID(),
    path,
    name: fileName(path),
  }))
  return {
    ...l,
    kind: 'picture',
    colour: !!raw.colour,
    ...(typeof raw.exposure === 'number' && Number.isFinite(raw.exposure) ? { exposure: Math.min(2.0, Math.max(0.1, raw.exposure)) } : {}),
    ...(tailFrames.length ? { frames: tailFrames, frameId: crypto.randomUUID() } : {}),
    ...(typeof raw.tiltDeg === 'number' && raw.tiltDeg > 0 ? { tiltDeg: asTilt(raw.tiltDeg) } : {}),
    ...(asMultiplex(raw.multiplex) && raw.multiplex !== 'angle' ? { multiplex: asMultiplex(raw.multiplex) } : {}),
    ...(typeof raw.stripWidthMm === 'number' && Number.isFinite(raw.stripWidthMm)
      ? { stripWidthMm: Math.min(4.0, Math.max(0.2, raw.stripWidthMm)) }
      : {}),
    ...(typeof raw.suppression === 'number' && Number.isFinite(raw.suppression)
      ? { suppression: Math.min(3.0, Math.max(0, raw.suppression)) }
      : {}),
    ...(raw.spin === true ? { spin: true } : {}),
    ...(asDeadZoneFill(raw.deadZoneFill) && raw.deadZoneFill !== 'background' ? { deadZoneFill: asDeadZoneFill(raw.deadZoneFill) } : {}),
    ...(typeof raw.sourceKey === 'string' && raw.sourceKey ? { sourceKey: raw.sourceKey } : {}),
  }
}

/**
 * Before version 3 the models and pictures were listed beside the positions, each naming its
 * own, and each position listed their ids top first. Models of a position that is gone belong to
 * the first; pictures of one are gone with it; anything a position's list leaves out goes below.
 */
function migrateItems(rec: Record<string, unknown>, rawPositions: Record<string, unknown>[], positions: HoloPosition[]): void {
  const held = new Map<string, HoloItem[]>(positions.map((q) => [q.id, []]))
  for (const o of Array.isArray(rec.objects) ? rec.objects : []) {
    const m = asModel(o)
    const at = (o as Record<string, unknown>).positionId
    if (m) held.get(typeof at === 'string' && held.has(at) ? at : positions[0].id)!.push(m)
  }
  for (const i of Array.isArray(rec.images) ? rec.images : []) {
    const pic = asPicture(i)
    const at = (i as Record<string, unknown>).positionId
    if (pic && typeof at === 'string' && held.has(at)) held.get(at)!.push(pic)
  }
  positions.forEach((q, k) => {
    const all = held.get(q.id)!
    const order = rawPositions[k]?.order
    const listed = (Array.isArray(order) ? order : []).flatMap((id) => all.filter((x) => x.id === id))
    q.items = [...new Set([...listed, ...all])]
  })
}

/** Parse and validate a scene JSON payload: this version, or an older one brought up to date. */
export function validateScene(raw: unknown): HoloScene {
  if (!raw || typeof raw !== 'object') throw new Error('Invalid scene payload')
  const rec = raw as Record<string, unknown>
  if (rec.version !== 1 && rec.version !== 2 && rec.version !== SCENE_VERSION) {
    throw new Error(`Unsupported scene version: ${String(rec.version)}`)
  }
  const old = rec.version !== SCENE_VERSION
  if (old && !Array.isArray(rec.objects)) throw new Error('Scene objects must be an array')
  const positions: HoloPosition[] = []
  const rawPositions: Record<string, unknown>[] = []
  for (const item of Array.isArray(rec.positions) ? rec.positions : []) {
    const q = item as Record<string, unknown> | null
    if (q && typeof q.id === 'string' && q.id && typeof q.phiDeg === 'number' && Number.isFinite(q.phiDeg)) {
      // No crops keeps the whole ring.
      const raw = Array.isArray(q.crops) ? q.crops : []
      const parsed = raw.map(asCrop).filter((c): c is HoloCrop => c !== null)
      // Before crops had a mode, inverted masks cut wherever they stood; worked in order now, they
      // keep doing so after every shape.
      const legacy = raw.some((c) => (c as Record<string, unknown> | null)?.invert === true && (c as Record<string, unknown>).mode === undefined)
      const crops = legacy ? [...parsed.filter((c) => c.mode === 'add'), ...parsed.filter((c) => c.mode === 'subtract')] : parsed
      const items = old || !Array.isArray(q.items)
        ? []
        : q.items
            .map((i) => {
              const kind = (i as Record<string, unknown> | null)?.kind
              if (kind === 'picture') return asPicture(i)
              if (kind === 'sequence') return asLegacySequence(i)
              return asModel(i)
            })
            .filter((i): i is HoloItem => i !== null)
      positions.push({
        id: q.id,
        name: typeof q.name === 'string' ? q.name : '',
        phiDeg: wrapDeg(q.phiDeg),
        crops,
        ...(typeof q.neutral === 'number' && Number.isFinite(q.neutral) ? { neutral: Math.min(3, Math.max(0, q.neutral)) } : {}),
        ...(q.spin === true ? { spin: true } : {}),
        items: [...new Map(items.map((i) => [i.id, i])).values()],
      })
      rawPositions.push(q)
    }
  }
  // A scene from before there were positions is one, not turned.
  if (!positions.length) positions.push(makePosition(0))
  if (old) migrateItems(rec, rawPositions, positions)
  const discSizeCm: DiscSizeCm = rec.discSizeCm === 8 ? 8 : 12
  const scene: HoloScene = { version: SCENE_VERSION, discSizeCm, positions }
  return {
    ...scene,
    ...(Array.isArray(rec.lampMm) ? { lampMm: asVec3(rec.lampMm, LAMP_HELD_MM) } : {}),
    // A design from before the distance was saved was solved at the usual one.
    distanceMm: typeof rec.distanceMm === 'number' && Number.isFinite(rec.distanceMm) ? Math.round(Math.min(600, Math.max(150, rec.distanceMm))) : DEFAULT_DISTANCE_MM,
    ...(Array.isArray(rec.eyeOffsetMm) && rec.eyeOffsetMm.length >= 2 && Number.isFinite(rec.eyeOffsetMm[0]) && Number.isFinite(rec.eyeOffsetMm[1])
      ? { eyeOffsetMm: [Number(rec.eyeOffsetMm[0]), Number(rec.eyeOffsetMm[1])] as [number, number] }
      : {}),
    ...(rec.fiducial === true ? { fiducial: true } : {}),
    ...(typeof rec.description === 'string' && rec.description.trim() ? { description: rec.description.trim() } : {}),
    ...(rec.deadZoneCarriers === true ? { deadZoneCarriers: true } : {}),
    ...(asVolumeLabel(rec.volumeLabel) ? { volumeLabel: asVolumeLabel(rec.volumeLabel) } : {}),
    ...(asData(rec.data) ? { data: asData(rec.data) } : {}),
  }
}

function asData(raw: unknown): HoloDataArea | undefined {
  const d = raw as Record<string, unknown> | null
  if (!d || typeof d !== 'object') return undefined
  const sources = (Array.isArray(d.sources) ? d.sources : [])
    .map((s) => (s as Record<string, unknown> | null)?.path)
    .filter((p): p is string => typeof p === 'string' && !!p)
    .map((path) => ({ path }))
  const outerMm = typeof d.outerMm === 'number' && Number.isFinite(d.outerMm) ? d.outerMm : undefined
  return tidyData({ sources, outerMm })
}
