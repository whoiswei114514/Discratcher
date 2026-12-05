import { learnedCurve, learnedFactor, type StepRun } from './etaModel'

/**
 * How long earlier steps really took, kept on this computer so each estimate learns from
 * this drive's own runs. Losing it only means estimating from the model again.
 */
const KEY = 'discratcher.stepRuns'
/** Enough history for every kind of step, small enough to stay out of the way. */
const KEEP = 200

let runs: StepRun[] | null = null

function load(): StepRun[] {
  if (runs) return runs
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? '[]')
    runs = Array.isArray(v) ? v.filter((r) => r && typeof r.key === 'string' && typeof r.seconds === 'number') : []
  } catch {
    runs = []
  }
  return runs
}

export function recordRun(run: StepRun) {
  const all = [...load(), run].slice(-KEEP)
  runs = all
  try {
    localStorage.setItem(KEY, JSON.stringify(all))
  } catch {
    // Only a convenience: the next estimate falls back to the model.
  }
}

/** What a step of this kind is expected to take here: the model's figure, corrected by how earlier ones went. */
export const learnedSeconds = (key: string, scope: string, prior: number) => prior * learnedFactor(load(), key, scope)

export const learnedProgress = (key: string, scope: string) => learnedCurve(load(), key, scope)

/** Which drive a timing belongs to, as calibration records name it. */
export const driveScope = (d: { vendor: string; product: string; revision: string } | null | undefined) =>
  d ? `${d.vendor} ${d.product} ${d.revision}`.trim() : ''
