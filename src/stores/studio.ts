import { defineStore } from 'pinia'
import { computed, ref, shallowRef, watch } from 'vue'
import { call, CANCELLED, loadIndex, loadPreset, pluginUiPanels, pluginViewportEditors, type PluginUiPanelSpec, type PluginViewportEditorSpec } from '../api'
import { cachedIndex, calibrationsFor, normalizeCode, type CatalogEntry } from '../catalog'
import { captureDrive, captureJob, recordDiag, recordFailure } from '../diag'
import { midMismatch } from '../disc'
import { isCd } from '../etaModel'
import { t } from '../i18n'
import { notifyError } from '../notices'
import { tutorialSession } from '../tutorial/tutorials'
import type { DiscSizeCm } from '../holo/constants'
import type { DiscGeometryPreset, DiscKind, OpticalDriveInfo, PresetLook } from '../types'
import type { BurnPlan } from './process'

export type BridgeImportPayload =
  | {
      kind: 'model'
      path: string
      name?: string
      mode?: 'real' | 'transform'
      tiltDeg?: number
      motion?: Record<string, unknown>
      positionMm?: [number, number, number]
      rotationDeg?: [number, number, number]
      scaleMm?: [number, number, number]
      sourceKey?: string
      liveUpdate?: boolean
      focusWindow?: boolean
      [key: string]: unknown
    }
  | {
      kind: 'picture'
      path: string
      name?: string
      colour?: boolean
      exposure?: number
      sourceKey?: string
      liveUpdate?: boolean
      focusWindow?: boolean
      [key: string]: unknown
    }
  | {
      kind: 'sequence'
      frames: string[]
      path: string
      name?: string
      colour?: boolean
      tiltDeg?: number
      exposure?: number
      sourceKey?: string
      liveUpdate?: boolean
      focusWindow?: boolean
      [key: string]: unknown
    }

export type BridgeSceneCommand =
  | { op: 'new_design'; discSizeCm?: number; name?: string }
  | { op: 'update_item'; id: string; patch: Record<string, unknown> }
  | { op: 'remove_item'; id: string }
  | { op: 'set_lighting'; lampMm?: [number, number, number]; distanceMm?: number; chromaWeight?: number; exposure?: number; [key: string]: unknown }
  | { op: 'set_params'; [key: string]: unknown }
  | { op: 'manage_position'; action: string; [key: string]: unknown }
  | { op: 'manage_crop'; action: string; [key: string]: unknown }
  | { op: 'reorder_item'; id: string; positionId?: string; index?: number }
  | { op: 'save_design'; dir?: string }
  | { op: 'open_design'; path: string }

export type View = 'home' | 'models' | 'calibrate' | 'holo' | 'settings' | 'process'

const BURN_SAFETY_KEY = 'discratcher.burnSafety'
const DESIGN_LOCATION_KEY = 'discratcher.holo.designLocation'
const DRIVE_KEY = 'discratcher.drive'

function loadBurnSafety() {
  const defaults = { servoSafeDither: true, maxDarkDutyCycle: 0.65 }
  try {
    const raw = localStorage.getItem(BURN_SAFETY_KEY)
    if (!raw) return defaults
    const parsed = JSON.parse(raw) as Partial<typeof defaults>
    const duty = typeof parsed.maxDarkDutyCycle === 'number' && Number.isFinite(parsed.maxDarkDutyCycle)
      ? Math.min(0.85, Math.max(0.5, Math.round(parsed.maxDarkDutyCycle * 100) / 100))
      : defaults.maxDarkDutyCycle
    return {
      servoSafeDither: typeof parsed.servoSafeDither === 'boolean' ? parsed.servoSafeDither : defaults.servoSafeDither,
      maxDarkDutyCycle: duty,
    }
  } catch {
    return defaults
  }
}

function loadDesignLocation(): string {
  try {
    return localStorage.getItem(DESIGN_LOCATION_KEY) ?? ''
  } catch {
    return ''
  }
}

function loadChosenDrive(): string {
  try {
    return localStorage.getItem(DRIVE_KEY) ?? ''
  } catch {
    return ''
  }
}

/** What the menu bar can ask of the designer. The flags are read when the menu is drawn. */
export interface HoloCommands {
  newDesign: () => void
  openDesign: () => void
  save: () => void
  saveAs: () => void
  /** Back to the designer's start page, asking first about unsaved changes. */
  close: () => void
  exportIso: () => void
  burn: () => void
  /** A design is open, not the designer's start page. */
  editing: () => boolean
  /** Unfolds what the guided tour points at. */
  showForTour: () => void
  /** Disc diameter (cm) the open design is made for. */
  discSize: () => DiscSizeCm
  /** It can be made into a disc: a calibration of its size, something visible. */
  canBurn: () => boolean
  undo: () => void
  redo: () => void
  canUndo: () => boolean
  canRedo: () => boolean
  duplicate: () => void
  remove: () => void
  /** Something is selected that duplicate and delete act on. */
  hasSelection: () => boolean
  /** How the burn page shows the open design: how to look at it, and its picture growing on the disc. */
  burnLook: () => Pick<BurnPlan, 'viewing' | 'picture'>
}

/** What the calibration page can be asked to do from elsewhere. */
export interface CalibrationCommands {
  /** What a written disc holds. */
  inspect: () => Promise<DiscKind>
  /** The burn page for a calibration disc, measured once burned. */
  burn: () => void
  /** Measures the calibration disc in the drive, at once. */
  measure: () => void
  setLevel: (level: 'fast' | 'standard' | 'fine') => void
}

export const useStudio = defineStore('studio', () => {
  const view = ref<View>('home')
  const drives = ref<OpticalDriveInfo[]>([])
  /** The system stopped answering about drives, so an empty list proves nothing. */
  const driveStuck = ref(false)
  /** The drive is busy with a disc it struggles to read and is being left alone a while. */
  const driveBusy = ref(false)
  const presets = ref<DiscGeometryPreset[]>([])
  /** The drive in use, by `keyOf`: the one the user chose while it is plugged in. */
  const driveKey = ref('')
  const chosenDrive = ref(loadChosenDrive())
  /** More than one drive has been plugged in since the app opened, so pages say which one is in use. */
  const severalDrives = ref(false)
  const presetId = ref('')
  const error = ref('')
  /** Name of the long job in flight; the machine has one drive and one output at a time. */
  const job = ref('')
  const holo = shallowRef<HoloCommands | null>(null)
  const calibration = shallowRef<CalibrationCommands | null>(null)
  /** The code the user searched for when calibration was entered from a failed search. */
  const pendingCode = ref('')
  /** A result being pointed at: the disc previews it before anything is chosen. */
  const discPreview = shallowRef<PresetLook | null>(null)
  /** Set to open the designer's new-design dialog on the contributor disc. */
  const thanksOpen = ref(false)
  /** The code field has focus: the disc comes forward and aims at its stamped code. */
  const codeFocus = ref(false)
  const pendingBridgeImports = ref<BridgeImportPayload[]>([])
  const pendingSceneCommands = ref<BridgeSceneCommand[]>([])
  const uiPanels = ref<PluginUiPanelSpec[]>([])
  const viewportEditors = ref<PluginViewportEditorSpec[]>([])
  const pluginCapabilities = ref<string[]>([])

  async function refreshPlugins() {
    try {
      const [list, panels, editors] = await Promise.all([
        call<{ enabled: boolean; platformSupported: boolean; manifest?: { capabilities?: string[] } }[]>('plugins_list', { refreshStatus: false }),
        pluginUiPanels(),
        pluginViewportEditors(),
      ])
      const caps = new Set<string>()
      for (const p of list ?? []) {
        if (p.enabled && p.platformSupported) {
          for (const c of p.manifest?.capabilities ?? []) caps.add(c)
        }
      }
      pluginCapabilities.value = [...caps]
      uiPanels.value = panels ?? []
      viewportEditors.value = editors ?? []
    } catch {
      /* ignore plugin refresh errors in mock/startup */
    }
  }

  function hasPluginCapability(cap: string): boolean {
    return pluginCapabilities.value.includes(cap)
  }

  const drive = computed(() => drives.value.find((d) => keyOf(d) === driveKey.value) ?? null)
  const preset = computed(() => presets.value.find((p) => p.id === presetId.value) ?? presets.value[0] ?? null)

  /** The burn settings. */
  const config = ref(loadBurnSafety())
  watch(
    config,
    (v) => {
      try {
        localStorage.setItem(BURN_SAFETY_KEY, JSON.stringify(v))
      } catch {
        // Storage unavailable; changes still hold for this session.
      }
    },
    { deep: true },
  )

  /** Default parent folder for saving designs. */
  const designLocation = ref(loadDesignLocation())
  watch(designLocation, (v) => {
    try {
      if (v) localStorage.setItem(DESIGN_LOCATION_KEY, v)
      else localStorage.removeItem(DESIGN_LOCATION_KEY)
    } catch {
      // Storage unavailable; next save falls back to Documents.
    }
  })

  /** The library as last read, for the ratings of the calibrations here. */
  const library = shallowRef<CatalogEntry[]>(cachedIndex())
  /** The calibrations here for the disc in the drive, best first. */
  const fitting = computed(() => {
    const d = drive.value
    return d ? calibrationsFor(d.mediaId, presets.value, library.value).filter((c) => (c.preset.media === 'cd') === isCd(d)) : []
  })

  // A disc put in is burned with the best rated calibration here made on its kind, unless the one
  // in use is for it already. Once per disc: what the user picks after that stays.
  let settledFor = ''
  watch([() => normalizeCode(drive.value?.mediaId ?? ''), fitting, job] as const, ([mid, fits]) => {
    if (!mid) settledFor = ''
    if (!mid || mid === settledFor || job.value || !fits.length) return
    settledFor = mid
    if (fits.some((c) => c.preset.id === preset.value?.id)) return
    const first = (presetId.value = fits[0].preset.id)
    if (fits.length < 2) return
    // The ratings may not have been read yet, or be old: look again once they are.
    loadIndex()
      .then((entries) => {
        library.value = entries
        if (!job.value && settledFor === mid && presetId.value === first) presetId.value = fitting.value[0]?.preset.id ?? first
      })
      .catch(() => {}) // Offline: chosen without them.
  })

  // A calibration for the other kind of disc can only fail, so when the disc in the drive
  // changes kind and exactly one calibration fits it, that one is selected.
  watch(
    // The calibrations may load after the drive is first seen.
    [() => (drive.value && drive.value.disc !== 'none' && drive.value.disc !== 'unsupported' ? isCd(drive.value) : null), () => presets.value.length] as const,
    ([cd]) => {
      if (cd === null || (preset.value?.media === 'cd') === cd) return
      const fits = presets.value.filter((p) => (p.media === 'cd') === cd)
      if (fits.length === 1) presetId.value = fits[0].id
    },
  )

  // Every route into a page is recorded, so one back button serves the whole app.
  const trail = ref<View[]>([])
  const canBack = computed(() => trail.value.length > 0)
  let returning = false
  watch(
    view,
    (_, previous) => {
      if (!returning) trail.value.push(previous)
      returning = false
      // A hovered row can vanish without ever reporting that the pointer left it.
      discPreview.value = null
      // Leaving the page drops the code field's focus without a blur event.
      codeFocus.value = false
    },
    { flush: 'sync' },
  )
  function back() {
    const to = trail.value.pop()
    if (!to) return
    returning = true
    view.value = to
  }

  // A disc read in the drive that the calibration in use was not made for: the library opens to
  // pick another. Once per disc, and after the watchers above had their chance to select one.
  watch(
    () => {
      const d = drive.value
      return d && !d.probing && d.disc !== 'none' && d.disc !== 'unsupported' ? `${isCd(d) ? 'cd' : 'dvd'}|${normalizeCode(d.mediaId)}` : ''
    },
    (disc) => {
      const d = drive.value
      const p = preset.value
      if (!disc || !d || !p || job.value) return
      // Burning asks about a mismatch itself, a new disc is calibrated whatever is
      // selected, and a tour is not cut short.
      if (view.value === 'process' || view.value === 'calibrate' || tutorialSession.value) return
      if (isCd(d) !== (p.media === 'cd') || midMismatch(p.mediaId, d.mediaId)) view.value = 'models'
    },
    { flush: 'post' },
  )

  /** The disc in the drive can be written over, so a bad burn costs time rather than a disc. */

  /** Names the drive itself, whatever disc is in it (`OpticalDriveInfo::key`). */
  function keyOf(d: OpticalDriveInfo) {
    return d.key
  }

  /** The user's own choice of drive, kept for next time. */
  function chooseDrive(key: string) {
    driveKey.value = chosenDrive.value = key
    try {
      localStorage.setItem(DRIVE_KEY, key)
    } catch {
      // Storage unavailable; the choice still holds for this session.
    }
  }

  /** Vendor and product of the drive last in use, to know it again should its key change. */
  let lastModel = ''
  const modelOf = (d: OpticalDriveInfo) => `${d.vendor} ${d.product}`
  /** Which drive to use of those found: the chosen one, else the one in use, else the first. */
  function settleDrive() {
    const all = drives.value
    if (all.length > 1) severalDrives.value = true
    if (job.value) {
      // A job stays with its drive: another one must never take over halfway. Some systems name
      // the only drive anew after a burn, and that is still the same drive.
      if (!drive.value && all.length === 1 && modelOf(all[0]) === lastModel) driveKey.value = keyOf(all[0])
    } else if (all.some((d) => keyOf(d) === chosenDrive.value)) {
      driveKey.value = chosenDrive.value
    } else if (!drive.value && all.length) {
      driveKey.value = keyOf(all[0])
    }
    if (drive.value) lastModel = modelOf(drive.value)
  }

  /** Answers in a row without a drive before it counts as gone. */
  const MISSES_BEFORE_GONE = 3
  let misses = 0
  let lastDriveError = ''
  /** `fresh` asks the drive about the disc even when it is the one already known: worth it
   *  for a user's refresh or the end of a job, not for the poll, which a slow disc would cost. */
  async function refreshDrives(fresh = false) {
    let found: OpticalDriveInfo[] = []
    let stuck = false
    try {
      found = await call<OpticalDriveInfo[]>('list_optical_drives', { fresh })
      driveBusy.value = false
      lastDriveError = ''
    } catch (e) {
      // Busy with its disc: the drive and disc are still what they were.
      const message = String(e)
      if (message === 'busy') {
        if (!driveBusy.value) recordDiag('drive', 'busy', { drive: captureDrive(drive.value), view: view.value })
        driveBusy.value = true
        if (drives.value.length) return
      } else {
        // The system stopped answering about drives: the drive may well be plugged in.
        stuck = true
        // Polled every few seconds: one entry per transition into the stuck state, not a flood.
        if (!driveStuck.value || message !== lastDriveError) {
          recordFailure('drive', e, {
            fresh,
            view: view.value,
            ...(job.value ? { job: job.value } : {}),
            drive: captureDrive(drive.value),
          })
        }
        lastDriveError = message
      }
    }
    // A drive busy with a bad sector, or just let go by a job, misses an answer or two
    // without being gone: keep what was known, and only believe it gone when it stays so.
    if (!found.length && drives.value.length && ++misses < MISSES_BEFORE_GONE) return
    if (found.length) misses = 0
    drives.value = found
    driveStuck.value = stuck
    settleDrive()
  }

  async function refreshPresets() {
    presets.value = await call<DiscGeometryPreset[]>('get_presets')
    if (!preset.value && presets.value.length) presetId.value = presets.value[0].id
    if (!presetId.value && presets.value.length) presetId.value = presets.value[0].id
  }

  /** Keeps a calibration of the library on this machine, under the same id. */
  async function download(id: string) {
    const got = await loadPreset(id).catch((e) => {
      throw String(e).includes('404') ? t('models.gone') : t('models.offline')
    })
    await call('save_preset', { preset: got })
    await refreshPresets()
  }

  /** Opens the tray of the drive in use. */
  async function eject() {
    if (!drive.value) return
    await call('eject_disc', { driveId: drive.value.id })
    await refreshDrives(true)
  }

  /** A real burn finished with these parameters, of a design: only now may they be shared. */
  async function markBurned(preset: DiscGeometryPreset) {
    try {
      await call('save_preset', { preset: { ...preset, burnedAt: new Date().toISOString() } })
      await refreshPresets()
    } catch (e) {
      // Only gates sharing later; the burn itself went fine.
      console.warn(e)
    }
  }

  /** Runs a job, surfacing failure in the title bar. A cancel is not a failure. */
  async function run<T>(name: string, f: () => Promise<T>): Promise<T | null> {
    if (job.value) return null
    job.value = name
    error.value = ''
    const began = Date.now()
    try {
      const result = await f()
      recordDiag('studio', 'job-done', {
        ...captureJob(name),
        view: view.value,
        seconds: Math.round((Date.now() - began) / 100) / 10,
      })
      return result
    } catch (e) {
      const m = String(e)
      if (m !== CANCELLED) {
        error.value = m
        recordFailure('studio', e, { ...captureJob(name), view: view.value, drive: captureDrive(drive.value) })
        // The process page shows its own failure; the title bar only speaks when it is not in view.
        if (view.value !== 'process') notifyError(m)
      } else {
        recordDiag('studio', 'job-cancelled', { ...captureJob(name), view: view.value })
      }
      return null
    } finally {
      job.value = ''
    }
  }

  return { fitting, view, drives, driveStuck, driveBusy, presets, driveKey, presetId, drive, preset, config, designLocation, error, job, holo, calibration, canBack, back, pendingCode, discPreview, thanksOpen, codeFocus, severalDrives, chooseDrive, pendingBridgeImports, pendingSceneCommands, uiPanels, viewportEditors, pluginCapabilities, refreshPlugins, hasPluginCapability, keyOf, refreshDrives, refreshPresets, download, eject, markBurned, run }
})
