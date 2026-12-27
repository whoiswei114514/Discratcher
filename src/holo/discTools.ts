// What an AI assistant can do around the design: calibrations, the drive and the jobs that run
// on it. Each does what a button of the app does, on the page the person would see it on. Long
// jobs answer once started; `get_job` tells how they go on. Which tools the person allows is
// checked before a call gets here (`src-tauri/src/mcp.rs`).
import { nextTick } from 'vue'
import { call, loadIndex } from '../api'
import { byScore, cachedIndex, isLibraryId, labelOf, libraryRowOf, matches, mediaOf, normalizeCode, sizeCm, type CatalogEntry } from '../catalog'
import { burnSpeeds, canBurn, midMismatch, settledSpeed } from '../disc'
import { isCd } from '../etaModel'
import { say as word } from '../i18n'
import type { AiTools } from '../mcp'
import { useProcess } from '../stores/process'
import { useStudio } from '../stores/studio'
import type { DiscGeometryPreset } from '../types'
import { checked, needText, say, type AiDesigner } from './aiTools'
import { joinFolderPath } from './designFolder'

/** The most calibrations listed from each place. */
const LISTED = 30
/** How long starting may take before the state is told as it is: the drive is asked about its disc first, ms. */
const START_WAIT_MS = 30_000

export function createDiscTools(d: AiDesigner): AiTools {
  const s = useStudio()
  const p = useProcess()

  function idle() {
    if (s.job || p.status === 'running') throw `A job is running: ${s.job}. See get_job`
    if (p.pendingAsk) throw 'The person has a question open on the burn page. Ask them to answer it first.'
  }
  /** A design is open and can be made into a disc. */
  function burnable() {
    if (d.home.value) throw 'No design is open'
    if (d.asking()) throw 'The person has a dialog open about a design. Ask them to finish with it first.'
    const why = d.notBurnable()
    if (why) throw why
  }
  /** The drive in use, just asked about its disc. */
  async function driveNow() {
    await s.refreshDrives(true)
    if (s.driveBusy) throw 'The drive is busy reading its disc. Try again in a moment.'
    const drive = s.drive
    if (!drive) throw 'No drive is attached'
    if (drive.probing) throw 'The computer is still reading the disc. Try again in a moment.'
    return drive
  }

  const jobNow = () => {
    const r = p.request
    // Work outside the process page has only its name.
    if (!r || p.status === 'idle') return s.job ? { status: 'running', title: s.job } : { status: 'none' }
    const running = p.status === 'running'
    return {
      // On the page and not started: the person can press the button there.
      status: p.status === 'confirm' ? 'prepared' : p.stopping ? 'stopping' : p.status,
      title: word(r.title),
      steps: r.steps.map((x) => word(x.label)),
      ...(running ? { step: p.stepIndex + 1, percent: p.percent == null ? null : Math.round(p.percent), message: p.message, timeLeft: p.eta || null, writingDisc: p.dangerous } : {}),
      ...(p.status === 'failed' ? { failure: p.failure } : {}),
      ...(p.status === 'done' ? { wroteDisc: p.burned } : {}),
      ...(p.pendingAsk ? { question: p.pendingAsk.question, note: 'The app is asking the person this, and waits for them.' } : {}),
    }
  }

  /** The state once the job just opened is under way, or something is in its way; it goes on without the call. */
  async function begun(starting?: Promise<unknown>) {
    let over = false
    void starting?.finally(() => (over = true))
    for (const until = Date.now() + START_WAIT_MS; p.status === 'confirm' && !p.pendingAsk && !over && Date.now() < until; ) await new Promise((r) => setTimeout(r, 50))
    return jobNow()
  }

  const localRow = (c: DiscGeometryPreset, index: readonly CatalogEntry[]) => ({
    ...row(c),
    inUse: s.preset?.id === c.id,
    from: isLibraryId(c.id) ? 'library' : 'own',
    burnedWith: !!c.burnedAt,
    rating: libraryRowOf(c, index)?.rating ?? null,
  })
  const row = (c: DiscGeometryPreset | CatalogEntry) => ({
    id: c.id, name: labelOf(c), brand: c.brand ?? '', mediaId: c.mediaId, media: mediaOf(c), discSizeCm: 'size' in c ? c.size : sizeCm(c),
    fitsDisc: !!s.drive?.mediaId && isCd(s.drive) === (c.media === 'cd') && normalizeCode(c.mediaId) === normalizeCode(s.drive.mediaId),
  })

  return {
    async list_calibrations(a) {
      const { query = '', fitsDisc } = checked(a, { query: 'string', fitsDisc: 'boolean' }, 'list_calibrations') as { query?: string; fitsDisc?: boolean }
      let offline = false
      const index = await loadIndex().catch(() => ((offline = true), cachedIndex()))
      const want = (c: { fitsDisc: boolean }) => !fitsDisc || c.fitsDisc
      const here = new Set(s.presets.flatMap((c) => libraryRowOf(c, index)?.id ?? []))
      const local = s.presets.filter((c) => matches(c, query)).map((c) => localRow(c, index)).filter(want).sort(byScore)
      const library = index.filter((e) => e.verified && !here.has(e.id) && matches(e, query)).sort(byScore).map((e) => ({ ...row(e), contributor: e.contributor, rating: e.rating })).filter(want)
      return say({
        onThisComputer: local.slice(0, LISTED),
        library: library.slice(0, LISTED),
        ...(local.length > LISTED || library.length > LISTED ? { more: { onThisComputer: local.length, library: library.length }, note: 'Only the best rated are listed: narrow it with query' } : {}),
        ...(offline ? { offline: 'The library could not be read; what is listed of it may be old or missing.' } : {}),
      })
    },
    async use_calibration(a) {
      idle()
      const id = needText(checked(a, { id: 'string' }, 'use_calibration').id, 'id')
      if (!s.presets.some((c) => c.id === id)) {
        const index = await loadIndex().catch(cachedIndex)
        if (!index.some((e) => e.id === id && e.verified)) throw `No calibration ${id}. list_calibrations gives them`
        await s.download(id)
        idle()
      }
      s.presetId = id
      await nextTick()
      const now = s.preset!
      const other = s.drive?.mediaPresent && (isCd(s.drive) !== (now.media === 'cd') || midMismatch(now.mediaId, s.drive.mediaId))
      const why = d.home.value ? '' : d.notBurnable()
      return say({ inUse: localRow(now, cachedIndex()), ...(other ? { warning: 'It was made on another kind of disc than the one in the drive.' } : {}), ...(why ? { designCannotBurn: why } : {}) })
    },
    async prepare_burn() {
      idle()
      burnable()
      d.openBurnPage()
      await nextTick()
      return say({ ...jobNow(), note: 'Nothing is written until the person presses the button on the page now open.' })
    },
    async export_iso(a) {
      const { folder } = checked(a, { folder: 'string' }, 'export_iso') as { folder?: string }
      if (folder != null && !/^(\/|\\\\|[a-z]:[\\/])/i.test(folder)) throw 'folder is an absolute path'
      idle()
      burnable()
      // A folder of its own, so no file is ever written over.
      const dir = await call<string>('render_folder', { parent: folder ?? (await d.location()), name: `${d.name()} ISO` })
      const path = joinFolderPath(dir, `${d.name()}.iso`)
      idle()
      d.exportIso(path)
      return say({ path, ...(await begun()) })
    },
    get_job: async () => say(jobNow()),
    async burn_disc(a) {
      const { what, erase, speed, verify } = checked(a, { what: ['design', 'calibration'], erase: 'boolean', speed: { from: 1, to: 99 }, verify: 'boolean' }, 'burn_disc') as { what?: string; erase?: boolean; speed?: number; verify?: boolean }
      if (!what) throw 'what is needed: design or calibration'
      idle()
      if (what === 'design') burnable()
      const drive = await driveNow()
      if (drive.disc === 'none') throw 'There is no disc in the drive'
      if (!canBurn(drive)) throw drive.disc === 'written' ? 'This disc is written already and cannot be written again. Ask for a blank one.' : `This kind of disc cannot be used: ${drive.mediaType}`
      if (drive.disc === 'erasable' && !erase) throw 'The disc holds something, and burning erases it. Ask the person, then give erase: true'
      if (what === 'design' && isCd(drive) !== (s.preset?.media === 'cd')) throw `The calibration in use is for a ${s.preset?.media === 'cd' ? 'CD' : 'DVD'}, and the disc is a ${drive.mediaType}. Choose another with use_calibration`
      const speeds = burnSpeeds(drive)
      if (!speeds.length) throw 'The drive names no speed to burn this disc at'
      if (speed != null && !speeds.includes(speed)) throw `speed is one of ${speeds.join(', ')}`
      idle()
      if (what === 'design') {
        burnable()
        d.openBurnPage()
      } else {
        if (!s.calibration) throw 'The calibration page is not ready'
        s.calibration.burn()
      }
      await nextTick()
      if (p.status !== 'confirm') throw 'The burn page did not open'
      p.burnSettings.speed = speed ?? settledSpeed(speeds, p.burnSettings.speed)
      if (verify != null) p.burnSettings.verify = verify
      return say(await begun(p.start()))
    },
    async erase_disc() {
      idle()
      const drive = await driveNow()
      if (drive.disc !== 'erasable') throw drive.disc === 'blank' ? 'The disc is blank already' : drive.disc === 'none' ? 'There is no disc in the drive' : 'This disc cannot be erased'
      idle()
      p.openErase()
      return say(await begun())
    },
    async eject_disc() {
      idle()
      if (!s.drive) throw 'No drive is attached'
      await s.eject()
      return say('Ejected.')
    },
    async measure_disc(a) {
      const { level } = checked(a, { level: ['fast', 'standard', 'fine'] }, 'measure_disc') as { level?: 'fast' | 'standard' | 'fine' }
      idle()
      if (!s.calibration) throw 'The calibration page is not ready'
      await driveNow()
      const kind = await s.calibration.inspect()
      if (kind !== 'calibration') throw kind === 'none' ? 'There is no disc in the drive' : 'This is not a calibration disc. burn_disc with what: "calibration" makes one of a blank disc and measures it'
      idle()
      if (level) s.calibration.setLevel(level)
      await nextTick()
      s.calibration.measure()
      return say(await begun())
    },
    async stop_job(a) {
      const { whileWriting } = checked(a, { whileWriting: 'boolean' }, 'stop_job')
      if (p.status !== 'running') throw 'No job is running that can be stopped'
      if (p.dangerous && !whileWriting) throw `The disc is being written, and stopping now ${s.drive?.rewritable ? 'leaves it to be erased and burned again' : 'ruins it'}. Ask the person, then give whileWriting: true`
      if (!p.stopping) p.stop()
      return say(jobNow())
    },
  }
}
