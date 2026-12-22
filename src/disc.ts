import { normalizeCode } from './catalog'
import { isCd } from './etaModel'
import type { DiscGeometryPreset, OpticalDriveInfo } from './types'

/** A burn can go ahead: the disc is blank, or rewritable and erased by the burn itself. */
export const canBurn = (d: OpticalDriveInfo | null | undefined) => !d?.probing && (d?.disc === 'blank' || d?.disc === 'erasable')

/** A calibration was measured on one disc model, named by its MID. Spacing and case are ignored,
 *  as when a calibration is chosen for a disc; an empty value on either side is not a mismatch. */
export function midMismatch(
  expected: string | null | undefined,
  actual: string | null | undefined,
): { expected: string; actual: string } | null {
  const want = normalizeCode(expected ?? '')
  const have = normalizeCode(actual ?? '')
  if (!want || !have || want === have) return null
  return { expected: (expected ?? '').trim(), actual: (actual ?? '').trim() }
}

/** Image size disc-core set for the usable disc matching `preset`, or undefined when none is loaded. */
export const discImageFor = (
  d: OpticalDriveInfo | null | undefined,
  preset: DiscGeometryPreset | null | undefined,
): number | undefined => {
  if (!d || !preset || !canBurn(d) || !d.imageSectors) return undefined
  if (isCd(d) !== (preset.media === 'cd')) return undefined
  return d.imageSectors
}
