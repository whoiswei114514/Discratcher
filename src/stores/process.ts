import { defineStore } from 'pinia'
import { computed, nextTick, reactive, ref, shallowRef } from 'vue'
import { call, CANCELLED, on } from '../api'
import { normalizeCode } from '../catalog'
import { captureDrive, captureJob, recordDiag, recordFailure } from '../diag'
import { reportable } from '../reportable'
import { say, t, type Text } from '../i18n'
import { useEta } from '../eta'
import { burnSeconds, COMPOSE_SECONDS, isCd } from '../etaModel'
import { driveScope, learnedSeconds, recordRun } from '../timings'
import { notifySuccess } from '../notices'
import { countForStar } from '../starPrompt'
import { removeTask, setTask } from '../tasks'
import type { BurnProgress, DiscGeometryPreset } from '../types'
import type { HoloMode } from '../holo/scene'
import type { Vec3 } from '../holo/constants'
import { canBurn, midMismatch } from '../disc'
import { useStudio } from './studio'

const TASK_KEY = 'process'
/** A quick erase of a written DVD+RW, start to finish; diskutil reports no percentage. */
const ERASE_SECONDS = 60

export interface StepContext {
  report: (percent: number | null, message?: Text) => void
  /** Stops the job until the user answers; the answer decides whether the step goes on. */
  ask: (question: string, accept: string) => Promise<boolean>
}

export interface ProcessStep {
  label: Text
  /** Expected seconds, used until the step has shown its real speed. */
  estimate: () => number
  /**
   * What kind of step this is and where it runs, such as a burn on one drive at one speed.
   * A step that names it is timed, and its estimate learns from earlier steps of the same
   * kind (`timings.ts`).
   */
  timing?: () => { key: string; scope: string } | undefined
  /** Stopping here costs the user a disc, so stopping has to be confirmed. */
  dangerous?: () => boolean
  run: (ctx: StepContext) => Promise<unknown>
}

export interface ProcessRedo {
  label: Text
  /** Why this one click is enough, said right where the failure is. */
  note: Text
  /** Burns the disc again: offered only while the disc in the drive is rewritable and burnable. */
  writes?: boolean
  run: () => void
}

/** How a burned hologram, or one view group of it, is looked at: the lighting and eye it was solved for, and how the disc moves. */
export interface ViewingSetup {
  mode: HoloMode
  /** How far to tilt the disc either way in transform mode, degrees. */
  tiltDeg: number
  lampMm: Vec3
  distanceMm: number
  eyeOffsetMm?: [number, number]
  /** Physical disc outer radius in mm (40 for 8 cm, 60 for 12 cm); defaults to 60. */
  discOuterMm?: number
  /** The view group's number, where groups are lit differently and each has a guide. */
  group?: number
}

/** A design's picture of its disc face on, shown on the stage's disc as it is written. */
export interface DiscPicture {
  image: HTMLCanvasElement
  /** The radius the picture's edges are at, mm: the disc is centred in it. */
  halfMm: number
}

export interface ProcessRequest {
  title: Text
  note: Text
  /** Touches the disc: waits on the page until the user presses 开始刻录. */
  writes: boolean
  /** Counts towards the star prompt without writing a disc: measuring a calibration disc. */
  counts?: boolean
  /** What to do instead of walking away when this fails, when that can still help: one
   *  offer for the whole job, or one per step that failed. */
  redo?: ProcessRedo | ((failedStep: number) => ProcessRedo | undefined)
  /** Asked when 开始刻录 is pressed: the steps for the disc as it is then, not when the page opened. */
  restep?: () => Promise<Pick<ProcessRequest, 'steps' | 'writeStep'>>
  /** Takes up the calibration selected now; false when it cannot be burned with. */
  recalibrate?: () => boolean
  /** Why the disc in the drive cannot take this job's image at all; empty when it can. */
  wrongDisc?: () => string
  steps: ProcessStep[]
  doneMessage?: Text
  /** The downloaded calibration this job used; once done, the user is asked how accurate it was. */
  rateIssue?: string
  /** A calibration of the user's own that this job used; offered for sharing after a real burn. */
  shareable?: DiscGeometryPreset
  /** Called once a real burn (not a test burn, not the virtual drive) has finished. */
  onBurned?: () => void
  cleanup?: () => Promise<unknown>
  onDone?: () => void
  /** What the calibration was measured on, named by its MID; a mismatch asks before burning. */
  mid?: string
  /** The version this job is about, shown beside its title with the matching mark. */
  version?: string
  /** The step that writes the disc: its progress is the share written. */
  writeStep?: number
  /** Show how to look at the burned hologram on the burn screen. */
  viewing?: ViewingSetup[]
  /** Grows on the disc as it is written. */
  picture?: DiscPicture
}

export type DiscFamily = 'CD' | 'DVD'

export interface BurnPlan {
  title: Text
  note: Text
  fileName: string
  prepareLabel: Text
  prepare: (path: string, ctx: StepContext) => Promise<unknown>
  rateIssue?: string
  shareable?: DiscGeometryPreset
  onBurned?: () => void
  onDone?: () => void
  /** Show how to look at the burned hologram on the burn screen. */
  viewing?: ViewingSetup[]
  picture?: DiscPicture
  /** The MID the calibration was measured on; burning on another disc asks for confirmation. */
  mid?: string
  /** The same plan for the calibration selected now, asked as the burn starts; null, having said why, when it cannot be made with that one. */
  remake?: () => BurnPlan | null
  /** Work on the burned disc that belongs to the same job, such as measuring it. */
  after?: ProcessStep[]
  /**
   * The disc family the image is made for, null while not yet known. Left out, it is the
   * selected calibration's; a calibration image is made for whatever disc is in the drive.
   */
  family?: () => DiscFamily | null
  doneMessage?: Text
}

/** The one screen every long job runs on, so it looks and stops the same everywhere. */
export const useProcess = defineStore('process', () => {
  const s = useStudio()
  const request = shallowRef<ProcessRequest | null>(null)
  const status = ref<'idle' | 'confirm' | 'running' | 'done' | 'failed'>('idle')
  const stepIndex = ref(0)
  const percent = ref<number | null>(null)
  // Kept as Text, and shown through say(), so a change of language reaches them.
  const messageText = shallowRef<Text>('')
  const failureText = shallowRef<Text>('')
  const message = computed(() => say(messageText.value))
  const failure = computed(() => say(failureText.value))
  /** The failure is worth an issue: not a stop the user asked for, nor theirs to put right. */
  const canReport = ref(false)
  const stopping = ref(false)
  /** The finished job really wrote a disc: a test burn or the virtual drive does not count. */
  const burned = ref(false)
  /** Share of the disc written so far, 0 to 1; never goes back, like the dye. */
  const written = ref(0)
  const burnSettings = reactive({ speed: 4, verify: false })
  /** A question a running step cannot answer itself; the page renders it as a dialog. */
  const pendingAsk = ref<{ question: string; /** Left out when going on as it is would only fail. */ accept?: string; /** Another calibration can be picked instead. */ switches?: boolean } | null>(null)
  let askResolve: ((yes: boolean) => void) | null = null
  /** The mismatch the user already accepted for this job, so a disc swap asks again. */
  let midAccepted = ''
  // For the MID question asked before the job starts: a double click must not open it twice.
  let starting = false
  /** Ends the erase step once the burn reports its first write progress. */
  let eraseDone: (() => void) | null = null

  function ask(question: string, accept?: string, switches = false): Promise<boolean> {
    return new Promise((resolve) => {
      askResolve = resolve
      pendingAsk.value = { question, accept, switches }
    })
  }

  function answerAsk(yes: boolean) {
    const resolve = askResolve
    askResolve = null
    pendingAsk.value = null
    resolve?.(yes)
  }

  /** True when the disc matches the calibration, or the user agreed to burn on a different one. `switches` offers the calibrations here that do match. */
  async function confirmMid(expected: string | undefined, actual: string | undefined, switches = false): Promise<boolean> {
    const mismatch = midMismatch(expected, actual)
    if (!mismatch) return true
    const key = `${normalizeCode(mismatch.expected)}|${normalizeCode(mismatch.actual)}`
    if (key === midAccepted) return true
    const ok = await ask(t('burn.midAsk', { have: mismatch.actual, want: mismatch.expected }), t('burn.midContinue'), switches)
    if (ok) midAccepted = key
    return ok
  }
  const step = computed(() => request.value?.steps[stepIndex.value] ?? null)
  const dangerous = computed(() => status.value === 'running' && !!step.value?.dangerous?.())
  /** A burn's length depends on the drive, the disc and the speed asked for, and verifying doubles it. */
  const burnScope = () => `${driveScope(s.drive)}|${s.drive?.mediaType ?? ''}|${burnSettings.speed}x${burnSettings.verify ? '|verify' : ''}`
  /** What making and burning an image takes here before any work on the burned disc, for a page to quote ahead of the job. */
  function burnAheadSeconds(fileName: string, erase: boolean) {
    const media = isCd(s.drive) ? 'cd' : 'dvd'
    return (
      learnedSeconds('prepare', fileName, COMPOSE_SECONDS) +
      (erase ? learnedSeconds('erase', driveScope(s.drive), ERASE_SECONDS) : 0) +
      learnedSeconds('burn', burnScope(), burnSeconds(burnSettings.speed, burnSettings.verify, media))
    )
  }
  /** A step's own figure, corrected by how long its kind has really taken here. */
  function expected(x: ProcessStep) {
    const kind = x.timing?.()
    return kind ? learnedSeconds(kind.key, kind.scope, x.estimate()) : x.estimate()
  }
  const totalSeconds = computed(() => (request.value?.steps ?? []).reduce((sum, x) => sum + expected(x), 0))
  const stepSeconds = () => (step.value ? expected(step.value) : 0)
  const laterSeconds = () => (request.value?.steps ?? []).slice(stepIndex.value + 1).reduce((sum, x) => sum + expected(x), 0)
  // Keep the step's start time when the user leaves the process page.
  const eta = useEta({ running: () => status.value === 'running', step: () => stepIndex.value, percent: () => percent.value, stepSeconds, laterSeconds })
  let stepBegan = 0
  let lastMilestone = 0

  function publish() {
    const req = request.value
    if (!req) return
    const done = stepIndex.value + (percent.value ?? 0) / 100
    setTask({ key: TASK_KEY, title: say(req.title), detail: message.value, progress: done / req.steps.length })
  }

  function report(p: number | null, m?: Text) {
    if (status.value !== 'running') return
    if (p != null) percent.value = p
    if (p != null && stepIndex.value === request.value?.writeStep) written.value = Math.max(written.value, Math.min(1, p / 100))
    if (p != null) {
      // A few quarter marks per step are enough to see how far a failed job got.
      const milestone = Math.floor(Math.max(0, Math.min(100, p)) / 25)
      if (milestone > lastMilestone && milestone > 0 && milestone < 4) {
        lastMilestone = milestone
        const step = request.value?.steps[stepIndex.value]
        recordDiag('process', 'progress', {
          stepIndex: stepIndex.value,
          step: step ? say(step.label) : '',
          percent: milestone * 25,
          speed: burnSettings.speed,
          verify: burnSettings.verify,
        })
      }
    }
    if (m) messageText.value = m
    publish()
  }

  /** The failed job's image is kept, because redo writes it again; leaving the page drops it. */
  const keepImage = ref(false)

  function open(req: ProcessRequest) {
    if (status.value === 'running') {
      s.view = 'process'
      return
    }
    request.value = req
    status.value = 'confirm'
    stepIndex.value = 0
    keepImage.value = !!req.writes && !!req.redo
    percent.value = null
    failureText.value = ''
    pendingAsk.value = null
    midAccepted = ''
    burned.value = false
    written.value = 0
    s.view = 'process'
    if (!req.writes) void start()
  }

  const selectedFamily = (): DiscFamily => (s.preset?.media === 'cd' ? 'CD' : 'DVD')

  function openBurn(plan: BurnPlan) {
    let path = ''
    /** The family of the calibration the image is made with, whatever is selected later. */
    let presetFamily = selectedFamily()
    /** A disc of the other family than the image is made for (a CD for a DVD calibration) is refused. */
    const wrongDisc = () => {
      const d = s.drive
      if (!d || d.disc === 'none' || d.disc === 'unsupported') return ''
      const disc: DiscFamily = isCd(d) ? 'CD' : 'DVD'
      if (plan.family) {
        const image = plan.family()
        return image && disc !== image ? t('process.discChanged', { disc, image }) : ''
      }
      return disc !== presetFamily ? t('process.familyMismatch', { disc, preset: presetFamily }) : ''
    }
    const checkDisc = () => {
      const wrong = wrongDisc()
      if (wrong) throw wrong
    }
    let overwriteId: string | undefined
    /** The drive the user saw when pressing Start: no other one may be written to. */
    let driveKey = ''
    // In-place overwrites use a single write step. A separate erase starts the same
    // backend call early and hands it to the write step when the phase changes.
    let burning: Promise<unknown> | null = null
    const burn = () => {
      if (!burning) {
        const p = (async () => {
          // Again at the write: the disc may have been changed while the image was made.
          checkDisc()
          if (s.drive?.key !== driveKey) throw t('process.driveChanged')
          if (!(await confirmMid(plan.mid, s.drive?.mediaId))) throw t('burn.midDeclined')
          return call('burn_iso_to_drive', { driveId: s.drive!.id, isoPath: path, speed: burnSettings.speed, verify: burnSettings.verify, overwriteId })
        })().catch((e) => {
          burning = null
          throw e
        })
        burning = p
      }
      return burning
    }
    const eraseStep: ProcessStep = {
      label: () => t('process.eraseDisc'),
      estimate: () => ERASE_SECONDS,
      timing: () => ({ key: 'erase', scope: driveScope(s.drive) }),
      // Stopping it costs nothing: the disc is rewritable and the write has not begun.
      run: () =>
        new Promise((resolve, reject) => {
          eraseDone = () => resolve(undefined)
          burn().then(resolve, reject)
        }).finally(() => (eraseDone = null)),
    }
    const writeStep: ProcessStep = {
      label: () => t('process.writeDisc'),
      estimate: () => burnSeconds(burnSettings.speed, burnSettings.verify, isCd(s.drive) ? 'cd' : 'dvd'),
      // A burn's length depends on the drive, the disc and the speed asked for, and verifying doubles it.
      timing: () => ({ key: 'burn', scope: burnScope() }),
      dangerous: () => true,
      run: burn,
    }
    const prepareStep: ProcessStep = {
      label: plan.prepareLabel,
      estimate: () => COMPOSE_SECONDS,
      timing: () => ({ key: 'prepare', scope: plan.fileName }),
      run: async (ctx) => {
        // Before minutes of making an image for the wrong disc.
        checkDisc()
        if (s.drive?.key !== driveKey) throw t('process.driveChanged')
        if (s.drive?.overwriteId !== overwriteId) throw t('process.discReplaced')
        if (!(await confirmMid(plan.mid, s.drive?.mediaId))) throw t('burn.midDeclined')
        path = await call<string>('cache_iso_path', { name: plan.fileName })
        await plan.prepare(path, ctx)
      },
    }
    const stepsFor = () => {
      const separateErase = s.drive?.disc === 'erasable' && !s.drive.overwriteId
      return [prepareStep, ...(separateErase ? [eraseStep] : []), writeStep, ...(plan.after ?? [])]
    }
    const steps = stepsFor()
    // A rewritable disc that stopped partway is worth another write rather than a new disc:
    // the erase and write steps run again, and the image is still on disk for them.
    // The steps for the disc as it is now: a disc blank when the page opened is written once
    // a burn on it failed, and then needs the erase.
    const restep = async () => {
      // Keep the disc the user saw when pressing Start or Retry, not a replacement.
      overwriteId = s.drive?.overwriteId
      driveKey = s.drive?.key ?? ''
      await s.refreshDrives(true)
      const now = stepsFor()
      return { steps: now, writeStep: now.indexOf(writeStep) }
    }
    /** What the page and the end of the job take from the plan's calibration. */
    const fromPlan = () => ({ mid: plan.mid, rateIssue: plan.rateIssue, shareable: plan.shareable, onBurned: plan.onBurned })
    const recalibrate = () => {
      if (!plan.remake) return true
      const next = plan.remake()
      if (!next) return false
      plan = next
      presetFamily = selectedFamily()
      request.value = { ...request.value!, ...fromPlan() }
      return true
    }
    // Starts again from the erase (or the write when there is none), with the image kept.
    const redo: ProcessRedo = {
      label: () => t('burn.retry'),
      note: () => t('burn.retryNote'),
      writes: true,
      run: async () => {
        burned.value = false
        written.value = 0
        // A post-burn check may have failed after the previous write resolved.
        burning = null
        request.value = { ...request.value!, ...(await restep()) }
        const at = request.value.steps.findIndex((x) => x === eraseStep || x === writeStep)
        void start(Math.max(at, 0))
      },
    }
    open({
      // A failed or declined preparation must never be retried as a ready image.
      redo: (failedStep) => failedStep > 0 ? redo : undefined,
      title: plan.title,
      note: plan.note,
      writes: true,
      doneMessage: plan.doneMessage ?? (() => t('process.burnDone')),
      onDone: plan.onDone,
      ...fromPlan(),
      writeStep: steps.indexOf(writeStep),
      viewing: plan.viewing,
      picture: plan.picture,
      restep,
      recalibrate,
      wrongDisc,
      cleanup: () => (path ? call('remove_cached_iso', { path }) : Promise.resolve()),
      steps,
    })
  }

  /** Erases a written rewritable disc, with nothing burned after. */
  function openErase() {
    open({
      title: () => t('process.eraseDisc'),
      note: '',
      writes: false,
      doneMessage: () => t('process.eraseDone'),
      steps: [{
        label: () => t('process.eraseDisc'),
        estimate: () => ERASE_SECONDS,
        timing: () => ({ key: 'erase', scope: driveScope(s.drive) }),
        run: () => call('erase_disc', { driveId: s.drive!.id, overwriteId: s.drive!.overwriteId }),
      }],
    })
  }

  async function start(from = 0) {
    if (starting) return
    starting = true
    let confirmed = false
    try {
      if (from === 0 && request.value?.restep) {
        request.value = { ...request.value, ...(await request.value.restep()) }
        // A disc only now read may have changed which calibration is selected.
        await nextTick()
      }
      const takeUp = () => from > 0 || (request.value?.recalibrate?.() ?? true)
      // The image a retry writes was made for its calibration, so only a fresh start can switch.
      const switches = from === 0 && !!request.value?.recalibrate
      // Taken up again after each question: another may have been picked in it.
      const rightDisc = async () => {
        for (let wrong = request.value?.wrongDisc?.(); wrong; wrong = request.value?.wrongDisc?.()) {
          if (!(await ask(wrong, undefined, switches)) || !takeUp()) return false
        }
        return true
      }
      confirmed = takeUp() && (await rightDisc()) && (await confirmMid(request.value?.mid, s.drive?.mediaId, switches)) && takeUp()
    } finally {
      starting = false
    }
    // Declined before anything started: stay on the burn page with its buttons.
    if (!confirmed || !request.value) return
    status.value = 'running'
    stopping.value = false
    failureText.value = ''
    const req = request.value
    const began = Date.now()
    let wrote = false
    let failed = false
    recordDiag('process', from > 0 ? 'resume' : 'start', {
      ...captureJob(say(req.title), req.steps.length, req.writeStep),
      steps: req.steps.map((x) => say(x.label)),
      from,
      writes: req.writes,
      speed: burnSettings.speed,
      verify: burnSettings.verify,
      drive: captureDrive(s.drive),
    })
    const ok = await s.run(say(req.title), async () => {
      try {
        for (let i = from; i < req.steps.length; i++) {
          // A stop landing as one step ends must not start the next: it may be the laser.
          if (stopping.value) throw CANCELLED
          stepIndex.value = i
          percent.value = null
          messageText.value = req.steps[i].label
          wrote ||= !!req.steps[i].dangerous?.()
          publish()
          const kind = req.steps[i].timing?.()
          const prior = req.steps[i].estimate()
          lastMilestone = 0
          stepBegan = performance.now() / 1000
          recordDiag('process', 'step', {
            job: say(req.title),
            stepIndex: i,
            stepCount: req.steps.length,
            step: say(req.steps[i].label),
            phase: kind?.key ?? 'step',
          })
          await req.steps[i].run({ report, ask })
          const seconds = performance.now() / 1000 - stepBegan
          if (kind) recordRun({ ...kind, prior, seconds })
          recordDiag('process', 'step-done', {
            stepIndex: i,
            step: say(req.steps[i].label),
            seconds: Math.round(seconds * 10) / 10,
          })
        }
        return true
      } catch (e) {
        failed = true
        throw e
      } finally {
        // The image of a failed burn on a rewritable disc is what redo writes again.
        if (!failed || !keepImage.value) await req.cleanup?.().catch(() => {})
      }
    })
    pendingAsk.value = null
    removeTask(TASK_KEY)
    await s.refreshDrives(true)
    if (ok) {
      // The done page below says it itself; the title bar only speaks when it is not in
      // view, the same rule a failure follows in `studio.run`.
      if (s.view !== 'process') notifySuccess(req.doneMessage ? say(req.doneMessage) : t('process.doneSuffix', { title: say(req.title) }))
      status.value = 'done'
      percent.value = 100
      if (req.writeStep != null) written.value = 1
      messageText.value = req.doneMessage ?? (() => t('process.finished'))
      // A job that ended while the user was elsewhere waits in the rail for them to look.
      burned.value = wrote
      recordDiag('process', 'done', {
        ...captureJob(say(req.title), req.steps.length, req.writeStep),
        burned: wrote,
        seconds: Math.round((Date.now() - began) / 100) / 10,
        speed: burnSettings.speed,
        verify: burnSettings.verify,
        drive: captureDrive(s.drive),
      })
      if (burned.value) req.onBurned?.()
      if (wrote || req.counts) countForStar()
      req.onDone?.()
    } else if (stopping.value && !req.steps[stepIndex.value]?.dangerous?.()) {
      // Stopped while nothing was being written: a cancel, whatever ran before it.
      close()
    } else {
      failedStep.value = stepIndex.value
      const failedPercent = percent.value
      // A tool may report 100% on its way out of a failed write: the figure would claim a finished step.
      percent.value = null
      // The drive is asked now, not when shown: this is the disc the job stopped on.
      const terminated = s.drive?.rewritable ? 'process.terminatedRw' : 'process.terminatedBad'
      failureText.value = stopping.value ? () => t(terminated) : s.error
      canReport.value = !stopping.value && reportable(s.error)
      status.value = 'failed'
      const stepAtFail = req.steps[stepIndex.value]
      const context = {
        ...captureJob(say(req.title), req.steps.length, req.writeStep),
        stepIndex: stepIndex.value,
        step: stepAtFail ? say(stepAtFail.label) : '',
        percent: failedPercent ?? undefined,
        speed: burnSettings.speed,
        verify: burnSettings.verify,
        burned: burned.value,
        reason: terminated,
        drive: captureDrive(s.drive),
      }
      if (stopping.value) recordDiag('process', 'stopped', context)
      else recordFailure('process', s.error || say(failureText.value), context)
    }
    stopping.value = false
  }

  /** The step the job failed at, for an offer that depends on it. */
  const failedStep = ref(0)

  /** The job failed where one click still fixes it: the page offers that instead of 返回. */
  // Offered only while the disc in the drive can still be burned: the drive was asked
  // again as the job ended, so this is the disc as it is now.
  const redo = computed(() => {
    const r = request.value?.redo
    const offer = status.value === 'failed' ? (typeof r === 'function' ? r(failedStep.value) : r) : undefined
    if (!offer) return null
    return !offer.writes || (canBurn(s.drive) && s.drive?.rewritable) ? offer : null
  })

  function stop() {
    stopping.value = true
    // A step waiting for an answer would never notice.
    answerAsk(false)
    call('cancel_job')
  }

  function close() {
    // The image of a failed burn was kept for redo; leaving the page drops it.
    if (keepImage.value) {
      keepImage.value = false
      void request.value?.cleanup?.().catch(() => {})
    }
    status.value = 'idle'
    request.value = null
    if (s.view === 'process') s.back()
  }

  function listen() {
    on<number>('compose://progress', (p) => report(p))
    on<number>('job://progress', (p) => report(p))
    on<BurnProgress>('burn://progress', (p) => {
      // The first word from the write ends the erase step; the picture only follows the
      // write step, so nothing the erase reports can reveal it.
      if (p.phase === 'write') eraseDone?.()
      // Built-in Unix tools print raw English lines, while a burnBackend plugin emits
      // localized live phase & speed strings (e.g. "写入数据 · 5.1x (7.1 MB/s)").
      const msg = s.hasPluginCapability('burnBackend') && p.message?.trim() ? p.message : undefined
      report(p.percent, msg)
    })
  }

  return { request, burned, written, status, stepIndex, percent, message, failure, canReport, stopping, burnSettings, dangerous, totalSeconds, eta, stepSeconds, laterSeconds, burnAheadSeconds, open, openBurn, openErase, start, redo, stop, close, listen, pendingAsk, answerAsk }
})