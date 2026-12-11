// A lamp is its values: where it stands and how far the eye is. Names, built-in or the user's,
// are read off those values.
import { DEFAULT_DISTANCE_MM, EYE_OFFSET_FLASH_MM, FLASH_DISTANCE_MM, LAMP_PRESETS, lampMmToCylindrical, type LampPresetId, type Vec3 } from './constants'
import { userLamps } from './userLamps'

export interface Lamp {
  lampMm: Vec3
  distanceMm: number
  eyeOffsetMm?: [number, number]
}

interface Tolerance {
  azimuthDeg: number
  radiusMm: number
  upMm: number
  distanceMm: number
}

/** Close enough to carry the same name. */
export const SAME_LAMP: Tolerance = { azimuthDeg: 0.5, radiusMm: 0.5, upMm: 0.5, distanceMm: 0.5 }

export function lampsNear(a: Lamp, b: Lamp, tol: Tolerance): boolean {
  const p = lampMmToCylindrical(a.lampMm)
  const q = lampMmToCylindrical(b.lampMm)
  const turn = Math.abs(((p.azimuthDeg - q.azimuthDeg + 540) % 360) - 180)
  // Straight overhead, the lamp has no direction to compare.
  const overhead = Math.max(p.radiusMm, q.radiusMm) < tol.radiusMm
  const eo = Math.hypot((a.eyeOffsetMm?.[0] ?? 0) - (b.eyeOffsetMm?.[0] ?? 0), (a.eyeOffsetMm?.[1] ?? 0) - (b.eyeOffsetMm?.[1] ?? 0))
  return (
    (overhead || turn <= tol.azimuthDeg) &&
    Math.abs(p.radiusMm - q.radiusMm) <= tol.radiusMm &&
    Math.abs(p.upMm - q.upMm) <= tol.upMm &&
    Math.abs(a.distanceMm - b.distanceMm) <= tol.distanceMm &&
    eo <= tol.radiusMm
  )
}

export const BUILTIN_LAMP_NAMES: Record<LampPresetId, string> = {
  far: 'holo.lampFar',
  held: 'holo.lampHeld',
  farRight: 'holo.lampFarRight',
  flash: 'holo.lampFlash',
}

/** Every lamp offered by name, built-in first: `name` is an i18n key for those, the user's own words otherwise. */
export function namedLamps(): (Lamp & { id: string; name: string; builtIn: boolean })[] {
  return [
    ...(Object.keys(BUILTIN_LAMP_NAMES) as LampPresetId[]).map((id) => ({
      id,
      name: BUILTIN_LAMP_NAMES[id],
      builtIn: true,
      lampMm: LAMP_PRESETS[id],
      distanceMm: id === 'flash' ? FLASH_DISTANCE_MM : DEFAULT_DISTANCE_MM,
      ...(id === 'flash' ? { eyeOffsetMm: EYE_OFFSET_FLASH_MM } : {}),
    })),
    ...userLamps.value.map((l) => ({ ...l, builtIn: false })),
  ]
}

/** The name `lamp` goes by: a built-in preset, a lamp the user saved, or 'custom'. */
export function lampPresetOf(lamp: Lamp): string {
  return namedLamps().find((l) => lampsNear(l, lamp, SAME_LAMP))?.id ?? 'custom'
}
