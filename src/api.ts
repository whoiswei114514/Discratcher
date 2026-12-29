import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { documentDir } from '@tauri-apps/api/path'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { open, save } from '@tauri-apps/plugin-dialog'
import { openUrl, revealItemInDir } from '@tauri-apps/plugin-opener'
import { t } from './i18n'
import type { DiscGeometryPreset } from './types'
import { fetchIndex, fetchPreset, type CatalogEntry } from './catalog'

const inTauri = '__TAURI_INTERNALS__' in window

/** Browser-only stand-in, so the interface can be developed without the native shell. */
const mock = !inTauri && import.meta.env.DEV ? await import('./mock') : null

/** Browser-only development build; there is no native shell to talk to. */
/** What the native side reports when a job is cancelled; compared against, never shown. */
export const CANCELLED = '已取消'

export const isMock = !!mock
export const mockDev = mock

export function call<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  return mock ? (mock.call(cmd, args) as Promise<T>) : invoke<T>(cmd, args)
}

export async function on<T>(event: string, cb: (p: T) => void): Promise<() => void> {
  if (mock) return mock.on(event, cb as (p: unknown) => void)
  return listen<T>(event, (e) => cb(e.payload))
}

export async function loadIndex(): Promise<CatalogEntry[]> {
  return mock ? mock.index() : fetchIndex()
}

export async function loadPreset(id: string): Promise<DiscGeometryPreset> {
  return mock ? mock.preset(id) : fetchPreset(id)
}

/** The page draws the window frame, so these are the only window calls the UI makes. */
export async function windowControl(action: 'minimize' | 'toggleMaximize' | 'close'): Promise<void> {
  if (!inTauri) return
  const w = getCurrentWindow()
  if (action === 'minimize') await w.minimize()
  else if (action === 'toggleMaximize') await w.toggleMaximize()
  else await w.close()
}

/** False where there is no native window, so the restore icon never lies in a browser. */
export async function isWindowMaximized(): Promise<boolean> {
  return inTauri ? getCurrentWindow().isMaximized() : false
}

export async function openInBrowser(url: string) {
  if (mock) mock.openUrl(url)
  else await openUrl(url)
}

let mockPicks = 0

export async function pickImage(): Promise<string | null> {
  if (mock) return ['/Users/demo/artwork.png', '/Users/demo/wide.png'][mockPicks++ % 2]
  const r = await open({
    multiple: false,
    filters: [{ name: t('dialog.imageFilter'), extensions: ['png', 'jpg', 'jpeg', 'webp', 'bmp', 'tiff'] }],
  })
  return typeof r === 'string' ? r : null
}

/** Several pictures at once, in the order the dialog gives them. */
export async function pickImages(): Promise<string[]> {
  if (mock) return ['/Users/demo/frame-2.png', '/Users/demo/frame-3.png']
  const r = await open({
    multiple: true,
    filters: [{ name: t('dialog.imageFilter'), extensions: ['png', 'jpg', 'jpeg', 'webp', 'bmp', 'tiff'] }],
  })
  return Array.isArray(r) ? r : typeof r === 'string' ? [r] : []
}

/** What the page can play: a file of these kinds may still hold a codec it cannot. */
export const VIDEO_EXTENSIONS = ['mp4', 'm4v', 'mov', 'webm']

export async function pickVideo(): Promise<string | null> {
  if (mock) return '/Users/demo/clip.webm'
  const r = await open({ multiple: false, filters: [{ name: t('dialog.videoFilter'), extensions: VIDEO_EXTENSIONS }] })
  return typeof r === 'string' ? r : null
}

/** A depth model the user already has. */
export async function pickDepthModel(): Promise<string | null> {
  if (mock) return '/Users/demo/depthanythingv2.onnx'
  const r = await open({ multiple: false, filters: [{ name: 'ONNX', extensions: ['onnx'] }] })
  return typeof r === 'string' ? r : null
}

/** Where to write a rendered picture. */
export async function pickPngSave(defaultPath: string): Promise<string | null> {
  if (mock) return `/Users/demo/${defaultPath}`
  return save({ defaultPath, filters: [{ name: 'PNG', extensions: ['png'] }] })
}

let mockModels = 0

export async function pickModel(extraExtensions: string[] = []): Promise<string | null> {
  if (mock) return ['/Users/demo/star.obj', '/Users/demo/gem.glb'][mockModels++ % 2]
  const exts = [...new Set(['obj', 'gltf', 'glb', ...extraExtensions.map((e) => e.replace(/^\./, '').toLowerCase()).filter(Boolean)])]
  const r = await open({
    multiple: false,
    filters: [{ name: t('dialog.modelFilter'), extensions: exts }],
  })
  return typeof r === 'string' ? r : null
}

export async function pickPluginZip(): Promise<string | null> {
  if (mock) return '/Users/demo/sample-plugin.zip'
  const r = await open({
    multiple: false,
    filters: [{ name: 'Plugin ZIP (.zip)', extensions: ['zip'] }],
  })
  return typeof r === 'string' ? r : null
}

export async function pickPluginFolder(): Promise<string | null> {
  if (mock) return '/Users/demo/sample-plugin'
  const r = await open({ directory: true, multiple: false })
  return typeof r === 'string' ? r : null
}

export async function pickHostApp(kind: 'file' | 'directory', filter?: { name: string; extensions: string[] }): Promise<string | null> {
  if (mock) return kind === 'directory' ? '/Applications/HostApp' : '/Applications/HostApp/app'
  const r = await open({
    directory: kind === 'directory',
    multiple: false,
    ...(kind === 'file' && filter && filter.extensions.length ? { filters: [filter] } : {}),
  })
  return typeof r === 'string' ? r : null
}

export interface PluginUiPanelSpec {
  pluginId: string
  pluginName: string
  pluginNameZh?: string | null
  priority: number
  slot: string
  slots?: string[]
  title?: string | null
  titleZh?: string | null
  collapsible?: boolean
  collapsibleInSlots?: string[]
  controls: Record<string, unknown>[]
}

export const pluginUiPanels = () => call<PluginUiPanelSpec[]>('plugin_ui_panels')

export interface PluginViewportEditorSpec {
  pluginId: string
  pluginVersion: string
  pluginName: string
  pluginNameZh?: string | null
  priority: number
  id: string
  entry: string
  title?: string | null
  titleZh?: string | null
  target: string
  activeWhen?: Record<string, unknown> | null
  options?: Record<string, unknown> | null
}

export const pluginViewportEditors = () => call<PluginViewportEditorSpec[]>('plugin_viewport_editors')
export const pluginReadUiAsset = (id: string, entry: string) => call<string>('plugin_read_ui_asset', { id, entry })

/** A design folder to open. */
export async function pickDesign(): Promise<string | null> {
  if (mock) return mock.lastDesignDir()
  const r = await open({ directory: true, multiple: false })
  return typeof r === 'string' ? r : null
}

/** A design on the app's list of ones opened or saved before. */
export interface RecentDesign {
  dir: string
  openedMs: number
  /** The folder still holds a design. */
  found: boolean
  /** Its thumbnails as data URLs, made when it was last saved: as designed, and as solved and seen. */
  thumb?: string
  thumbSeen?: string
}

/** Show a file or folder in Finder or the file manager. */
export async function revealPath(path: string): Promise<void> {
  if (mock) return
  await revealItemInDir(path)
}

let mockLocations = 0

/** A parent folder to place a new design folder inside. */
export async function pickFolder(defaultPath?: string): Promise<string | null> {
  if (mock) return ['/Users/demo/Documents', '/Users/demo/Desktop'][mockLocations++ % 2]
  const r = await open({ directory: true, multiple: false, ...(defaultPath ? { defaultPath } : {}) })
  return typeof r === 'string' ? r : null
}

/** Default parent folder for saving designs. */
export async function defaultDesignLocation(): Promise<string> {
  if (mock) return '/Users/demo/Documents'
  try {
    return await documentDir()
  } catch {
    return ''
  }
}

export interface TempDirInfo {
  /** Where working files are put now. */
  path: string
  /** A folder was chosen rather than the system's. */
  custom: boolean
  /** One was chosen but is gone, so the system's is used. */
  missing: boolean
}

export const tempDirInfo = () => call<TempDirInfo>('temp_dir_info')
/** `null` goes back to the system's folder. */
export const setTempDir = (path: string | null) => call<TempDirInfo>('set_temp_dir', { path })

export async function pickDataPath(defaultPath: string): Promise<string | null> {
  if (mock) return `/Users/demo/${defaultPath}`
  return save({ defaultPath, filters: [{ name: t('dialog.dataFilter'), extensions: ['json'] }] })
}

/** Files of any kind to write on the disc beside the picture. */
export async function pickDataSources(): Promise<string[]> {
  if (mock) return ['/Users/demo/music/song.mp3']
  const r = await open({ multiple: true })
  return Array.isArray(r) ? r : typeof r === 'string' ? [r] : []
}

/** A calibration file to import: one exported from here, or DiscImageStudio's presets. */
export async function pickDataFile(): Promise<string | null> {
  if (mock) return '/Users/demo/disc-presets.json'
  const r = await open({ multiple: false, filters: [{ name: t('dialog.presetFilter'), extensions: ['json'] }] })
  return typeof r === 'string' ? r : null
}

export async function pickSavePath(defaultPath: string): Promise<string | null> {
  if (mock) return `/Users/demo/${defaultPath}`
  return save({ defaultPath, filters: [{ name: t('dialog.isoFilter'), extensions: ['iso'] }] })
}
