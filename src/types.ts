export interface OpticalDriveInfo {
  /** The drive itself, the same whatever disc is in it; `id` is what it is opened by now. */
  key: string
  id: string; vendor: string; product: string; revision: string
  mediaPresent: boolean; mediaType: string; mediaId: string
  totalSectors: number; isBlank: boolean
  writeSpeeds?: number[]; maxWriteSpeed?: number; supported?: boolean
  /** What the disc is good for, decided once in disc-core (`DiscUse`); every page goes by it. */
  disc: DiscUse
  /** A rewritable disc this platform can erase: a stopped or failed burn costs a retry, not the disc. */
  rewritable?: boolean
  /** Present when the write erases the disc in place. Return the ID shown at confirmation. */
  overwriteId?: string
  /** The kernel is still probing the inserted disc; burning is not offered until it settles. */
  probing?: boolean
  /** Sectors an image burned to this disc should have, set by disc-core for the disc and this platform's burner; 0 when it cannot be burned. */
  imageSectors?: number
}
/** `unreadable`: the first sectors did not read — a bad burn, or a drive still settling after one. */
export type DiscKind = 'none' | 'unsupported' | 'blank' | 'calibration' | 'other' | 'unreadable'
/** `erasable`: a written rewritable disc, quick-erased or overwritten by the burn. */
export type DiscUse = 'none' | 'unsupported' | 'blank' | 'erasable' | 'written'
export interface DiscCheck { sectors: number; foreign: boolean; unreadable: number }
export interface DiscGeometryPreset {
  id: string; driveModel: string; mediaId: string; stamperCode: string
  /** Disc brand, filled in by whoever shares the calibration. */
  brand?: string
  /** The recordable side's colour, `#rrggbb`, as whoever made or shared the calibration saw it. */
  color?: string
  /** Set locally when a real burn with this geometry has finished; sharing needs it. */
  burnedAt?: string
  /** Left out for a DVD. */
  media?: 'dvd' | 'cd'
  /** CD only: the drive's along-track constant, kept from presets that carry it. Unset until then. */
  alongTrackFrames?: number | null
  totalSectors: number; channelBitLengthNm: number; innerRadiusMm: number; outerRadiusMm: number
  pitchLinear: number; pitchQuadratic: number; pitchCubic: number; basePitchUm: number
  rmsResidualDeg: number; measuredSpanMm: [number, number]; createdAt: string
  /** (radius mm, degrees) added to the cubic: the disc's pitch ripples, kept from its own rungs. */
  angleCorrection?: [number, number][]
}
/** What previewing a disc needs; the library index carries it, so a row can be previewed before it is downloaded. */
export type PresetLook = Pick<DiscGeometryPreset, 'stamperCode' | 'mediaId' | 'basePitchUm' | 'color'>
export interface CalibRungEvent {
  rungIndex: number; totalRungs: number; lba: number; radiusMm: number; phaseDeg: number
  sigmaDeg: number; unwrappedTurns: number; constPitchResidualDeg: number
  cubicPitchResidualDeg: number | null; spindlePeriodMs: number; chi2PerDof: number
}
export interface CalibrationResult {
  preset: DiscGeometryPreset; rungs: CalibRungEvent[]; constantRmsDeg: number
  cubicRmsDeg: number; spindlePeriodMs: number; suspect: boolean; specProblem?: string | null
}
export type CalibrationStatus = 'success' | 'suspect' | 'failed' | 'cancelled'
export interface CalibrationRungRecord {
  lba: number; radiusMm: number; phaseDeg: number; sigmaDeg: number; residualDeg: number; seconds: number
}
/** One attempt, kept whatever its outcome. The rung timings can refit the ETA model. */
export interface CalibrationRecord {
  id: string; startedAt: string; durationSeconds: number; status: CalibrationStatus; message: string
  driveModel: string; mediaId: string; stamperCode: string
  rungs: number; reads: number; rangePct: [number, number]; rungsMeasured: number
  rmsDeg: number | null; preset: DiscGeometryPreset | null; points: CalibrationRungRecord[]
}
/** One picture on the disc; the native side reads it as artwork::Layer. */
export interface Layer {
  id: string; path: string; name: string
  /** The picture's own pixel size. */
  width: number; height: number
  /** Centre as a share of the disc's diameter from its centre, y down. */
  x: number; y: number
  /** Long edge as a share of the diameter. */
  size: number
  /** Clockwise as seen. */
  rotationDeg: number
  invert: boolean; contrast: number; brightness: number
  /** Nearest pixel instead of blending, for pixel art. */
  pixelated: boolean
  /** Tile the picture over the whole disc. */
  repeat: boolean
  /** Percent of a grid cell a tile fills: 100 abuts, less leaves gaps. */
  repeatDensity: number
  /** Turn of the grid in degrees; the pictures keep their own rotation. */
  repeatAngle: number
  /** Percent of a tile every other row slides along. */
  repeatStagger: number
  /** Stretch along the picture's own width and height; 1 keeps its shape. */
  stretchX: number
  stretchY: number
  /** Bent into a ring round its own centre (`src/ringMap.ts`). */
  ring: boolean
  /** A ring's inner radius as a share of its outer; absent or 0, a ring made before bands. */
  ringInner?: number
  /** Copies round the band; absent or 0, as many as keep the picture's shape. */
  ringCopies?: number
  /** How far round the band goes, degrees; absent or 0, the whole way. */
  ringSpanDeg?: number
  /** Filled evenly from the inner to the outer edge rather than keeping the shape everywhere. */
  ringFill?: boolean
  /** Every other copy mirrored, so neighbours meet edge to matching edge. */
  ringMirror?: boolean
  /** The picture's top towards the centre. */
  ringInward?: boolean
  /** Round anticlockwise. */
  ringCcw?: boolean
}
export interface CarveJobConfig {
  /** Bottom first. */
  layers: Layer[]; outputIsoPath: string; preset: DiscGeometryPreset
  servoSafeDither: boolean; maxDarkDutyCycle: number
}
export interface ArtworkAnalysis {
  width: number; height: number; darkRatio: number; suggestInvert: boolean; hasAlpha?: boolean
  maxBlackRunPx: number; thumbnail: string
}
export interface CarveProgress { percent: number; mbPerS: number; maxSectorDarkRatio: number }
export interface CarveJobSummary {
  outputIsoPath: string; totalSectors: number; bytes: number; elapsedSeconds: number
  mbPerS: number; meanDarkRatio: number; maxSectorDarkRatio: number
  maxDarkRunBytes: number; servoSafe: boolean; limitOk: boolean
}
export interface IsoAudit { sectors: number; foreignBytes: number; maxSectorDarkRatio: number; worstLba: number }
export interface BuiltIso { summary: CarveJobSummary; audit: IsoAudit }
/** `erase` is the quick erase a written rewritable disc gets before the write: it reports apart, and never moves the picture. */
export interface BurnProgress { phase: 'erase' | 'write'; percent: number | null; message: string }
