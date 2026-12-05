// Remaining-time models. Pure, so they can be replayed against recorded runs.

/** Share of progress after which measured speed fully replaces the prior estimate. */
const PRIOR_FADE_PERCENT = 12
/** The recent rate looks back over at least this much progress. */
const RECENT_MIN_PERCENT = 6
const RECENT_SHARE_OF_ELAPSED = 0.3

/**
 * Remaining seconds of one step. The prior carries the first moments, when measured speed
 * is mostly start-up noise. After that the recent rate wins over the average, because
 * drives speed up towards the outer edge and an average would stay too pessimistic.
 */
export class StepEstimator {
  private samples: { t: number; p: number }[] = []

  /**
   * `curve`, when this kind of step has run before, says how its progress has gone against
   * time (see `progressCurve`): a burn sits at 0 % through its lead-in and at 100 % while it
   * closes the disc, which a straight line through the percentages cannot know. `start` is
   * when the step began, on the same clock as `t`.
   */
  constructor(private priorSeconds: number, private curve: number[] | null = null, private start = 0) {}

  add(t: number, percent: number) {
    const last = this.samples[this.samples.length - 1]
    if (!last || percent > last.p) this.samples.push({ t, p: percent })
  }

  private rate(t: number) {
    const first = this.samples[0]
    const last = this.samples[this.samples.length - 1]
    if (!first || last.p <= first.p || last.t <= first.t) return 0
    const since = t - (t - first.t) * RECENT_SHARE_OF_ELAPSED
    const start = [...this.samples].reverse().find((x) => x.t <= since && last.p - x.p >= RECENT_MIN_PERCENT) ?? first
    return (last.p - start.p) / (last.t - start.t)
  }

  /** `t` and the samples are in seconds. */
  remaining(t: number) {
    if (this.curve) return this.alongCurve(t, this.curve)
    const first = this.samples[0]
    if (!first) return this.priorSeconds
    const last = this.samples[this.samples.length - 1]
    const left = 100 - last.p
    const prior = (this.priorSeconds * left) / 100
    const rate = this.rate(t)
    if (!rate) return Math.max(prior - (t - last.t), 0)
    const trust = Math.min(1, (last.p - first.p) / PRIOR_FADE_PERCENT)
    return Math.max(prior * (1 - trust) + (left / rate) * trust - (t - last.t), 0)
  }

  /** The share of the step's time behind its last percentage, read off the curve; the time
   *  spent so far over that share is what this run will take, trusted more as it grows. */
  private alongCurve(t: number, curve: number[]) {
    const last = this.samples[this.samples.length - 1]
    const done = last ? timeShareAt(curve, last.p) : 0
    if (!last || done <= 0) return Math.max(this.priorSeconds - (t - this.start), 0)
    const measured = (last.t - this.start) / done
    const trust = Math.min(1, done / CURVE_TRUST_SHARE)
    const total = this.priorSeconds * (1 - trust) + measured * trust
    return Math.max(total * (1 - done) - (t - last.t), 0)
  }
}

// Learning from earlier runs. Each kind of step keeps how long it really took against what
// was expected, and how its progress went against time; a later estimate of the same kind
// on the same drive starts from those instead of from the model alone.

/** A finished step. `curve[k]` is the share of its time gone when it reported 5 k %. */
export interface StepRun {
  key: string
  scope: string
  prior: number
  seconds: number
  curve: number[]
}

/** Progress points on a curve: every 5 %. */
export const CURVE_POINTS = 21
/** Below this many earlier runs a step keeps the model's own figure. */
const MIN_RUNS = 2
/** Only the latest runs count: drives and versions change. */
const RECENT_RUNS = 12
/** A learned factor stays within this of the model: anything further out is a broken run. */
const FACTOR_LIMIT = 4
/** The measured pace takes over fully once this share of the step's time is behind. */
const CURVE_TRUST_SHARE = 0.15

/** The time share at each 5 % of progress, from samples taken `t` seconds into a step that took `seconds`. */
export function progressCurve(samples: { t: number; p: number }[], seconds: number): number[] {
  if (samples.length < 2 || seconds <= 0) return []
  const curve = [0]
  for (let k = 1; k < CURVE_POINTS; k++) {
    const want = (100 * k) / (CURVE_POINTS - 1)
    const i = samples.findIndex((x) => x.p >= want)
    if (i < 0) {
      // Never reported: the rest of the time went on getting there.
      curve.push(1)
      continue
    }
    const b = samples[i]
    const a = samples[i - 1] ?? { t: 0, p: 0 }
    const at = b.p > a.p ? a.t + ((b.t - a.t) * (want - a.p)) / (b.p - a.p) : b.t
    curve.push(Math.min(1, Math.max(curve[k - 1], at / seconds)))
  }
  curve[CURVE_POINTS - 1] = 1
  return curve
}

function timeShareAt(curve: number[], percent: number) {
  const x = (Math.min(100, Math.max(0, percent)) / 100) * (CURVE_POINTS - 1)
  const i = Math.min(Math.floor(x), CURVE_POINTS - 2)
  return curve[i] + (curve[i + 1] - curve[i]) * (x - i)
}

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

/** How this kind of step's progress has gone against time: point by point, the median of earlier runs. */
export function learnedCurve(runs: readonly StepRun[], key: string, scope: string): number[] | null {
  const seen = similar(runs, key, scope, (r) => r.curve.length === CURVE_POINTS)
  if (seen.length < MIN_RUNS) return null
  const curve = Array.from({ length: CURVE_POINTS }, (_, k) => median(seen.map((r) => r.curve[k])))
  for (let k = 1; k < CURVE_POINTS; k++) curve[k] = Math.max(curve[k], curve[k - 1])
  return curve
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
