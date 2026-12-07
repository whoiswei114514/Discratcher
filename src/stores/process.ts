import { defineStore } from 'pinia'
import { computed, reactive, ref, shallowRef } from 'vue'
import { call, CANCELLED, on } from '../api'
import { say, t, type Text } from '../i18n'
import { burnSeconds, COMPOSE_SECONDS, isCd, progressCurve } from '../etaModel'
import { driveScope, learnedProgress, learnedSeconds, recordRun } from '../timings'
import { notifySuccess } from '../notices'
import { removeTask, setTask } from '../tasks'
import type { BurnProgress, CarveProgress, DiscGeometryPreset } from '../types'
import type { HoloMode } from '../holo/scene'
import type { Vec3 } from '../holo/constants'
import { canBurn } from '../disc'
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
   * A step that names it is timed, and its estimate and progress curve learn from earlier
   * steps of the same kind (`timings.ts`).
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

/** How a burned hologram is looked at: the lighting and eye it was solved for, and how the disc moves. */
export interface ViewingSetup {
  mode: HoloMode
  /** How far to tilt the disc either way in transform mode, degrees. */
  tiltDeg: number
  lampMm: Vec3
  distanceMm: number
  eyeOffsetMm?: [number, number]
  /** Physical disc outer radius in mm (40 for 8 cm, 60 for 12 cm); defaults to 60. */
  discOuterMm?: number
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
  /** What to do instead of walking away when this fails, when that can still help: one
   *  offer for the whole job, or one per step that failed. */
  redo?: ProcessRedo | ((failedStep: number) => ProcessRedo | undefined)
  /** Asked when 开始刻录 is pressed: the steps for the disc as it is then, not when the page opened. */
  restep?: () => Promise<Pick<ProcessRequest, 'steps' | 'writeStep'>>
  steps: ProcessStep[]
  /** Lock DVD-R write mode to DAO (calibration) or Incremental, overriding global default. */
  forceWriteMode?: 'incremental' | 'dao'
  doneMessage?: Text
  /** The downloaded calibration this job used; once done, the user is asked how accurate it was. */
  rateIssue?: string
  /** A calibration of the user's own that this job used; offered for sharing after a real burn. */
  shareable?: DiscGeometryPreset
  /** Called once a real burn (not a test burn, not the virtual drive) has finished. */
  onBurned?: () => void
  cleanup?: () => Promise<unknown>
  isoPath?: () => string
  onDone?: () => void
  /** The step that writes the disc: its progress is the share written. */
  writeStep?: number
  /** Show the composition growing on the disc as it is written. */
  reveal?: boolean
  /** Show how to look at the burned hologram on the burn screen. */
  viewing?: ViewingSetup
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
  /** Show the composition growing on the disc while it burns. */
  reveal?: boolean
  /** Show how to look at the burned hologram on the burn screen. */
  viewing?: ViewingSetup
  picture?: DiscPicture
  /** Work on the burned disc that belongs to the same job, such as measuring it. */
  after?: ProcessStep[]
  /**
   * The disc family the image is made for, null while not yet known. Left out, it is the
   * selected calibration's; a calibration image is made for whatever disc is in the drive.
   */
  family?: () => DiscFamily | null
  /** Lock DVD-R write mode to DAO (calibration) or Incremental, overriding global default. */
  forceWriteMode?: 'incremental' | 'dao'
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
  const stopping = ref(false)
  /** The finished job really wrote a disc: a test burn or the virtual drive does not count. */
  const burned = ref(false)
  /** Share of the disc written so far, 0 to 1; never goes back, like the dye. */
  const written = ref(0)
  const burnSettings = reactive({
    speed: 4,
    verify: false,
    performOpc: s.config.performOpc,
    dvdrIncremental: s.config.dvdrIncremental,
    testWrite: false,
    testEngine: 'native' as 'native' | 'growisofs',
    testQuick100k: true,
    fullCdbTrace: true,
  })
  const writeModeLocked = ref(false)
  const keptIsoPath = ref<string | null>(null)
  /** A question a running step cannot answer itself; the page renders it as a dialog. */
  const pendingAsk = ref<{ question: string; accept: string } | null>(null)
  let askResolve: ((yes: boolean) => void) | null = null
  /** Ends the erase step once the burn reports its first write progress. */
  let eraseDone: (() => void) | null = null

  function ask(question: string, accept: string): Promise<boolean> {
    return new Promise((resolve) => {
      askResolve = resolve
      pendingAsk.value = { question, accept }
    })
  }

  function answerAsk(yes: boolean) {
    const resolve = askResolve
    askResolve = null
    pendingAsk.value = null
    resolve?.(yes)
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
  /** How this step's progress has gone against time before, when it has run often enough. */
  const stepCurve = () => {
    const kind = step.value?.timing?.()
    return kind ? learnedProgress(kind.key, kind.scope) : null
  }
  /** The progress the running step has reported, seconds into it. */
  let samples: { t: number; p: number }[] = []
  let stepBegan = 0

  function publish() {
    const req = request.value
    if (!req) return
    const done = stepIndex.value + (percent.value ?? 0) / 100
    setTask({ key: TASK_KEY, title: say(req.title), detail: message.value, progress: done / req.steps.length })
  }

  function report(p: number | null, m?: Text) {
    if (status.value !== 'running') return
    if (p != null) percent.value = p
    if (p != null) samples.push({ t: performance.now() / 1000 - stepBegan, p })
    if (p != null && stepIndex.value === request.value?.writeStep) written.value = Math.max(written.value, Math.min(1, p / 100))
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
    keptIsoPath.value = null
    percent.value = null
    failureText.value = ''
    pendingAsk.value = null
    burned.value = false
    written.value = 0
    s.view = 'process'
    if (!req.writes) void start()
  }

  /** A disc of the other family than the image is made for (a CD for a DVD calibration) is refused. */
  function checkFamily(plan: BurnPlan) {
    const d = s.drive
    if (!d || d.disc === 'none' || d.disc === 'unsupported') return
    const disc: DiscFamily = isCd(d) ? 'CD' : 'DVD'
    if (plan.family) {
      const image = plan.family()
      if (image && disc !== image) throw t('process.discChanged', { disc, image })
      return
    }
    const preset: DiscFamily = s.preset?.media === 'cd' ? 'CD' : 'DVD'
    if (disc !== preset) throw t('process.familyMismatch', { disc, preset })
  }

  function openBurn(plan: BurnPlan) {
    let path = ''
    burnSettings.performOpc = s.config.performOpc
    burnSettings.testWrite = false
    burnSettings.testEngine = 'native'
    writeModeLocked.value = !!plan.forceWriteMode
    burnSettings.dvdrIncremental = plan.forceWriteMode ? plan.forceWriteMode === 'incremental' : s.config.dvdrIncremental
    // One backend call does both: it erases a written rewritable disc, then writes. The
    // page shows them as two steps, and the call's own phase says which one is running.
    let burning: Promise<unknown> | null = null
    // One call erases and writes: the erase step starts it and the write step waits on the
    // same one. A call that failed is forgotten, so 重新刻录 can make a new one.
    const burn = () => {
      if (!burning) {
        // Again at the write: the disc may have been changed while the image was made.
        checkFamily(plan)
        const isSim = burnSettings.testWrite
        const p = call('burn_iso_to_drive', {
          driveId: s.drive!.id,
          isoPath: path,
          speed: burnSettings.speed,
          verify: isSim ? false : burnSettings.verify,
          performOpc: isSim ? false : burnSettings.performOpc,
          writeMode: isSim ? 'dao' : burnSettings.dvdrIncremental ? 'incremental' : 'dao',
          burnEngine: isSim ? burnSettings.testEngine : s.config.burnEngine,
          testWrite: isSim,
          maxSectors: isSim && burnSettings.testQuick100k ? 100000 : undefined,
          fullCdbTrace: isSim ? burnSettings.fullCdbTrace : false,
          forceOpcInTestWrite: false,
        })
        burning = p.catch((e) => {
          burning = null
          throw e
        })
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
      label: () => t(burnSettings.testWrite ? 'process.simulateDisc' : 'process.writeDisc'),
      estimate: () =>
        burnSettings.testWrite && burnSettings.testQuick100k
          ? Math.max(45, Math.round(450 / Math.max(1, burnSettings.speed)))
          : burnSeconds(burnSettings.speed, burnSettings.testWrite ? false : burnSettings.verify, isCd(s.drive) ? 'cd' : 'dvd'),
      // A burn's length depends on the drive, the disc and the speed asked for, and verifying doubles it.
      // Simulated Test Write runs never record into real burn ETA history.
      timing: () => (burnSettings.testWrite ? undefined : { key: 'burn', scope: burnScope() }),
      dangerous: () => !burnSettings.testWrite,
      run: burn,
    }
    const prepareStep: ProcessStep = {
      label: plan.prepareLabel,
      estimate: () => COMPOSE_SECONDS,
      timing: () => ({ key: 'prepare', scope: plan.fileName }),
      run: async (ctx) => {
        // Before minutes of making an image for the wrong disc.
        checkFamily(plan)
        path = await call<string>('cache_iso_path', { name: plan.fileName })
        await plan.prepare(path, ctx)
      },
    }
    const stepsFor = () => [
      prepareStep,
      ...(!burnSettings.testWrite && s.drive?.disc === 'erasable' ? [eraseStep] : []),
      writeStep,
      ...(burnSettings.testWrite ? [] : plan.after ?? []),
    ]
    const steps = stepsFor()
    // A rewritable disc that stopped partway is worth another write rather than a new disc:
    // the erase and write steps run again, and the image is still on disk for them.
    // The steps for the disc as it is now: a disc blank when the page opened is written once
    // a burn on it failed, and then needs the erase.
    const restep = async () => {
      await s.refreshDrives(true)
      const now = stepsFor()
      return { steps: now, writeStep: now.indexOf(writeStep) }
    }
    // Starts again from the erase (or the write when there is none), with the image kept.
    const redo: ProcessRedo = {
      label: () => t('burn.retry'),
      note: () => t('burn.retryNote'),
      writes: true,
      run: async () => {
        burned.value = false
        written.value = 0
        request.value = { ...request.value!, ...(await restep()) }
        const at = request.value.steps.findIndex((x) => x === eraseStep || x === writeStep)
        void start(Math.max(at, 0))
      },
    }
    open({
      redo,
      title: plan.title,
      note: plan.note,
      writes: true,
      doneMessage: () => (burnSettings.testWrite ? t('process.simulateDone') : say(plan.doneMessage ?? (() => t('process.burnDone')))),
      onDone: plan.onDone,
      rateIssue: plan.rateIssue,
      shareable: plan.shareable,
      onBurned: plan.onBurned,
      writeStep: steps.indexOf(writeStep),
      reveal: plan.reveal,
      viewing: plan.viewing,
      picture: plan.picture,
      restep,
      isoPath: () => path,
      cleanup: () => (path ? call('remove_cached_iso', { path }) : Promise.resolve()),
      steps,
    })
  }

  async function start(from = 0) {
    status.value = 'running'
    stopping.value = false
    failureText.value = ''
    if (from === 0 && request.value?.restep) request.value = { ...request.value, ...(await request.value.restep()) }
    const req = request.value!
    const wasSim = burnSettings.testWrite && req.writeStep != null
    let wrote = false
    let failed = false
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
          samples = []
          stepBegan = performance.now() / 1000
          await req.steps[i].run({ report, ask })
          const seconds = performance.now() / 1000 - stepBegan
          if (kind) recordRun({ ...kind, prior, seconds, curve: progressCurve(samples, seconds) })
        }
        return true
      } catch (e) {
        failed = true
        throw e
      } finally {
        // Respect autoCleanIso on completion; in Test Write simulation keep the ISO so follow-up runs can reuse it.
        if (wasSim) {
          keptIsoPath.value = req.isoPath?.() || null
        } else if (!failed) {
          if (s.config.autoCleanIso) await req.cleanup?.().catch(() => {})
          else keptIsoPath.value = req.isoPath?.() || null
        } else if (!keepImage.value && s.config.autoCleanIso) {
          await req.cleanup?.().catch(() => {})
        } else if (!s.config.autoCleanIso) {
          keptIsoPath.value = req.isoPath?.() || null
        }
      }
    })
    pendingAsk.value = null
    removeTask(TASK_KEY)
    await s.refreshDrives(true)
    if (ok) {
      notifySuccess(req.doneMessage ? say(req.doneMessage) : t('process.doneSuffix', { title: say(req.title) }))
      status.value = 'done'
      percent.value = 100
      if (req.writeStep != null) written.value = 1
      messageText.value = req.doneMessage ?? (() => t('process.finished'))
      // A job that ended while the user was elsewhere waits in the rail for them to look.
      // A Test Write simulation never counts as a real burned disc.
      burned.value = wrote && !wasSim
      if (burned.value) req.onBurned?.()
      if (!wasSim) req.onDone?.()
    } else if (stopping.value && !req.steps[stepIndex.value]?.dangerous?.() && !(wasSim && stepIndex.value === req.writeStep)) {
      // Stopped while nothing was being written: a cancel, whatever ran before it.
      close()
    } else {
      failedStep.value = stepIndex.value
      // A tool may report 100% on its way out of a failed write: the figure would claim a finished step.
      percent.value = null
      // The drive is asked now, not when shown: this is the disc the job stopped on.
      const terminated = wasSim
        ? 'process.terminatedSim'
        : s.drive?.rewritable
          ? 'process.terminatedRw'
          : 'process.terminatedBad'
      failureText.value = stopping.value ? () => t(terminated) : s.error
      status.value = 'failed'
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
    call('cancel_job')
  }

  function close() {
    // The image of a failed burn was kept for redo; leaving the page drops it only when autoCleanIso is enabled.
    if (keepImage.value) {
      keepImage.value = false
      if (s.config.autoCleanIso) void request.value?.cleanup?.().catch(() => {})
    }
    keptIsoPath.value = null
    status.value = 'idle'
    request.value = null
    if (s.view === 'process') s.back()
  }

  function listen() {
    on<CarveProgress>('carve://progress', (p) => report(p.percent))
    on<BurnProgress>('burn://progress', (p) => {
      // The first word from the write ends the erase step; the picture only follows the
      // write step, so nothing the erase reports can reveal it.
      if (p.phase === 'write') eraseDone?.()
      report(p.percent, p.message || undefined)
    })
  }

  return { request, burned, written, status, stepIndex, percent, message, failure, stopping, burnSettings, writeModeLocked, keptIsoPath, dangerous, totalSeconds, stepSeconds, laterSeconds, stepCurve, burnAheadSeconds, open, openBurn, start, redo, stop, close, listen, pendingAsk, answerAsk }
})
