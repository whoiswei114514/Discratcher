/** Remaining-time models. Pure, so they can be replayed against recorded runs. */

/**
 * Remaining seconds of one step, from its elapsed time and reported progress only. Before
 * any positive progress the model's prior counts down; once progress arrives, the average
 * pace so far — elapsed ÷ done — is applied to what is left.
 */
export class StepEstimator {
  private last: { t: number; p: number } | null = null

  /** `start` is when the step began, on the same clock as `t`. */
  constructor(private priorSeconds: number, private start = 0) {}

  add(t: number, percent: number) {
    const p = Math.min(100, Math.max(0, percent))
    if (!this.last || p > this.last.p) this.last = { t, p }
  }

  /** `t` and the samples are in seconds. */
  remaining(t: number) {
    const last = this.last
    if (!last || last.p <= 0) return Math.max(this.priorSeconds - (t - this.start), 0)
    const elapsed = Math.max(last.t - this.start, 0)
    const total = (elapsed * 100) / last.p
    return Math.max(total - (t - this.start), 0)
  }
}

// Learning from earlier runs. Each kind of step keeps how long it really took against what
// was expected, so a later estimate of the same kind on the same drive starts from that
// instead of from the model alone.

/** A finished step. */
export interface StepRun {
  key: string
  scope: string
  prior: number
  seconds: number
}

/** Below this many earlier runs a step keeps the model's own figure. */
const MIN_RUNS = 2
/** Only the latest runs count: drives and versions change. */
const RECENT_RUNS = 12
/** A learned factor stays within this of the model: anything further out is a broken run. */
const FACTOR_LIMIT = 4

const median = (v: number[]) => {
  const s = [...v].sort((a, b) => a - b)
  const m = s.length >> 1
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2
}

/** The same kind of step on the same drive and disc when there are enough of those, else any of that kind. */
function similar(runs: readonly StepRun[], key: string, scope: string, usable: (r: StepRun) => boolean) {
  const own = runs.filter((r) => r.key === key && usable(r))
  const same = own.filter((r) => r.scope === scope)
  return (same.length >= MIN_RUNS ? same : own).slice(-RECENT_RUNS)
}

/** What this kind of step has taken against the model's figure, as a factor on that figure. */
export function learnedFactor(runs: readonly StepRun[], key: string, scope: string) {
  const seen = similar(runs, key, scope, (r) => r.prior > 0 && r.seconds > 0)
  if (seen.length < MIN_RUNS) return 1
  return Math.min(FACTOR_LIMIT, Math.max(1 / FACTOR_LIMIT, median(seen.map((r) => r.seconds / r.prior))))
}

// Calibration. On the GUD1N a rung of 40 pairs takes 5.47 + 17.61 × √d seconds, where d is
// its distance from the reference as a share of the disc (rms 1.1 s over 56 rungs).
const SECONDS_PER_PAIR = 5.47 / 40
const SEEK_RATIO = 17.61 / 5.47
/** The ladder's first rungs sit a few turns from the reference and barely seek. */
const NEAR_RUNGS = 10
export const REFERENCE_SHARE = 0.49
const SETTLE_SECONDS = 10

const rungCost = (distanceShare: number) => 1 + SEEK_RATIO * Math.sqrt(distanceShare)

/** Mean cost of a rung spread evenly over the measured range. */
function farRungCost(lo: number, hi: number) {
  const steps = 200
  let sum = 0
  for (let i = 0; i < steps; i++) sum += rungCost(Math.abs(lo + ((hi - lo) * (i + 0.5)) / steps - REFERENCE_SHARE))
  return sum / steps
}

export class CalibrationPlan {
  private far: number
  private done = 0
  private count = 0

  constructor(private rungs: number, private reads: number, private range: [number, number], private totalSectors: number) {
    this.far = farRungCost(range[0], range[1])
  }

  private left() {
    const near = Math.max(Math.min(NEAR_RUNGS, this.rungs) - this.count, 0)
    return near + (this.rungs - this.count - near) * this.far
  }

  get seconds() {
    return SETTLE_SECONDS + this.left() * this.reads * SECONDS_PER_PAIR
  }

  /** Records a finished rung and returns progress as a share of the work, not of rungs. */
  rungDone(lba: number, referenceLba: number) {
    this.done += this.count < NEAR_RUNGS ? 1 : rungCost(Math.abs(lba - referenceLba) / this.totalSectors)
    this.count++
    return (this.done / (this.done + this.left())) * 100
  }
}

export function calibrationSeconds(rungs: number, reads: number, range: [number, number], totalSectors: number) {
  return new CalibrationPlan(rungs, reads, range, totalSectors).seconds
}

// Burning. A 4.7 GB DVD at 1x, 1385 kB/s; an 80 minute CD at 1x plays for 80 minutes.
const ONE_X_SECONDS = { dvd: 3394, cd: 4800 }

export function burnSeconds(speed: number, verify: boolean, media: 'dvd' | 'cd' = 'dvd') {
  return (ONE_X_SECONDS[media] / speed) * (verify ? 2 : 1)
}

/** A CD is measured at 8x, where a turn takes 48 ms against a DVD's 25 ms at 4x. */
export const CD_MEASURE_FACTOR = 1.9

export const isCd = (d: { mediaType: string } | null | undefined) => !!d?.mediaType.toUpperCase().startsWith('CD')

/** Measured: 4.7 GB in 22 s at 212 MB/s. */
export const COMPOSE_SECONDS = 22
