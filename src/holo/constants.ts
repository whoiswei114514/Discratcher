/**
 * Single source of truth for hologram viewing geometry and physical disc dimensions.
 * Shared across the 3D editor, usability overlay, preview renderer, and post-burn viewing guide.
 */

/** Channel bit length of the reference DVD, nm: the preview's until a DVD calibration is chosen. */
export const REFERENCE_DVD_BIT_NM = 133.3

export type Vec3 = [number, number, number]

/** How far the lamp can be moved from the disc centre (mm): radius, and height above the disc. */
export const LAMP_REACH_MM = 400
export const LAMP_MIN_UP_MM = 100
export const LAMP_MAX_UP_MM = 800

const round1 = (v: number) => Math.round(v * 10) / 10
const wrapAzimuthDeg = (deg: number) => ((Math.round(deg) % 360) + 360) % 360

/** Convert cylindrical lamp coordinates (radius mm, clockwise azimuth from 12 o'clock deg, height mm) to scene Vec3 (mm). */
export function cylindricalToLampMm(radiusMm: number, azimuthDeg: number, upMm: number): Vec3 {
  const r = Math.min(LAMP_REACH_MM, Math.max(0, radiusMm))
  const rad = (azimuthDeg * Math.PI) / 180
  const z = Math.min(LAMP_MAX_UP_MM, Math.max(LAMP_MIN_UP_MM, Math.round(upMm)))
  return [round1(r * Math.sin(rad)), round1(r * Math.cos(rad)), z]
}

/** Convert scene Vec3 (mm) to cylindrical lamp coordinates (preserving `fallbackAzimuthDeg` at r = 0). */
export function lampMmToCylindrical(
  lampMm: Vec3,
  fallbackAzimuthDeg = 90,
): { radiusMm: number; azimuthDeg: number; upMm: number } {
  const [x, y, z] = lampMm
  const radiusMm = Math.min(LAMP_REACH_MM, round1(Math.hypot(x, y)))
  const azimuthDeg = radiusMm > 0.5 ? wrapAzimuthDeg((Math.atan2(x, y) * 180) / Math.PI) : wrapAzimuthDeg(fallbackAzimuthDeg)
  const upMm = Math.min(LAMP_MAX_UP_MM, Math.max(LAMP_MIN_UP_MM, Math.round(z)))
  return { radiusMm, azimuthDeg, upMm }
}

/** Default fixed phone-flashlight offset from disc centre (scene space: +x right, +y up, +z viewer). */
export const LAMP_RIGHT_CM = 15
export const LAMP_UP_CM = 40
export const LAMP_RIGHT_MM = LAMP_RIGHT_CM * 10
export const LAMP_UP_MM = LAMP_UP_CM * 10

export const LAMP_HELD_MM: Vec3 = cylindricalToLampMm(LAMP_RIGHT_MM, 90, LAMP_UP_MM)
export const LAMP_FAR_MM: Vec3 = cylindricalToLampMm(LAMP_RIGHT_MM, 0, LAMP_UP_MM)
export const LAMP_FAR_RIGHT_MM: Vec3 = cylindricalToLampMm(LAMP_RIGHT_MM, 45, LAMP_UP_MM)
/** Co-located phone flashlight (~7 cm above camera lens at 30 cm viewing distance). */
export const LAMP_FLASH_MM: Vec3 = [0, 70, 300]
export const EYE_OFFSET_FLASH_MM: [number, number] = [0, 70]
export const FLASH_DISTANCE_MM = 300

/** Scene-space Rodrigues tilt axis perpendicular to the lamp azimuth (`turntable::tilted_eye_and_lamp`). */
export function lampTiltAxisScene(lampMm: Vec3): Vec3 {
  const r = Math.hypot(lampMm[0], lampMm[1])
  if (r < 1e-6) return [0, 1, 0]
  const ux = lampMm[0] / r
  const uy = lampMm[1] / r
  return [Math.abs(uy) < 1e-9 ? 0 : -uy, ux, 0]
}

/** The lamp positions offered by name: to the right, above, above right, and phone flash. */
export type LampPresetId = 'held' | 'far' | 'farRight' | 'flash'
export const LAMP_PRESETS: Record<LampPresetId, Vec3> = {
  held: LAMP_HELD_MM,
  far: LAMP_FAR_MM,
  farRight: LAMP_FAR_RIGHT_MM,
  flash: LAMP_FLASH_MM,
}

/** Transform animation: the disc tilts left and right, from -tilt to +tilt as t runs 0 to 1. */
export const DEFAULT_TRANSFORM_TILT_DEG = 3.5
export const MAX_TRANSFORM_TILT_DEG = 30

/** The tilt either way of something that asks for `deg`; absent or 0 takes the default (`turntable::tilt_or_default`). */
export const tiltOrDefault = (deg: number | undefined) => (deg && deg > 0 ? Math.min(MAX_TRANSFORM_TILT_DEG, deg) : DEFAULT_TRANSFORM_TILT_DEG)

/** The disc's tilt, degrees, at animation parameter `t` in [0, 1] (`turntable::transform_tilt_at`). */
export function transformTiltDeg(tiltDeg: number, t: number): number {
  return tiltDeg * (2 * t - 1)
}

export const DEFAULT_DISTANCE_MM = 350
/** Default target brightness scale for colour pictures (`turntable::DEFAULT_PICTURE_EXPOSURE`). */
export const DEFAULT_PICTURE_EXPOSURE = 1
export const DEFAULT_TILT_DEG = 20
/** The disc faces the eye when it is looked at; the editor's camera only starts tilted. */
export const STAGE_TILT_DEG = 0
export const DEFAULT_HEAD_SPAN_MM = 40
export const DEFAULT_VIEWS = 24

/** Nominal optical disc diameter in centimetres: 12 cm standard or 8 cm mini. */
export type DiscSizeCm = 8 | 12

/** Physical 120 mm and 80 mm DVD dimensions (mm). */
export const DISC_PHYSICAL_OUTER_MM = 60
export const MINI_DISC_PHYSICAL_OUTER_MM = 40
/** Data outer radius below this (mm) identifies an 8 cm mini disc rather than a 12 cm one. */
export const MINI_DISC_THRESHOLD_MM = 45
/** Physical disc outer radius (mm) from a data outer radius (mm): 40 mm for 8 cm, 60 mm for 12 cm. */
export function physicalOuterMm(dataOuterMm: number | null | undefined): number {
  return dataOuterMm != null && dataOuterMm < MINI_DISC_THRESHOLD_MM ? MINI_DISC_PHYSICAL_OUTER_MM : DISC_PHYSICAL_OUTER_MM
}
export function physicalOuterOfSize(sizeCm: DiscSizeCm): number {
  return sizeCm === 8 ? MINI_DISC_PHYSICAL_OUTER_MM : DISC_PHYSICAL_OUTER_MM
}
/** The radius at the edges of a design's face-on picture (the viewport's `portraits`), mm. */
export function portraitHalfMm(physicalMm: number): number {
  return physicalMm * 1.02
}
export const PORTRAIT_HALF_MM = portraitHalfMm(DISC_PHYSICAL_OUTER_MM)
export const DISC_HOLE_RADIUS_MM = 7.5
export const DEFAULT_DATA_INNER_MM = 24.173
export const DEFAULT_DATA_OUTER_MM = 57.879
export const MINI_DATA_OUTER_MM = 38.05
export function defaultDataOuterMm(sizeCm: DiscSizeCm): number {
  return sizeCm === 8 ? MINI_DATA_OUTER_MM : DEFAULT_DATA_OUTER_MM
}

/** Default placement for newly added 3D models (mm). */
export const DEFAULT_OBJECT_SCALE_MM = 24
export const DEFAULT_OBJECT_DEPTH_MM = 0

/** Sentinel path resolved by both Rust `model3d` and the browser mock to the bundled star sample. */
export const BUILTIN_SAMPLE_PATH = 'builtin:star'

/** The lamp's row in the object list: selectable and movable, never deleted. */
export const LAMP_ID = 'lamp'
