// Development stand-in for the native commands. Never bundled into the Tauri app.
import type { CatalogEntry } from './catalog'
import { DEFAULT_DISTANCE_MM, DEFAULT_HEAD_SPAN_MM, DEFAULT_TILT_DEG, LAMP_HELD_MM } from './holo/constants'
import { buildMockGemBuffer, buildSampleStarBuffer } from './holo/sampleMesh'
import { sceneToDiscVec3, viewerEyeDiscMm } from './holo/scene'
import type { DiscGeometryPreset } from './types'
const handlers = new Map<string, Set<(p: unknown) => void>>()
const emit = (e: string, p: unknown) => handlers.get(e)?.forEach((h) => h(p))
export function on(e: string, cb: (p: unknown) => void) {
  if (!handlers.has(e)) handlers.set(e, new Set())
  handlers.get(e)!.add(cb)
  return () => handlers.get(e)!.delete(cb)
}
// Set from the console to try each state: 'none', 'blank', 'mini', 'written', 'cd', 'rw' or 'probing'.
declare global { var __mockDisc: string | undefined }
const media = () => globalThis.__mockDisc ?? 'none'
/** Browser-only: put a disc in the mock drive so the whole flow can run. */
export function setMockDisc(state: 'none' | 'blank' | 'mini' | 'written' | 'cd' | 'rw' | 'probing') {
  globalThis.__mockDisc = state
}
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms))
const demo = {
  id: 'mock-reference',
  driveModel: 'HL-DT-ST DVDRAM GUD1N 1.01', mediaId: 'CMC MAG. AM3', stamperCode: 'CMDR47G-CFMWMO3-0237 L110',
  totalSectors: 2295104, channelBitLengthNm: 133.3, innerRadiusMm: 24.173325346, outerRadiusMm: 57.878686008,
  pitchLinear: -1.85716e-5, pitchQuadratic: 1.191945e-4, pitchCubic: -1.373621e-4, basePitchUm: 0.7340606,
  rmsResidualDeg: 0.402, measuredSpanMm: [25.292, 56.914], createdAt: '2026-11-06T21:53:00+08:00',
}
/** Two sequences: one bright at the top of the disc, one dark for the rest. */
function mockWeights(grid: number): ArrayBuffer {
  // One option layer, then the flat layer, left empty (`turntable::weight_layers`).
  const out = new Uint8Array(8 + 2 * grid * grid * 4)
  new Uint32Array(out.buffer, 0, 2).set([grid, 2])
  for (let i = 0; i < grid * grid; i++) {
    const top = Math.floor(i / grid) < grid / 4 && Math.abs((i % grid) / grid - 0.5) < 0.1
    out.set(top ? [255, 0] : [0, 255], 8 + i * 4)
  }
  return out.buffer
}
function mockTables(): ArrayBuffer {
  const [options, gt, gr, groove] = [2, 400, 64, 64]
  // No carve levels in the mock (`turntable::response_tables`).
  const out = new ArrayBuffer(28 + (options * gt * gr + groove) * 12)
  new Uint32Array(out, 0, 5).set([options, gt, gr, groove, 0])
  new Float32Array(out, 20, 2).set([2, 0.01])
  const rgb = new Float32Array(out, 28)
  for (let i = 0; i < gt * gr; i++) {
    const g = (Math.floor(i / gr) / (gt - 1)) * 2
    const v = Math.exp(-(((g - 0.35) / 0.12) ** 2))
    rgb.set([v, v * 0.8, v * 0.6], i * 3)
  }
  return out
}
let saved: { id: string }[] = []
const log: { id: string }[] = []
let stop = false
const compositions = new Map<string, unknown>()
const holoScenes = new Map<string, string>()
/** The user's saved templates, by name: each a design's scene as JSON. */
const templates = new Map<string, string>()
/** A template downloaded from the library keeps the entry it came from. */
const templateSources = new Map<string, unknown>()
let lastSavedDesignDir = '/Users/demo/Documents/My design'
// One that was moved away, to try relocating.
let recentDesigns: { dir: string; openedMs: number }[] = [{ dir: '/Users/demo/Old/Moved design', openedMs: Date.now() - 86400000 }]
function rememberRecent(dir: string) {
  recentDesigns = [{ dir, openedMs: Date.now() }, ...recentDesigns.filter((r) => r.dir !== dir)].slice(0, 12)
}
const listRecents = () => recentDesigns.map((r) => ({ ...r, found: holoScenes.has(r.dir) }))
export function lastDesignDir(): string {
  return lastSavedDesignDir
}
const normalizeDir = (p: string) => p.replace(/[\\/]+$/, '')
const disc = (size: number, dark: number) => {
  const c = document.createElement('canvas')
  c.width = c.height = size
  const g = c.getContext('2d')!
  const s = size / 2
  g.translate(s, s)
  g.fillStyle = '#e8e8e8'
  g.beginPath(); g.arc(0, 0, s * 0.98, 0, 7); g.fill()
  for (let i = 0; i < 12; i++) {
    g.rotate(Math.PI / 6)
    g.fillStyle = `rgb(${dark},${dark},${dark})`
    g.beginPath(); g.ellipse(s * 0.62, 0, s * 0.22, s * 0.06, 0, 0, 7); g.fill()
  }
  g.globalCompositeOperation = 'destination-out'
  g.beginPath(); g.arc(0, 0, s * 0.25, 0, 7); g.fill()
  return c.toDataURL()
}
// Set from the console to try a failed connection.
declare global { var __mockOffline: boolean | undefined; var __mockCalibrationFails: boolean | undefined }
/** Contributions "opened on GitHub" while in the browser, so the library can return them. */
const contributed: DiscGeometryPreset[] = []
const library = () => [{ ...demo, id: 'issue-1', mediaId: 'DEMO', brand: 'Verbatim', basePitchUm: 0.7401, stamperCode: 'TEST-0001 A', measuredSpanMm: [25.3, 56.9] as [number, number] } as DiscGeometryPreset, ...contributed]
/** The published index: search fields only, the way the workflow splits it. */
export async function index(): Promise<CatalogEntry[]> {
  await wait(300)
  if (globalThis.__mockOffline) throw new Error('offline')
  const [demo, ...mine] = library()
  const entry = (p: DiscGeometryPreset, contributor: string, rating: CatalogEntry['rating']): CatalogEntry => ({
    id: p.id, stamperCode: p.stamperCode, mediaId: p.mediaId, brand: p.brand ?? '', basePitchUm: p.basePitchUm,
    size: p.outerRadiusMm > 45 ? 12 : 8, createdAt: p.createdAt, contributor, verified: true, rating,
  })
  return [entry(demo, 'demo-user', { average: 4.5, count: 6 }), ...mine.map((p) => entry(p, 'you', null))]
}
/** The published folder for one calibration: everything the app needs to burn it. */
export async function preset(id: string): Promise<DiscGeometryPreset> {
  await wait(200)
  if (globalThis.__mockOffline) throw new Error('offline')
  const hit = library().find((p) => p.id === id)
  if (!hit) throw new Error('HTTP 404')
  return hit
}
declare global { var __mockOpened: string | undefined; var __mockExported: string | undefined }
declare global { var __mockLocales: { name: string; content: string }[] | undefined }
export const openUrl = (url: string) => {
  globalThis.__mockOpened = url
  // A contribution is a pre-filled issue form. Keep what it carries so a later search
  // finds it: the point of the browser flow is to walk calibration → contribution.
  try {
    const raw = new URL(url).searchParams.get('data')
    if (!raw) return
    const data = JSON.parse(raw)
    if ('score' in data) return
    if (contributed.some((p) => p.stamperCode === data.stamperCode)) return
    contributed.push({ ...data, id: `issue-mock-${contributed.length + 1}` } as DiscGeometryPreset)
  } catch {
    // A malformed form is the caller's bug; the flow itself still succeeded.
  }
}
export async function call(cmd: string, a: Record<string, any>): Promise<unknown> {
  switch (cmd) {
    case 'list_optical_drives': {
      const m = media()
      const probing = m === 'probing'
      const totalSectors = m === 'cd' ? 359843 : m === 'mini' ? 713936 : 2295104
      return [{ id: '', vendor: 'HL-DT-ST', product: 'DVDRAM GUD1N', revision: '1.01', mediaPresent: m !== 'none', mediaType: m === 'none' ? 'None' : m === 'cd' ? 'CD-R' : m === 'rw' || probing ? 'DVD+RW' : 'DVD-R', mediaId: m === 'none' || probing ? '' : 'CMC MAG. AM3', totalSectors, isBlank: m === 'blank' || m === 'mini' || m === 'cd', writeSpeeds: probing ? [] : m === 'cd' ? [10, 16, 24] : m === 'rw' ? [2, 4] : undefined, supported: m !== 'none' && !probing, disc: m === 'none' || probing ? 'none' : m === 'rw' ? 'erasable' : 'blank', rewritable: m === 'rw', probing }]
    }
    case 'eject_disc': setMockDisc('none'); return null
    case 'user_locales': return { dir: '/Users/demo/Library/Application Support/discratcher/locales', files: globalThis.__mockLocales ?? [], problems: [] }
    case 'inspect_disc':
      return ({ none: 'none', cd: 'blank', blank: 'blank', mini: 'blank', written: 'calibration', rw: 'other' } as Record<string, string>)[media()] ?? 'none'
    case 'check_calibration_disc':
      return { sectors: media() === 'mini' ? 713936 : 2295104, foreign: false, unreadable: 0 }
    case 'get_presets': return saved
    case 'save_preset': saved = [...saved.filter((p) => p.id !== a.preset.id), a.preset]; return null
    case 'delete_preset': saved = saved.filter((p) => p.id !== a.id); return null
    case 'export_preset': globalThis.__mockExported = a.path; return null
    case 'export_dis_preset': globalThis.__mockExported = a.path; return 0.42
    case 'holo_data_area': {
      // About 60 MB a file, laid out from 24.17 mm on the reference disc.
      const n = a.data.sources.length, bytes = n * 60 * 2 ** 20
      const needed = Math.sqrt(24.17 ** 2 + bytes / 2048 * 38688 * 133.3e-6 * 0.734e-3 / Math.PI)
      const outer = a.data.outerMm ?? needed
      if (outer < needed - 1e-3) throw `数据区外沿 ${outer.toFixed(1)} mm 装不下所选文件，至少需要 ${needed.toFixed(1)} mm`
      return { files: n, bytes, neededMm: needed, outerMm: outer, pictureLost: (outer ** 2 - 24.17 ** 2) / (57.88 ** 2 - 24.17 ** 2), capacityBytes: Math.round((outer ** 2 - 24.17 ** 2) * Math.PI / 0.734e-3 / (38688 * 133.3e-6) * 2048) }
    }
    case 'read_preset_file': return [
      { name: 'CMC MAG. AM3 (56-rung Full-Span Cubic)', preset: { ...demo, id: '', stamperCode: '', mediaId: '', driveModel: '', createdAt: '' } },
      { name: 'Ritek F1', preset: { ...demo, id: '', stamperCode: '', mediaId: '', driveModel: '', createdAt: '', innerRadiusMm: 24.0631, outerRadiusMm: 58.1981, pitchLinear: 0, pitchQuadratic: 0, pitchCubic: 0, basePitchUm: 0.7453 } },
    ]
    case 'complete_preset': {
      const p = a.preset
      if (![p.innerRadiusMm, p.outerRadiusMm, p.channelBitLengthNm, p.pitchLinear, p.pitchQuadratic, p.pitchCubic].every(Number.isFinite) || !(p.totalSectors > 0)) throw '参数不完整，请填写全部数值'
      if (!(p.outerRadiusMm > p.innerRadiusMm)) throw '参数无法构成有效的螺旋轨道，请检查半径和轨距系数'
      return { ...p, basePitchUm: p.basePitchUm || 0.74 }
    }
    case 'analyze_artwork':
      return { width: 2048, height: String(a.imagePath).includes('wide') ? 1024 : 2048, darkRatio: 0.41, suggestInvert: true, maxBlackRunPx: 86, thumbnail: disc(256, 30) }
    case 'preview_texture': {
      // An "F" over a gradient, so turns and mirroring are easy to see; "wide" pictures are 2:1.
      const n = 512, d = new Uint8Array(n * n * 2), wide = String(a.imagePath).includes('wide')
      for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) {
        const i = (y * n + x) * 2
        const f = (x > 120 && x < 180 && y > 100 && y < 420) || (x > 120 && x < 400 && y > 100 && y < 160) || (x > 120 && x < 330 && y > 240 && y < 290)
        d[i] = f ? 0 : wide ? 255 - (x / n) * 135 : 120 + (x / n) * 135
        d[i + 1] = wide && Math.hypot(x - 256, y - 256) > 250 ? 0 : 255
      }
      await wait(30)
      return d.buffer
    }
    case 'save_composition': compositions.set(a.path, JSON.stringify(a.layers)); return null
    case 'open_composition': {
      const c = compositions.get(a.path)
      if (!c) throw '不是 Discratcher 构图文件'
      return JSON.parse(c as string)
    }
    case 'simulate_disc_preview':
      await wait(60)
      return disc(a.previewSize, a.config.servoSafeDither ? 90 : 0)
    case 'build_carved_iso': {
      const sectors = a.discSectors ?? a.config.preset.totalSectors ?? 2295104
      for (let p = 0; p <= 100; p += 5) { emit('carve://progress', { percent: p, mbPerS: 512, maxSectorDarkRatio: 0.652 }); await wait(40) }
      return { summary: { outputIsoPath: a.config.outputIsoPath, totalSectors: sectors, bytes: sectors * 2048, elapsedSeconds: 9.2, mbPerS: 511, meanDarkRatio: 0.21, maxSectorDarkRatio: 0.652, maxDarkRunBytes: 2, servoSafe: true, limitOk: true }, audit: { sectors, foreignBytes: 0, maxSectorDarkRatio: 0.652, worstLba: 912344 } }
    }
    case 'start_calibration': {
      const rungs = []
      stop = false
      for (let i = 0; i < a.maxTargets; i++) {
        if (stop) { stop = false; throw '已取消' }
        if (globalThis.__mockCalibrationFails && i === 3) throw '主轴不稳定'
        const x = i / (a.maxTargets - 1)
        const e = { rungIndex: i, totalRungs: a.maxTargets, lba: 45888 + x * 2157000 | 0, radiusMm: 25.3 + 31.6 * x, phaseDeg: i * 37 % 360, sigmaDeg: 0.2, unwrappedTurns: i * 300, constPitchResidualDeg: Math.sin(x * 6) * 1.1, cubicPitchResidualDeg: null as number | null, spindlePeriodMs: 25.474 + Math.sin(i) * 0.004, chi2PerDof: 1 }
        rungs.push(e); emit('calib://rung-progress', e); emit('calib://status', `第 ${i + 1} / ${a.maxTargets} 阶`); await wait(40)
      }
      rungs.forEach((r, i) => (r.cubicPitchResidualDeg = Math.sin(i * 2.1) * 0.35))
      return { preset: { ...demo, id: '' }, rungs, constantRmsDeg: 0.715, cubicRmsDeg: 0.402, spindlePeriodMs: 25.474, suspect: false }
    }
    case 'add_calibration_record': log.push(a.record); return null
    case 'cancel_job': stop = true; return null
    case 'holo_load_mesh': {
      const p = String(a.path ?? '')
      if (p.includes('missing') || p.includes('nonexistent')) {
        throw `找不到模型文件：${p}`
      }
      await wait(25)
      return p.toLowerCase().includes('gem') ? buildMockGemBuffer() : buildSampleStarBuffer()
    }
    case 'holo_scene_weights':
      return (globalThis as { __weights?: ArrayBuffer }).__weights ?? mockWeights(Number((a.options as { grid: number; stride?: number }).grid) / ((a.options as { stride?: number }).stride ?? 1))
    case 'thanks_kit':
      return { picture: a.png, lotus: '/Users/demo/Library/Caches/thanks/lotus.obj', leaf: '/Users/demo/Library/Caches/thanks/lotus-leaf.obj' }
    case 'design_thumb_save':
      return null
    case 'dev_image_save':
      return '/Users/demo/Library/Caches/dev/design.png'
    case 'holo_prepare':
      return null
    case 'holo_response_tables':
      return (globalThis as { __tables?: ArrayBuffer }).__tables ?? mockTables()
    case 'holo_build_scene_iso': {
      await wait(300)
      const sectors = a.discSectors ?? a.preset?.totalSectors ?? 2295104
      return { outputIsoPath: a.outputIsoPath, totalSectors: sectors, usage: [] }
    }
    case 'design_recents':
      return listRecents()
    case 'design_forget_recent':
      recentDesigns = recentDesigns.filter((r) => r.dir !== a.dir)
      return listRecents()
    case 'design_relocate_recent': {
      const dir = normalizeDir(String(a.dir ?? ''))
      if (!holoScenes.has(dir)) throw '这个文件夹不是设计'
      const at = recentDesigns.find((r) => r.dir === a.old)
      recentDesigns = recentDesigns.filter((r) => r.dir !== dir || r === at)
      if (at) at.dir = dir
      else rememberRecent(dir)
      return listRecents()
    }
    case 'design_folder_state': {
      const dir = normalizeDir(String(a.dir ?? ''))
      return holoScenes.has(dir) ? 'design' : 'missing'
    }
    case 'design_save': {
      const dir = normalizeDir(String(a.dir ?? ''))
      holoScenes.set(dir, JSON.stringify(a.scene))
      lastSavedDesignDir = dir
      rememberRecent(dir)
      return a.scene
    }
    case 'design_rename': {
      const dir = normalizeDir(String(a.dir ?? ''))
      const name = String(a.name ?? '').trim()
      if (!name) throw '名称不能为空'
      if (!holoScenes.has(dir)) throw '这个文件夹不是设计'
      const next = `${dir.slice(0, dir.lastIndexOf('/'))}/${name}`
      if (next === dir) return dir
      if (holoScenes.has(next)) throw '同名文件夹已存在'
      holoScenes.set(next, holoScenes.get(dir)!)
      holoScenes.delete(dir)
      for (const r of recentDesigns) if (r.dir === dir) r.dir = next
      if (lastSavedDesignDir === dir) lastSavedDesignDir = next
      return next
    }
    case 'design_templates':
      return [...templates].map(([name, json]) => ({ name, description: JSON.parse(json).description ?? null, source: templateSources.get(name) ?? null })).sort((x, y) => x.name.toLowerCase().localeCompare(y.name.toLowerCase()))
    case 'design_template_save':
      if (templateSources.has(String(a.name))) throw '该名称已被模板库中的模板使用'
      templates.set(String(a.name), JSON.stringify(a.scene))
      return null
    case 'design_template_delete':
      if (!templates.delete(String(a.name))) throw '找不到这个模板'
      templateSources.delete(String(a.name))
      return null
    case 'design_template_open': {
      const raw = templates.get(String(a.name))
      if (!raw) throw '找不到这个模板'
      return { scene: JSON.parse(raw), dir: null }
    }
    case 'community_index':
      return { offline: false, templates: [
        { id: '3', version: 1, rev: 'mock', name: '星空', description: '顶光下的整盘星空', author: { login: 'demo', id: 1, name: '演示' }, lampMm: [0, 150, 400], distanceMm: 350, thumb: 'thumbs/3-1.png', size: 120000, files: [], license: 'CC-BY-4.0', issue: 3 },
        { id: '5', version: 2, rev: 'mock', name: '旋转立方', description: '', author: { login: 'cube', id: 2, name: null }, lampMm: [150, 0, 400], distanceMm: 350, thumb: 'thumbs/5-2.png', size: 80000, files: [], license: 'CC-BY-4.0', issue: 5 },
      ] }
    case 'community_thumb': {
      const hue = String(a.path).includes('3-') ? 260 : 30
      return `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="hsl(${hue} 60% 40%)"/><circle cx="5" cy="5" r="3" fill="none" stroke="white" stroke-width="0.4"/></svg>`)}`
    }
    case 'community_template_download': {
      const scene = { version: 3, positions: [{ id: 'p1', name: '', phiDeg: 0, crops: [], items: [] }], lampMm: a.template.lampMm, distanceMm: a.template.distanceMm }
      // Kept beside the user's own, an older version giving way.
      for (const [k, v] of templateSources) if ((v as { id: string }).id === a.template.id) (templateSources.delete(k), templates.delete(k))
      const folder = `${a.template.id}-${a.template.version}`
      templates.set(folder, JSON.stringify(scene))
      templateSources.set(folder, a.template)
      return folder
    }
    case 'community_export':
      return `/Users/demo/Library/Caches/submissions/${a.name}.zip`
    case 'design_open': {
      const rawPath = String(a.path ?? '')
      const isDesignJson = /[\\/]design\.json$/i.test(rawPath)
      const isJsonFile = rawPath.toLowerCase().endsWith('.json')
      const dir = normalizeDir(isDesignJson ? rawPath.replace(/[\\/]design\.json$/i, '') : rawPath)
      const raw = holoScenes.get(dir) ?? holoScenes.get(rawPath)
      if (raw) {
        if (!isJsonFile || isDesignJson) rememberRecent(dir)
        return { scene: JSON.parse(raw), dir: isJsonFile && !isDesignJson ? null : dir }
      }
      if (isJsonFile && !isDesignJson) {
        return {
          scene: {
            version: 1,
            positions: [{ id: 'p1', name: '', phiDeg: 0, order: ['o1'] }],
            objects: [{
              id: 'o1',
              path: 'builtin:star',
              name: 'Legacy star',
              visible: true,
              positionMm: [0, 40, 0],
              rotationDeg: [0, 0, 0],
              scaleMm: [20, 20, 20],
              positionId: 'p1',
            }],
            images: [],
          },
          dir: null,
        }
      }
      throw '这个文件夹不是设计'
    }
    case 'holo_sync_live_scene':
      return null
    case 'blender_status':
      return {
        bridgeRunning: true,
        port: 47821,
        bridgeUrl: 'http://127.0.0.1:47821',
        mcpUrl: 'http://127.0.0.1:47821/mcp',
        lastError: null,
        blenderPath: 'D:\\SteamLibrary\\steamapps\\common\\Blender\\blender.exe',
        blenderDetected: true,
        addonInstalled: false,
        addonDir: 'C:\\Users\\demo\\AppData\\Roaming\\Blender Foundation\\Blender\\4.5\\scripts\\addons\\discratcher_bridge',
      }
    case 'blender_set_path':
      return {
        bridgeRunning: true,
        port: 47821,
        bridgeUrl: 'http://127.0.0.1:47821',
        mcpUrl: 'http://127.0.0.1:47821/mcp',
        lastError: null,
        blenderPath: String(a.path ?? ''),
        blenderDetected: true,
        addonInstalled: false,
        addonDir: 'C:\\Users\\demo\\AppData\\Roaming\\Blender Foundation\\Blender\\4.5\\scripts\\addons\\discratcher_bridge',
      }
    case 'blender_install_addon':
      return {
        bridgeRunning: true,
        port: 47821,
        bridgeUrl: 'http://127.0.0.1:47821',
        mcpUrl: 'http://127.0.0.1:47821/mcp',
        lastError: null,
        blenderPath: 'D:\\SteamLibrary\\steamapps\\common\\Blender\\blender.exe',
        blenderDetected: true,
        addonInstalled: true,
        addonDir: 'C:\\Users\\demo\\AppData\\Roaming\\Blender Foundation\\Blender\\4.5\\scripts\\addons\\discratcher_bridge',
      }
    case 'blender_launch':
      return null
    case 'blender_import_blend': {
      const payload = { ok: true, kind: 'model', path: '/Users/demo/star.obj', name: a.req?.name ?? 'blend' }
      emit('blender://import', payload)
      return payload
    }
    case 'list_sequence_dir':
      return ['/Users/demo/seq_0001.png', '/Users/demo/seq_0002.png', '/Users/demo/seq_0003.png', '/Users/demo/seq_0004.png']
    case 'koikatsu_status':
      return {
        gameDir: 'E:\\恋活\\KoikatsuSunshine',
        gameDetected: true,
        studioExe: 'E:\\恋活\\KoikatsuSunshine\\CharaStudio.exe',
        gameExe: 'E:\\恋活\\KoikatsuSunshine\\KoikatsuSunshine.exe',
        bepinexInstalled: true,
        pluginInstalled: false,
        pluginPath: null,
        cscAvailable: true,
      }
    case 'koikatsu_set_dir':
      return {
        gameDir: String(a.path ?? ''),
        gameDetected: true,
        studioExe: `${String(a.path ?? '')}\\CharaStudio.exe`,
        gameExe: `${String(a.path ?? '')}\\KoikatsuSunshine.exe`,
        bepinexInstalled: true,
        pluginInstalled: false,
        pluginPath: null,
        cscAvailable: true,
      }
    case 'koikatsu_install_plugin':
      return {
        gameDir: 'E:\\恋活\\KoikatsuSunshine',
        gameDetected: true,
        studioExe: 'E:\\恋活\\KoikatsuSunshine\\CharaStudio.exe',
        gameExe: 'E:\\恋活\\KoikatsuSunshine\\KoikatsuSunshine.exe',
        bepinexInstalled: true,
        pluginInstalled: true,
        pluginPath: 'E:\\恋活\\KoikatsuSunshine\\BepInEx\\plugins\\DiscratcherBridge\\DiscratcherKoikatsuBridge.dll',
        cscAvailable: true,
      }
    case 'koikatsu_launch':
      return null
    case 'cache_iso_path': return `/cache/${a.name}`
    case 'iso_cache_info': return { dir: '/cache', files: 0, totalBytes: 0 }
    case 'clear_cached_isos': return { files: 0, bytes: 0 }
    case 'burn_iso_to_drive':
      stop = false
      if (!a.testWrite && a.performOpc !== false) {
        emit('burn://progress', { phase: 'write', percent: 0, message: '校准激光功率 (OPC)…' })
        await wait(300)
      }
      for (let p = 0; p <= 100; p += 4) {
        if (stop) { stop = false; throw '已取消' }
        const prefix = a.testWrite ? '模拟写入 (Test Write)' : '写入数据'
        emit('burn://progress', { phase: 'write', percent: p, message: `${prefix} · ${a.speed ?? 4}.0x (${((a.speed ?? 4) * 1.385).toFixed(1)} MB/s)` })
        await wait(250)
      }
      if (!a.testWrite) globalThis.__mockDisc = 'written'
      return null
    case 'read_burn_debug_log':
      return { dir: '/cache', tailLimit: 200, files: {} }
    default: return null
  }
}
