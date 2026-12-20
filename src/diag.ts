// Privacy-conscious diagnostics for issue reports. Everything stays in memory for the
// session: no storage, no background work and no network until the user opens a prefilled
// GitHub form themselves. Strings are scrubbed before they can leave through that URL.
import { call, openInBrowser } from './api'
import { bugReportUrl } from './catalog'
import type { DiscUse, OpticalDriveInfo } from './types'

const MAX_EVENTS = 300
const MAX_AGE_MS = 10 * 60 * 1000
const MAX_TEXT_BYTES = 5500
const MAX_URL_LENGTH = 6500
const MAX_STRING_LENGTH = 240
const startedAtMs = Date.now()
const startedAt = new Date(startedAtMs).toISOString()

/** The safe part of a drive, the only shape allowed into a diagnostic event. */
export interface DriveSnapshot {
  vendor?: string
  product?: string
  revision?: string
  mediaType?: string
  mediaId?: string
  disc?: DiscUse
  mediaPresent?: boolean
  /** The disc can be written over (rewritable media), not the drive's device path. */
  overwritable?: boolean
  writeSpeeds?: number[]
  maxWriteSpeed?: number
  probing?: boolean
}

/** A small, safe description of the running job. */
export interface JobSnapshot {
  job: string
  stepCount?: number
  writeStep?: number
}

interface StoredEvent {
  /** Wall-clock time, used only to expire old events. */
  at: number
  /** Relative seconds since this process started: what gets exported. */
  t: number
  area: string
  event: string
  data?: Record<string, unknown>
}

const events: StoredEvent[] = []

const DISC_USES: readonly DiscUse[] = ['none', 'unsupported', 'blank', 'erasable', 'written']

/** Keys never copied into an exported event: paths, user content, device and auth data. */
const BLOCKED_KEYS = new Set([
  'id', 'driveid', 'deviceid', 'device', 'path', 'file', 'filename', 'filepath', 'output', 'outputpath',
  'isopath', 'dir', 'folder', 'directory', 'name', 'label', 'title', 'design', 'designname', 'user',
  'username', 'home', 'host', 'hostname', 'serial', 'serialnumber', 'overwriteid', 'url', 'uri', 'token',
  'secret', 'password', 'key', 'query', 'content', 'text', 'snippet', 'image', 'picture', 'thumbnail',
  'volume', 'volumes', 'storagelabel', 'raw', 'input', 'note', 'description', 'comment', 'comments',
  'stamper', 'stampercode', 'brand', 'code',
])

/** The only string fields allowed in generic event data; every one is scrubbed and clipped. */
const SAFE_STRING_KEYS = new Set([
  'kind', 'reason', 'status', 'phase', 'step', 'job', 'view', 'error', 'message', 'area', 'event',
  'drivemodel', 'media', 'mediaid', 'mediatype', 'vendor', 'product', 'revision', 'os', 'arch', 'line',
  'action', 'found', 'level', 'specproblem',
])

function clip(text: string, max = MAX_STRING_LENGTH) {
  return text.length > max ? `${text.slice(0, max - 1)}…` : text
}

function byteLength(text: string) {
  try {
    return new TextEncoder().encode(text).length
  } catch {
    return text.length
  }
}

/**
 * Removes or replaces everything that can identify a machine, person or file before text is
 * exported: URLs (with any query or token), home and temp folders, absolute paths, user names,
 * host names, serial/device IDs, auth tokens and emails. Unrecognised strings still pass
 * through; callers should prefer structured, whitelisted fields.
 */
export function scrubText(input: unknown): string {
  let s = typeof input === 'string' ? input : String(input ?? '')
  s = s.replace(/[\u0000-\u0008\u000B\u000C\u000E-\u001F]/g, ' ')

  // URLs and their query strings/tokens.
  s = s.replace(/\bfile:\/\/[^\s"'<>]+/gi, '<path>')
  s = s.replace(/\b(?:https?|wss?|ftp):\/\/[^\s"'<>]+/gi, '<url>')

  // Windows paths, UNC/device paths, and environment shortcuts before generic POSIX paths.
  s = s.replace(/\b[A-Za-z]:[\\/](?:Users|Documents and Settings)[\\/][^\n\r"'<>|?*]*?(?=$|[\n\r"'<>|?*]|[:(]|[;,)]|:\s)/gi, '<path>')
  s = s.replace(/\\\\[^\s"'<>]+/g, '<path>')
  s = s.replace(/\b[A-Za-z]:[\\/][^\s"'<>:]*/g, '<path>')
  s = s.replace(/(?<![\w])~[\\/][^\s"'<>:]*/g, '<path>')

  // Home, temp and other well-known POSIX roots: allow spaces inside the path up to a
  // natural delimiter, so "Application Support" and design folders with spaces go too.
  s = s.replace(
    /(?<![\w./-])\/(?:Users|home|private|var|tmp|Volumes|Library|Applications|opt|usr|etc|mnt|media|run|dev|srv|root)(?:\/[^\n\r"'<>|?*]*?)?(?=$|[\n\r"'<>|?*]|[:(]|[;,)]|:\s)/g,
    '<path>',
  )
  // Any other absolute path, without swallowing surrounding prose.
  s = s.replace(/(?<![\w./-])\/(?:[^\s"'<>:/]+(?: [^\s"'<>:/]+)*\/)*[^\s"'<>:/]+/g, '<path>')

  // Environment variables that name the user or their home.
  s = s.replace(/%(?:USERNAME|COMPUTERNAME)%/gi, '<user>')
  s = s.replace(/%(?:USERPROFILE|HOMEPATH|APPDATA|LOCALAPPDATA|TEMP|TMP)%|\$HOME|\$\{HOME\}/g, '<path>')

  // Explicit names for users, hosts and secrets.
  s = s.replace(/\b(user(?:name)?|login|account)\s*[:=]\s*["']?[^\s"',;]+/gi, (_m, key: string) => `${key}=<user>`)
  s = s.replace(/\b(host(?:name)?|computer(?:name)?|machine)\s*[:=]\s*["']?[^\s"',;]+/gi, (_m, key: string) => `${key}=<host>`)
  s = s.replace(/\b(access[_-]?token|refresh[_-]?token|id[_-]?token|api[_-]?key|auth(?:orization)?|token|secret|password|passwd|pwd|session|cookie|sig(?:nature)?|key)\b\s*[:=]\s*[^\s&,;]+/gi, (_m, key: string) => `${key}=<redacted>`)

  // Emails, host-like names, serial numbers, UUID/MAC addresses and long opaque IDs.
  s = s.replace(/\b[\w.+-]+@[\w.-]+\.[A-Za-z]{2,}\b/g, '<email>')
  s = s.replace(/\b(?:[A-Za-z0-9-]+\.)+(?:local|lan|home|internal)\b/gi, '<host>')
  s = s.replace(/\b(serial(?:\s*(?:number|no\.?|#))?|s\/n|uuid|guid)\s*[:=#]?\s*[A-Za-z0-9._-]{2,}/gi, (_m, key: string) => `${key}=<id>`)
  s = s.replace(/\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b/gi, '<id>')
  s = s.replace(/\b(?:[0-9a-f]{2}[:-]){5,7}[0-9a-f]{2}\b/gi, '<id>')
  s = s.replace(/\beyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]*\b/g, '<id>')
  s = s.replace(/\b(?=[A-Za-z0-9_-]{24,}\b)(?=[^\s]*\d)[A-Za-z0-9_-]+\b/g, '<id>')
  s = s.replace(/\b(?:r?disk|sd|sr|nvme)[0-9]+[a-z0-9]*\b/gi, '<id>')
  return s.trim()
}

function cleanLabel(value: string) {
  return clip(scrubText(value).replace(/\s+/g, '_'), 48) || '?'
}

function sanitizeDriveObject(input: unknown): DriveSnapshot | null {
  if (!input || typeof input !== 'object') return null
  const source = input as Record<string, unknown>
  const out: DriveSnapshot = {}
  const str = (key: string) => {
    const value = source[key]
    return typeof value === 'string' && value.trim() ? clip(scrubText(value.trim()), 80) : undefined
  }
  const vendor = str('vendor')
  if (vendor) out.vendor = vendor
  const product = str('product')
  if (product) out.product = product
  const revision = str('revision')
  if (revision) out.revision = revision
  const mediaType = str('mediaType')
  if (mediaType) out.mediaType = mediaType
  const mediaId = str('mediaId')
  if (mediaId) out.mediaId = mediaId
  if (typeof source.disc === 'string' && (DISC_USES as readonly string[]).includes(source.disc)) out.disc = source.disc as DiscUse
  if (typeof source.mediaPresent === 'boolean') out.mediaPresent = source.mediaPresent
  if (typeof source.overwritable === 'boolean') out.overwritable = source.overwritable
  else if (typeof source.rewritable === 'boolean') out.overwritable = source.rewritable
  if (Array.isArray(source.writeSpeeds)) {
    const speeds = source.writeSpeeds.filter((x): x is number => typeof x === 'number' && Number.isFinite(x)).slice(0, 16)
    if (speeds.length) out.writeSpeeds = speeds
  }
  if (typeof source.maxWriteSpeed === 'number' && Number.isFinite(source.maxWriteSpeed)) out.maxWriteSpeed = source.maxWriteSpeed
  if (typeof source.probing === 'boolean') out.probing = source.probing
  return Object.keys(out).length ? out : null
}

/** Whitelists and scrubs the structured fields attached to an event. */
function sanitizeData(data?: Record<string, unknown>): Record<string, unknown> | undefined {
  if (!data || typeof data !== 'object') return undefined
  const out: Record<string, unknown> = {}
  for (const [key, value] of Object.entries(data)) {
    if (!/^[A-Za-z][A-Za-z0-9_]{0,31}$/.test(key)) continue
    if (key === 'drive') {
      const drive = sanitizeDriveObject(value)
      if (drive) out.drive = drive
      continue
    }
    if (BLOCKED_KEYS.has(key.toLowerCase())) continue
    if (typeof value === 'number') {
      if (Number.isFinite(value)) out[key] = value
    } else if (typeof value === 'boolean') {
      out[key] = value
    } else if (typeof value === 'string') {
      if (SAFE_STRING_KEYS.has(key.toLowerCase())) out[key] = clip(scrubText(value))
    } else if (Array.isArray(value)) {
      if (value.length && value.every((x) => typeof x === 'number' && Number.isFinite(x))) {
        out[key] = value.slice(0, 16) as number[]
      } else if (key === 'steps' && value.every((x) => typeof x === 'string')) {
        out[key] = value.slice(0, 16).map((x) => clip(scrubText(x as string), 80))
      }
    }
  }
  return Object.keys(out).length ? out : undefined
}

function prune(now = Date.now()) {
  const cutoff = now - MAX_AGE_MS
  while (events.length && events[0].at < cutoff) events.shift()
  if (events.length > MAX_EVENTS) events.splice(0, events.length - MAX_EVENTS)
}

/** Copies only the safe, identifying-free fields of a drive. */
export function captureDrive(drive?: OpticalDriveInfo | null): DriveSnapshot | null {
  return drive ? sanitizeDriveObject(drive) : null
}

/** Builds the small, safe job context attached to process events. */
export function captureJob(job: string, stepCount?: number, writeStep?: number): JobSnapshot {
  const out: JobSnapshot = { job: clip(scrubText(job), 80) || 'job' }
  if (typeof stepCount === 'number' && Number.isFinite(stepCount)) out.stepCount = stepCount
  if (typeof writeStep === 'number' && Number.isFinite(writeStep)) out.writeStep = writeStep
  return out
}

/** Records one in-memory diagnostic event. Never throws and never sends anything. */
export function recordDiag(area: string, event: string, data?: Record<string, unknown>): void {
  try {
    const now = Date.now()
    prune(now)
    const entry: StoredEvent = {
      at: now,
      t: Math.round((now - startedAtMs) / 100) / 10,
      area: cleanLabel(area),
      event: cleanLabel(event),
    }
    const safe = sanitizeData(data)
    if (safe) entry.data = safe
    events.push(entry)
    if (events.length > MAX_EVENTS) events.splice(0, events.length - MAX_EVENTS)
  } catch {
    // Diagnostics must never break the action they describe.
  }
}

/** Records a failure with its scrubbed message and optional safe context. */
export function recordFailure(area: string, error: unknown, data?: Record<string, unknown>): void {
  try {
    let message: string
    if (error instanceof Error) message = error.message || error.name
    else if (typeof error === 'string') message = error
    else if (error == null) message = 'unknown error'
    else message = String(error)
    recordDiag(area, 'error', { ...(data ?? {}), error: message })
  } catch {
    // Same rule as recordDiag.
  }
}

/**
 * Compact JSONL diagnostics, oldest first, bounded to about 5.5 KB so it fits a prefilled
 * form URL. Newer events are kept when the older ones do not fit, and the omission is marked.
 */
export function getDiagnosticsText(): string {
  try {
    prune()
    const baseHeader = `# Discratcher diagnostics start=${startedAt}`
    const lines = events.map((e) =>
      JSON.stringify(e.data ? { t: e.t, a: e.area, e: e.event, d: e.data } : { t: e.t, a: e.area, e: e.event }),
    )
    // Keep room for the header and an omission marker.
    const reserve = 140
    const chosen: string[] = []
    let used = byteLength(baseHeader) + 1
    for (let i = lines.length - 1; i >= 0; i--) {
      const line = scrubText(lines[i])
      const cost = byteLength(line) + 1
      if (used + cost + reserve > MAX_TEXT_BYTES) {
        if (!chosen.length) {
          const room = Math.max(40, MAX_TEXT_BYTES - used - reserve)
          let cut = line
          while (cut.length > 16 && byteLength(cut) > room) cut = cut.slice(0, Math.max(16, Math.floor(cut.length * 0.75)))
          chosen.push(cut)
        }
        break
      }
      chosen.push(line)
      used += cost
    }
    chosen.reverse()
    const omitted = lines.length - chosen.length
    const header = `${baseHeader} shown=${chosen.length}${omitted ? ` omitted=${omitted}` : ''}`
    const text = [header, ...(omitted ? ['# older events omitted'] : []), ...chosen].join('\n')
    return scrubText(text)
  } catch {
    return '# Discratcher diagnostics unavailable'
  }
}

let lastSystem = ''
let lastTrace = ''

/** Optional native context; missing commands (older backend, mock, browser) are ignored. */
async function refreshNativeContext() {
  try {
    const info = await call<unknown>('system_info')
    if (info && typeof info === 'object') {
      const raw = info as Record<string, unknown>
      const data: Record<string, unknown> = {}
      if (typeof raw.os === 'string' && raw.os.trim()) data.os = clip(scrubText(raw.os), 40)
      if (typeof raw.arch === 'string' && raw.arch.trim()) data.arch = clip(scrubText(raw.arch), 40)
      const sig = JSON.stringify(data)
      if (Object.keys(data).length && sig !== lastSystem) {
        lastSystem = sig
        recordDiag('system', 'info', data)
      }
    }
  } catch {
    // The command is absent in mock/browser mode and older backends.
  }
  try {
    const trace = await call<unknown>('recent_trace')
    if (Array.isArray(trace)) {
      const lines = trace.filter((x): x is string => typeof x === 'string').slice(-30)
      const sig = lines.map(scrubText).join('\n')
      if (lines.length && sig !== lastTrace) {
        lastTrace = sig
        for (const line of lines) recordDiag('native', 'trace', { line: clip(scrubText(line), 300) })
      }
    }
  } catch {
    // Optional native trace.
  }
}

function fitReportUrl(version: string, drive: DriveSnapshot | null, text: string): string {
  let url = bugReportUrl(version, drive, text)
  if (url.length <= MAX_URL_LENGTH) return url
  const lines = text.split('\n')
  const header = (lines[0] ?? '# Discratcher diagnostics').replace(/ shown=\d+(?: omitted=\d+)?$/, '')
  const original = Number(/\bomitted=(\d+)/.exec(lines[0] ?? '')?.[1] ?? 0)
  const body = lines.slice(1).filter((line) => line && !line.startsWith('#'))
  let dropped = 0
  while (body.length) {
    body.shift()
    dropped++
    const candidate = [
      `${header} shown=${body.length} omitted=${original + dropped}`,
      `# ${dropped} older event${dropped === 1 ? '' : 's'} omitted`,
      ...body,
    ].join('\n')
    url = bugReportUrl(version, drive, candidate)
    if (url.length <= MAX_URL_LENGTH) return url
  }
  url = bugReportUrl(version, drive, `${header} shown=0\n# diagnostics omitted (too large)`)
  if (url.length <= MAX_URL_LENGTH) return url
  return bugReportUrl(version, drive)
}

/**
 * The prefilled bug-report URL, including the current scrubbed diagnostics plus any optional
 * native system info and recent trace. Building it sends nothing; submitting is on GitHub.
 */
export async function diagnosticsReportUrl(version: string, drive?: OpticalDriveInfo | null): Promise<string> {
  await refreshNativeContext().catch(() => {})
  const safeVersion = clip(scrubText(version ?? ''), 32)
  const safeDrive = captureDrive(drive)
  return fitReportUrl(safeVersion, safeDrive, getDiagnosticsText())
}

/** Opens the prefilled GitHub new-issue page in the user's browser. Never submits it. */
export async function openDiagnosticsReport(version: string, drive?: OpticalDriveInfo | null): Promise<void> {
  const url = await diagnosticsReportUrl(version, drive)
  await openInBrowser(url)
}
