// The disc a design is previewed on before a calibration made for its size is chosen.
import { sizeCm } from '../catalog'
import type { DiscGeometryPreset } from '../types'
import { DEFAULT_DATA_INNER_MM, DEFAULT_DATA_OUTER_MM, MINI_DATA_OUTER_MM, REFERENCE_DVD_BIT_NM, type DiscSizeCm } from './constants'

const REFERENCE_DVD: DiscGeometryPreset = {
  id: 'preview-reference',
  driveModel: '',
  mediaId: '',
  stamperCode: '',
  totalSectors: 2295104,
  channelBitLengthNm: REFERENCE_DVD_BIT_NM,
  innerRadiusMm: DEFAULT_DATA_INNER_MM,
  outerRadiusMm: DEFAULT_DATA_OUTER_MM,
  pitchLinear: 0,
  pitchQuadratic: 0,
  pitchCubic: 0,
  basePitchUm: 0.74,
  rmsResidualDeg: 0,
  measuredSpanMm: [25.3, 56.9],
  createdAt: '',
  media: 'dvd',
}

const REFERENCE_MINI_DVD: DiscGeometryPreset = {
  ...REFERENCE_DVD,
  id: 'preview-reference-8cm',
  totalSectors: 713936,
  outerRadiusMm: MINI_DATA_OUTER_MM,
  measuredSpanMm: [25.3, 37.5],
}

/** `preset` when a design of this size can be burned with it, else the reference disc of that size. */
export function previewPreset(preset: DiscGeometryPreset | null | undefined, designCm: DiscSizeCm): DiscGeometryPreset {
  if (preset && sizeCm(preset) === designCm) return preset
  return designCm === 8 ? REFERENCE_MINI_DVD : REFERENCE_DVD
}
