<template>
  <div class="page page-flow">
    <div class="flow">
      <h1>{{ s.pendingCode ? t('cal.titleFor', { code: s.pendingCode }) : t('cal.title') }}</h1>
      <DrivePicker bare />
      <div v-if="discMid" class="row small">
        <span class="grow muted">{{ t('cal.discMid') }}</span>
        <span class="mono selectable">{{ discMid }}</span>
      </div>
      <div class="step">
        <span class="grow" data-tutorial="cal.line">{{ line }}</span>
        <UiButton variant="solid" data-tutorial="cal.button" :disabled="!ready || !!s.job || deciding" @click="begin()">{{ t('cal.start') }}</UiButton>
      </div>
      <div v-if="isMock" class="dev row small">
        <span class="grow muted">{{ t('cal.devNote') }}</span>
        <UiButton variant="ghost" @click="simulate">{{ t('cal.devRun') }}</UiButton>
      </div>
      <UiAdvanced>
        <div class="field">
          <span class="small muted">{{ t('cal.level') }}</span>
          <UiSegmented v-model="level" :options="levels" />
        </div>
        <UiSlider v-model="rungs" :label="t('cal.rungs')" :min="16" :max="72" :step="4" :disabled="level !== 'custom'" :format="String" :ends="[t('cal.faster'), t('cal.finer')]" />
        <UiSlider v-model="reads" :label="t('cal.reads')" :min="16" :max="60" :step="4" :disabled="level !== 'custom'" :format="String" :ends="[t('cal.faster'), t('cal.finer')]" />
        <UiSlider v-model="lo" :label="t('cal.lo')" :min="1" :max="10" :step="1" :disabled="level !== 'custom'" :format="(v) => `${v}%`" />
        <UiSlider v-model="hi" :label="t('cal.hi')" :min="80" :max="98" :step="1" :disabled="level !== 'custom'" :format="(v) => `${v}%`" />
        <PluginUiPanels
          v-if="hasCalibrationPanels"
          :panels="s.uiPanels"
          slot="calibration"
          :target="calibPluginOpts"
          :disabled="!!s.job"
          @patch="patchCalibPluginOpts"
        />
      </UiAdvanced>

    </div>

  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue'
import { call, CANCELLED, isMock, mockDev, on } from '../api'
import { calibrationSeconds, CalibrationPlan, CD_MEASURE_FACTOR, isCd, REFERENCE_SHARE } from '../etaModel'
import { driveScope, learnedSeconds } from '../timings'
import { captureDrive, recordDiag, recordFailure } from '../diag'
import { t } from '../i18n'
import DrivePicker from '../components/DrivePicker.vue'
import PluginUiPanels from '../components/PluginUiPanels.vue'
import UiAdvanced from '../components/UiAdvanced.vue'
import UiButton from '../components/UiButton.vue'
import UiSegmented from '../components/UiSegmented.vue'
import UiSlider from '../components/UiSlider.vue'
import { notifyError } from '../notices'
import { useProcess, type DiscFamily, type ProcessStep, type StepContext } from '../stores/process'
import { useStudio } from '../stores/studio'
import type { CalibRungEvent, CalibrationRecord, CalibrationResult, CalibrationRungRecord, DiscCheck, DiscGeometryPreset, DiscKind, OpticalDriveInfo } from '../types'

/** A typical disc of each kind, for the time estimate alone while no disc says its size. */
const TYPICAL_DVD_SECTORS = 2295104
const TYPICAL_CD_SECTORS = 359843
/** Two seconds apart: a minute for a drive that dropped out to come back. */
const DRIVE_WAIT_TRIES = 30
/** Model figures for the short steps after a burn, before any run has been timed here. */
const WAIT_SECONDS = 10
const CHECK_SECONDS = 20

const s = useStudio()
const p = useProcess()
const CALIB_PLUGIN_OPTS_KEY = 'discratcher.calibration.pluginOptions'
interface CalibrationPrepareOut {
  ok: boolean
  imageSectors?: number | null
  burnSpeed?: number | null
  burnVerify?: boolean | null
  notes?: string[]
}
interface CalibrationPostMeasureOut {
  ok: boolean
  preset?: DiscGeometryPreset
  suspect?: boolean
  specProblem?: string | null
  skipAutoAngleCorrection?: boolean
  summary?: Record<string, unknown>
}
function loadCalibPluginOpts(): Record<string, unknown> {
  try {
    const raw = localStorage.getItem(CALIB_PLUGIN_OPTS_KEY)
    const parsed = raw ? JSON.parse(raw) : {}
    return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? parsed : {}
  } catch {
    return {}
  }
}
const calibPluginOpts = reactive<Record<string, unknown>>(loadCalibPluginOpts())
const hasCalibrationPanels = computed(() =>
  s.uiPanels.some((panel) => panel.slot === 'calibration' && Array.isArray(panel.controls) && panel.controls.length > 0),
)
watch(
  () => s.uiPanels,
  (panels) => {
    for (const panel of panels) {
      if (panel.slot !== 'calibration' || !Array.isArray(panel.controls)) continue
      for (const ctrl of panel.controls) {
        const field = typeof ctrl.field === 'string' ? ctrl.field : ''
        if (!field || field.startsWith('_')) continue
        if (calibPluginOpts[field] === undefined && ctrl.default !== undefined) {
          calibPluginOpts[field] = ctrl.default
        }
      }
    }
  },
  { immediate: true },
)
function patchCalibPluginOpts(patch: Record<string, unknown>) {
  Object.assign(calibPluginOpts, patch)
  try {
    localStorage.setItem(CALIB_PLUGIN_OPTS_KEY, JSON.stringify({ ...calibPluginOpts }))
  } catch {
    // Storage unavailable; options still apply for this session.
  }
}

const rungs = ref(56)
const reads = ref(40)
const lo = ref(2)
const hi = ref(96)
async function record(entry: Omit<CalibrationRecord, 'id' | 'durationSeconds' | 'startedAt' | 'rungsMeasured' | 'points' | 'rungs' | 'reads' | 'rangePct'> & { skipAutoAngleCorrection?: boolean }, began: Date) {
  const full: CalibrationRecord = {
    ...entry,
    id: `calibration-${began.getTime()}`,
    startedAt: began.toISOString(),
    durationSeconds: (Date.now() - began.getTime()) / 1000,
    rungs: rungs.value,
    reads: reads.value,
    rangePct: range.value,
    rungsMeasured: points.length,
    points,
  }
  try {
    await call('add_calibration_record', { record: full })
  } catch (e) {
    // The log only feeds the time estimate; the calibration itself is saved either way.
    console.warn(t('cal.logFail', { e: String(e) }))
    recordFailure('calibrate', e, { phase: 'record', rungs: rungs.value, reads: reads.value, rangePct: range.value })
  }
}
let ctx: StepContext | null = null
let plan: CalibrationPlan | null = null
let referenceLba = 0
let points: CalibrationRungRecord[] = []
let rungClock = 0

/** The disc in the drive names itself, and calibrating uses up a blank disc of
 *  this model: the code says which one that is before anything is burned. */
const discMid = computed(() => s.drive?.mediaId ?? '')
/**
 * What pressing 开始 does, from the one judgement of the disc (`disc`, made in disc-core)
 * and, for a written disc, what its first sectors say. The line above the button and the
 * button itself both come from here, so they cannot disagree.
 */
type Action = 'none' | 'probing' | 'unsupported' | 'checking' | 'burn' | 'erase' | 'measure' | 'notCal' | 'unreadable'
function actionFor(d: OpticalDriveInfo | null, found: DiscKind | 'checking' | null): Action {
  if (!d) return 'none'
  if (d.probing) return 'probing'
  if (d.disc === 'none') return 'none'
  if (d.disc === 'unsupported') return 'unsupported'
  if (d.disc === 'blank') return 'burn'
  if (found === 'checking') return 'checking'
  if (found === 'calibration') return 'measure'
  // A rewritable disc is burned again whatever it holds, even when it does not read.
  if (d.disc === 'erasable') return 'erase'
  return found === 'unreadable' || found === null ? 'unreadable' : 'notCal'
}

/** What a written disc carries; only a written one needs reading, once per disc. */
const found = ref<DiscKind | 'checking' | null>(null)
watch(
  () => (s.drive ? `${s.keyOf(s.drive)}|${s.drive.disc}|${s.drive.overwriteId ?? ''}` : ''),
  async (_, __, stale) => {
    const d = s.drive
    found.value = null
    if (d?.disc !== 'erasable' && d?.disc !== 'written') return
    let current = true
    stale(() => (current = false))
    found.value = 'checking'
    const k = await call<DiscKind>('inspect_disc', { driveId: d.id }).catch((e) => {
      if (current) recordFailure('calibrate', e, { phase: 'inspect', drive: captureDrive(d) })
      return null
    })
    if (current) found.value = k
  },
  { immediate: true },
)
const action = computed(() => actionFor(s.drive, found.value))
const ready = computed(() => ['burn', 'erase', 'measure'].includes(action.value))
function say(a: Action, d: OpticalDriveInfo | null): string {
  const type = d?.mediaType ?? ''
  switch (a) {
    case 'none': return t(!d ? (s.driveStuck ? 'drive.stuck' : s.driveBusy ? 'drive.busy' : 'drive.none') : 'cal.hintNoDisc')
    case 'probing': return t('drive.probing')
    case 'unsupported': return t('drive.unsupported', { type })
    case 'checking': return t('cal.checking')
    case 'burn': return t('cal.willBurn', { type, n: Math.ceil(burnJobSeconds(false) / 60) })
    case 'erase': return t('cal.willErase', { type, n: Math.ceil(burnJobSeconds(true) / 60) })
    case 'measure': return t('cal.willMeasure', { n: minutes.value })
    case 'notCal': return t('cal.notCalDisc')
    case 'unreadable': return t('cal.unreadable')
  }
}
const line = computed(() => say(action.value, s.drive))
const cd = computed(() => isCd(s.drive))
/** Held from the last time the drive showed its disc: it lists none for a moment after each session. */
const mediaType = ref('DVD-R')
/** Held the same way: the image disc-core sized for the last burnable disc the drive showed. */
const imageSectors = ref(0)
watch(() => s.drive, (d) => {
  if (!d || d.disc === 'none' || d.disc === 'unsupported') return
  mediaType.value = d.mediaType
  imageSectors.value = d.imageSectors || 0
}, { immediate: true })
const discSectors = computed(() => s.drive?.totalSectors || (cd.value ? TYPICAL_CD_SECTORS : TYPICAL_DVD_SECTORS))
/**
 * How hard to measure, as rungs, reads per rung and the span in percent of the disc. The span
 * stays 2 to 96 % outside Custom: wider helped on one drive only, and the outer edge is where
 * drives change speed. A CD has a quarter of the track, so disc-probe's CD ladder has fewer rungs.
 */
type Level = 'fast' | 'standard' | 'fine' | 'custom'
const LEVELS: Record<Exclude<Level, 'custom'>, { dvd: [number, number]; cd: [number, number] }> = {
  fast: { dvd: [36, 24], cd: [24, 24] },
  standard: { dvd: [56, 40], cd: [36, 32] },
  fine: { dvd: [72, 60], cd: [48, 48] },
}
const level = ref<Level>('standard')
const levels = computed(() => (['fast', 'standard', 'fine', 'custom'] as const).map((value) => ({ value, label: t(`cal.level.${value}`) })))
// Custom starts from whatever the last level set, and keeps what was dragged.
watch(
  [level, cd],
  ([l, yes]) => {
    if (l === 'custom') return
    ;[rungs.value, reads.value] = LEVELS[l][yes ? 'cd' : 'dvd']
    ;[lo.value, hi.value] = [2, 96]
  },
  { immediate: true },
)
const range = computed<[number, number]>(() => [lo.value / 100, hi.value / 100])
const seconds = computed(() => calibrationSeconds(rungs.value, reads.value, range.value, discSectors.value) * (cd.value ? CD_MEASURE_FACTOR : 1))
// The steps on the disc, each timed and learned per drive (`timings.ts`).
const timedOnDrive = (key: string) => () => ({ key, scope: `${driveScope(s.drive)}|${cd.value ? 'cd' : 'dvd'}` })
const measureTiming = timedOnDrive('measure')
const waitTiming = timedOnDrive('wait-disc')
const checkTiming = timedOnDrive('check')
const learned = (timing: () => { key: string; scope: string }, prior: number) => learnedSeconds(timing().key, timing().scope, prior)
const measureSeconds = computed(() => learned(measureTiming, seconds.value))
const minutes = computed(() => Math.ceil(measureSeconds.value / 60))
/** The whole job when the disc has to be burned first: image, burn, reading it back, measuring. */
const burnJobSeconds = (erase: boolean) =>
  p.burnAheadSeconds('calibration.iso', erase && !s.drive?.overwriteId) + learned(waitTiming, WAIT_SECONDS) + learned(checkTiming, CHECK_SECONDS) + measureSeconds.value

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms))

/** After a burn the drive takes a while to read the disc again, and some eject it. */
/** Right after a burn the drive lists no disc, or one it cannot read yet, for a while. */
const SETTLE_MS = 20_000
/** A disc that still does not read after this was not burned right. */
const UNREADABLE_MS = 90_000

/** After a burn the drive takes a while to read the disc again, and some eject it. */
async function waitForDisc(step: StepContext) {
  const began = Date.now()
  let inspectFailed = false
  for (;;) {
    if (p.stopping) throw CANCELLED
    await s.refreshDrives(true).catch(() => {})
    if (s.drive?.probing) {
      step.report(null, () => t('drive.probing'))
      await sleep(2000)
      continue
    }
    const kind = s.drive
      ? await call<DiscKind>('inspect_disc', { driveId: s.drive.id }).catch((e) => {
          if (!inspectFailed) {
            inspectFailed = true
            recordFailure('calibrate', e, { phase: 'wait-disc', drive: captureDrive(s.drive) })
          }
          return 'none' as DiscKind
        })
      : 'none'
    if (kind === 'calibration') return
    if (kind === 'other' || kind === 'unsupported') {
      recordDiag('calibrate', 'refused', { action: 'wait', found: kind, drive: captureDrive(s.drive) })
      throw t('cal.notCalDisc')
    }
    const waited = Date.now() - began
    if (kind === 'unreadable' && waited > UNREADABLE_MS) {
      recordDiag('calibrate', 'refused', { action: 'wait', found: kind, waitedSeconds: Math.round(waited / 1000), drive: captureDrive(s.drive) })
      throw t('cal.burnedUnreadable')
    }
    // A burn that failed without saying so leaves the disc blank (#84).
    if (kind === 'blank' && waited > UNREADABLE_MS) {
      recordDiag('calibrate', 'refused', { action: 'wait', found: kind, waitedSeconds: Math.round(waited / 1000), drive: captureDrive(s.drive) })
      throw t('cal.burnedBlank')
    }
    // Only a disc gone for longer than the drive's own settling was really ejected.
    const waiting = kind === 'none' && waited > SETTLE_MS ? 'cal.reinsert' : 'cal.waitDisc'
    step.report(null, () => t(waiting))
    await sleep(2000)
  }
}

let checkCtx: StepContext | null = null
const checkStep: ProcessStep = {
  label: () => t('cal.checkStep'),
  estimate: () => CHECK_SECONDS,
  timing: checkTiming,
  run: async (step) => {
    checkCtx = step
    try {
      // A foreign calibration disc or a few spots of dust are handled here; nothing to say.
      await call<DiscCheck>('check_calibration_disc', { driveId: s.drive!.id, mediaType: mediaType.value })
    } finally {
      checkCtx = null
    }
  },
}
const measureStep: ProcessStep = { label: () => t('cal.measureStep'), estimate: () => seconds.value, timing: measureTiming, run: measure }

/** Burns a calibration disc, reads it back and measures it, in one job. */
async function burnCalibration() {
  // Let an optional calibrationHook plugin adjust burn defaults or outer margin before opening the burn job.
  let effectiveImageSectors = imageSectors.value
  if (hasCalibrationPanels.value || s.hasPluginCapability('calibrationHook')) {
    try {
      const prepared = await call<CalibrationPrepareOut | null>('plugin_calibration_prepare', {
        payload: {
          stage: 'prepareBurn',
          mediaType: mediaType.value,
          imageSectors: imageSectors.value,
          discSectors: discSectors.value,
          rungs: rungs.value,
          reads: reads.value,
          rangePct: range.value,
          burnSettings: { speed: p.burnSettings.speed, verify: p.burnSettings.verify },
          options: { ...calibPluginOpts },
        },
      })
      if (prepared) {
        if (typeof prepared.burnSpeed === 'number' && Number.isFinite(prepared.burnSpeed) && prepared.burnSpeed > 0) {
          p.burnSettings.speed = prepared.burnSpeed
        }
        if (typeof prepared.burnVerify === 'boolean') {
          p.burnSettings.verify = prepared.burnVerify
        }
        if (typeof prepared.imageSectors === 'number' && Number.isFinite(prepared.imageSectors) && prepared.imageSectors > 0 && prepared.imageSectors <= imageSectors.value) {
          const floored = Math.floor(prepared.imageSectors)
          effectiveImageSectors = isCd(s.drive) ? floored : Math.floor(floored / 16) * 16
        }
        if (prepared.notes?.length) {
          recordDiag('calibrate', 'pluginPrepareBurn', { notes: prepared.notes, effectiveImageSectors, burnSpeed: p.burnSettings.speed, burnVerify: p.burnSettings.verify })
        }
      }
    } catch (e) {
      notifyError(String(e))
      recordFailure('calibrate', e, { phase: 'pluginPrepareBurn' })
    }
  }
  // The image is sized for the disc in the drive, so that disc is what it must be written to.
  let madeFor: DiscFamily | null = null
  p.openBurn({
    title: () => t('cal.title'),
    note: '',
    fileName: 'calibration.iso',
    prepareLabel: () => t('cal.prepare'),
    prepare: (outputPath) => {
      madeFor = isCd(s.drive) ? 'CD' : 'DVD'
      // Sized by disc-core for this disc and this platform's burner, never guessed here.
      return call('generate_calibration_iso', { outputPath, totalSectors: effectiveImageSectors })
    },
    family: () => madeFor,
    doneMessage: () => t('cal.measureDone'),
    after: [{ label: () => t('cal.waitStep'), estimate: () => WAIT_SECONDS, timing: waitTiming, run: waitForDisc }, checkStep, measureStep],
  })
}

/** Reads back a calibration disc burned earlier and measures it. If it does not check out
 *  and the disc can still be burned, the failure offers burning a new one over it. */
function measureCalibration() {
  const steps = [checkStep, measureStep]
  // A disc that does not check out is burned again; one that checked out but measured
  // unsteadily is only measured again.
  const redo = (failedStep: number) =>
    steps[failedStep] === measureStep
      ? { label: () => t('cal.remeasure'), note: () => t('cal.remeasureNote'), run: measureCalibration }
      : { label: () => t('cal.reburn'), note: () => t('cal.reburnNote'), writes: true, run: () => void burnCalibration() }
  p.open({ title: () => t('cal.title'), note: '', writes: false, counts: true, doneMessage: () => t('cal.measureDone'), redo, steps })
}

/** The one button: decided the same way as the line above it, from the disc as it is now. */
/** Set while 开始 is deciding, so a second click cannot start the job twice. */
const deciding = ref(false)
async function begin() {
  if (deciding.value) return
  deciding.value = true
  try {
    await decide()
  } finally {
    deciding.value = false
  }
}
async function decide() {
  let d = s.drive
  // The drive drops out of the list while a disc is swapped or a long read lets go of it:
  // wait for it quietly, and speak only if it stays gone.
  for (let i = 0; !d && i < DRIVE_WAIT_TRIES; i++) {
    if (i) await sleep(2000)
    await s.refreshDrives(true).catch(() => {})
    d = s.drive
  }
  const k = d?.disc === 'erasable' || d?.disc === 'written'
    ? await call<DiscKind>('inspect_disc', { driveId: d.id }).catch((e) => {
        recordFailure('calibrate', e, { phase: 'decide', drive: captureDrive(d) })
        return null
      })
    : null
  const a = actionFor(d, k)
  if (a === 'burn' || a === 'erase') await burnCalibration()
  else if (a === 'measure') measureCalibration()
  else {
    recordDiag('calibrate', 'refused', { action: a, found: k ?? 'none', drive: captureDrive(d) })
    notifyError(say(a, d))
  }
}

async function measure(step: StepContext) {
  const d = s.drive!
  const began = new Date()
  const about = { driveModel: `${d.vendor} ${d.product} ${d.revision}`.trim(), mediaId: d.mediaId, stamperCode: s.pendingCode }
  ctx = step
  plan = new CalibrationPlan(rungs.value, reads.value, range.value, discSectors.value)
  referenceLba = Math.floor((discSectors.value * REFERENCE_SHARE) / 16) * 16
  points = []
  rungClock = performance.now()
  const elapsed = () => Math.round((Date.now() - began.getTime()) / 100) / 10
  const config = {
    rungs: rungs.value,
    reads: reads.value,
    rangePct: range.value,
    discSectors: discSectors.value,
    level: level.value,
    mediaType: mediaType.value,
    driveModel: about.driveModel,
    mediaId: d.mediaId,
    drive: captureDrive(d),
  }
  recordDiag('calibrate', 'start', config)
  let r: CalibrationResult
  try {
    r = await call<CalibrationResult>('start_calibration', { driveId: d.id, mediaType: mediaType.value, maxTargets: rungs.value, reps: reads.value, rangePct: range.value })
  } catch (e) {
    const cancelled = e === CANCELLED
    await record({ ...about, status: cancelled ? 'cancelled' : 'failed', message: cancelled ? '' : String(e), rmsDeg: null, preset: null }, began)
    if (cancelled) recordDiag('calibrate', 'cancelled', { ...config, durationSeconds: elapsed() })
    else recordFailure('calibrate', e, { ...config, durationSeconds: elapsed() })
    throw e
  }
  let skipAutoAngleCorrection = false
  if (hasCalibrationPanels.value || s.hasPluginCapability('calibrationHook')) {
    try {
      const enhanced = await call<CalibrationPostMeasureOut | null>('plugin_calibration_post_measure', {
        payload: {
          stage: 'postMeasure',
          result: r,
          points,
          options: { ...calibPluginOpts },
        },
      })
      if (enhanced) {
        if (enhanced.preset) r.preset = enhanced.preset
        if (typeof enhanced.suspect === 'boolean') r.suspect = enhanced.suspect
        if (enhanced.specProblem !== undefined) r.specProblem = enhanced.specProblem
        skipAutoAngleCorrection = !!enhanced.skipAutoAngleCorrection
        recordDiag('calibrate', 'pluginPostMeasure', enhanced.summary ?? {})
      }
    } catch (e) {
      notifyError(String(e))
      recordFailure('calibrate', e, { phase: 'pluginPostMeasure' })
    }
  }
  if (r.suspect) {
    await record({ ...about, status: 'suspect', message: t('cal.suspectMsg'), rmsDeg: r.cubicRmsDeg, preset: null }, began)
    recordFailure('calibrate', t('cal.suspectErr'), {
      ...config,
      reason: 'suspect',
      rmsDeg: r.cubicRmsDeg,
      constantRmsDeg: r.constantRmsDeg,
      spindlePeriodMs: r.spindlePeriodMs,
      rungsMeasured: points.length,
      suspect: true,
      durationSeconds: elapsed(),
    })
    throw t('cal.suspectErr')
  }
  if (r.specProblem) {
    await record({ ...about, status: 'suspect', message: r.specProblem, rmsDeg: r.cubicRmsDeg, preset: null }, began)
    recordFailure('calibrate', r.specProblem, {
      ...config,
      reason: 'spec',
      rmsDeg: r.cubicRmsDeg,
      constantRmsDeg: r.constantRmsDeg,
      spindlePeriodMs: r.spindlePeriodMs,
      rungsMeasured: points.length,
      suspect: true,
      durationSeconds: elapsed(),
    })
    throw r.specProblem
  }
  const stamp = new Date().toLocaleString('zh-CN', { month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit' })
  const preset: DiscGeometryPreset = {
    ...r.preset,
    id: `user-${Date.now()}`,
    mediaId: d.mediaId,
    stamperCode: s.pendingCode,
    driveModel: about.driveModel,
    createdAt: new Date().toISOString(),
  }
  await call('save_preset', { preset, skipAutoAngleCorrection })
  await s.refreshPresets()
  s.presetId = preset.id
  await record({ ...about, status: 'success', message: '', rmsDeg: r.cubicRmsDeg, preset, ...(skipAutoAngleCorrection ? { skipAutoAngleCorrection: true } : {}) }, began)
  s.pendingCode = ''
  recordDiag('calibrate', 'done', {
    ...config,
    rungsMeasured: points.length,
    totalRungs: r.rungs.length,
    rmsDeg: r.cubicRmsDeg,
    constantRmsDeg: r.constantRmsDeg,
    spindlePeriodMs: r.spindlePeriodMs,
    suspect: false,
    durationSeconds: elapsed(),
  })
}


/** Browser-only: put a blank disc in the mock drive, prefill a code, run the real flow. */
function simulate() {
  if (!isMock) return
  mockDev?.setMockDisc('blank')
  s.pendingCode = 'MOCK-0001 A'
  s.refreshDrives(true).then(begin)
}

s.calibration = {
  inspect: () => (s.drive ? call<DiscKind>('inspect_disc', { driveId: s.drive.id }) : Promise.resolve('none')),
  burn: burnCalibration,
  measure: measureCalibration,
  setLevel: (l) => (level.value = l),
}

onMounted(() => {
  on<CalibRungEvent>('calib://rung-progress', (e) => {
    const clock = performance.now()
    points.push({ lba: e.lba, radiusMm: e.radiusMm, phaseDeg: e.phaseDeg, sigmaDeg: e.sigmaDeg, residualDeg: e.constPitchResidualDeg, seconds: (clock - rungClock) / 1000 })
    rungClock = clock
    if (plan) ctx?.report(plan.rungDone(e.lba, referenceLba))
  })
  on<string>('calib://status', (m) => ctx?.report(null, m))
  on<number>('calib://check', (percent) => checkCtx?.report(percent))
  on<Record<string, unknown>>('calib://diag', (payload) => {
    recordDiag('calibrate', 'diag', payload && typeof payload === 'object' ? payload : { reason: String(payload ?? '') })
  })
})

</script>

<style scoped>
.step { display: flex; align-items: center; gap: var(--oc-space-sm); }
.dev { padding-top: var(--oc-space-sm); border-top: 1px dashed var(--oc-border-muted); }
</style>
