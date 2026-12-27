import { t } from './i18n'
import type { DiscGeometryPreset, OpticalDriveInfo, PresetLook } from './types'

/** Calibration data lives in this repository's issues. A workflow publishes the library as files. */
const REPOSITORY = 'POPCORNBOOM/Discratcher'
export const REPOSITORY_URL = `https://github.com/${REPOSITORY}`
const RATING_TEMPLATE = 'rating.yml'
const TEMPLATE = 'calibration.yml'
const BUG_TEMPLATE = '1-bug.yml'
const PUBLISHED_URL = `https://raw.githubusercontent.com/${REPOSITORY}/catalog`
/** What a search reads: printed fields and ratings, without the geometry. */
const INDEX_URL = `${PUBLISHED_URL}/index.json`
/** One folder per calibration; the geometry inside is fetched only to use that one. */
const LIBRARY_URL = `${PUBLISHED_URL}/library`
const TIMEOUT_MS = 8000
/** Long enough to answer every keystroke locally, short enough that a new calibration shows up. */
const INDEX_TTL_MS = 10 * 60 * 1000

export interface Rating {
  average: number
  count: number
}

/** One row of the library; the same shape previews a disc, so a library row can too. */
export interface CatalogEntry extends PresetLook {
  id: string
  brand: string
  /** The recordable side's colour, when the contributor gave one. */
  color?: string
  /** Disc diameter, worked out by the workflow so searching never loads the geometry. */
  size: 8 | 12
  /** Absent in an index published before it was added: those are read as DVD. */
  media?: 'dvd' | 'cd'
  /** The GitHub account that opened the issue: nobody types it, so nobody can fake it. */
  contributor: string
  verified: boolean
  /** Carries an angle correction. Absent in an index published before it was added. */
  corrected?: boolean
  rating: Rating | null
  createdAt: string
}

async function get<T>(url: string): Promise<T> {
  // Older WebKit has no AbortSignal.timeout; the fetch then simply runs without the deadline.
  const signal = typeof AbortSignal.timeout === 'function' ? AbortSignal.timeout(TIMEOUT_MS) : undefined
  const r = await fetch(url, { signal })
  if (!r.ok) throw new Error(`HTTP ${r.status}`)
  return r.json() as Promise<T>
}

let index: { at: number; entries: CatalogEntry[] } | null = null
let pulling: Promise<CatalogEntry[]> | null = null

/** The index this session already holds, without going to the network; empty before the first fetch. */
export function cachedIndex(): CatalogEntry[] {
  return index?.entries ?? []
}

/** Fetched once per session, refreshed when stale; a failed refresh keeps the copy already held. */
export function fetchIndex(): Promise<CatalogEntry[]> {
  if (index && Date.now() - index.at < INDEX_TTL_MS) return Promise.resolve(index.entries)
  pulling ??= get<CatalogEntry[]>(INDEX_URL)
    .then((entries) => (index = { at: Date.now(), entries }).entries)
    .finally(() => (pulling = null))
  return pulling
}

const presets = new Map<string, Promise<DiscGeometryPreset>>()

/** One calibration's geometry. Held for the session, and only fetched when it is really used. */
export function fetchPreset(id: string): Promise<DiscGeometryPreset> {
  const held = presets.get(id)
  if (held) return held
  const pull = get<DiscGeometryPreset>(`${LIBRARY_URL}/${encodeURIComponent(id)}/data.json`).catch((e) => {
    presets.delete(id)
    throw e
  })
  presets.set(id, pull)
  return pull
}

/** Disc diameter, read off the measured geometry rather than asked of the contributor. */
export const sizeCm = (preset: { outerRadiusMm: number }): 8 | 12 => (preset.outerRadiusMm > 45 ? 12 : 8)

export const sizeLabel = (cm: number) => `${cm} cm`

/** The disc family a calibration or library row is for; one without a family is a DVD. */
export const mediaOf = (p: { media?: 'dvd' | 'cd' }): 'dvd' | 'cd' => (p.media === 'cd' ? 'cd' : 'dvd')

/** The issue number a downloaded preset came from, or null for anything made locally. */
export function issueOf(id: string) {
  return id.match(/^issue-(.+)$/)?.[1] ?? null
}

/** The calibration came from the library, not from this machine. */
export const isLibraryId = (id: string) => issueOf(id) != null

/** Discs print codes with uneven spacing and punctuation, so only letters and digits count. */
export function normalizeCode(text: string) {
  return text.toUpperCase().replace(/[^0-9A-Z]/g, '')
}

/** A ring code is printed in Latin letters and digits, plus the few marks between them. */
const DISC_CODE_MAX = 64
export function sanitizeDiscCode(text: string) {
  return text.replace(/[^A-Za-z0-9 ._/-]/g, '').slice(0, DISC_CODE_MAX)
}
export function isValidDiscCode(text: string) {
  const s = text.trim()
  return s.length > 0 && s === text && /^[A-Za-z0-9 ._/-]+$/.test(s) && /[A-Za-z0-9]/.test(s)
}

/**
 * The library row a calibration made here was shared as: the same calibration, by when it was
 * made and the pitch it measured, not by its printed code, which can be typed in only when sharing.
 * Unverified rows count, so a fresh contribution shows.
 */
export function sharedAs(p: DiscGeometryPreset, index: readonly CatalogEntry[]): CatalogEntry | undefined {
  return issueOf(p.id) == null ? index.find((e) => e.createdAt === p.createdAt && e.basePitchUm === p.basePitchUm) : undefined
}

/** The GitHub account a calibration made here was shared from, when the library has one: who this is, as far as the app can tell. */
export function contributorHere(presets: readonly DiscGeometryPreset[], index: readonly CatalogEntry[]): string | null {
  for (const p of presets) {
    const login = sharedAs(p, index)?.contributor
    if (login) return login
  }
  return null
}

/** Everyone who has shared a calibration, each once, first to share first. */
export function contributors(index: readonly CatalogEntry[]): string[] {
  const seen = new Set<string>()
  for (const e of [...index].sort((a, b) => a.createdAt.localeCompare(b.createdAt))) if (e.contributor) seen.add(e.contributor)
  return [...seen]
}

/** What a calibration is called: the code printed on the disc. Without one, the media it was measured from,
 *  marked as such, because a media ID is shared by many different stampers. */
export const labelOf = (entry: PresetLook) => entry.stamperCode || (entry.mediaId ? t('models.noCodeOf', { mid: entry.mediaId }) : '—')

/** An empty query lists everything; any printed field may carry the rest. */
export function matches(entry: PresetLook & { brand?: string }, query: string) {
  const q = normalizeCode(query)
  return !q || [entry.stamperCode, entry.mediaId, entry.brand ?? ''].some((f) => normalizeCode(f).includes(q))
}

type Rated = { rating: Rating | null }
/** Best rated first, then by how many rated it; unrated last. */
export const byScore = (a: Rated, b: Rated) => (b.rating?.average ?? -1) - (a.rating?.average ?? -1) || (b.rating?.count ?? 0) - (a.rating?.count ?? 0)

/** Best rated first, newest first within a tie. */
export const byRating = (a: CatalogEntry, b: CatalogEntry) => byScore(a, b) || b.createdAt.localeCompare(a.createdAt)

/** The library row a calibration here stands for: the one it was downloaded as, or the one it was shared as. */
export const libraryRowOf = (p: DiscGeometryPreset, index: readonly CatalogEntry[]) => (issueOf(p.id) != null ? index.find((e) => e.id === p.id) : sharedAs(p, index))

/** The calibrations here made on discs of this MID, best rated first, then those a real burn has used, then the newest. */
export function calibrationsFor(mid: string, presets: readonly DiscGeometryPreset[], index: readonly CatalogEntry[]) {
  const key = normalizeCode(mid)
  if (!key) return []
  return presets
    .filter((p) => normalizeCode(p.mediaId) === key)
    .map((preset) => ({ preset, rating: libraryRowOf(preset, index)?.rating ?? null }))
    .sort((a, b) => byScore(a, b) || Number(!!b.preset.burnedAt) - Number(!!a.preset.burnedAt) || b.preset.createdAt.localeCompare(a.preset.createdAt))
}

/** The GitHub page of a calibration from the library. */
export const issueUrl = (preset: { id: string }) => `${REPOSITORY_URL}/issues/${issueOf(preset.id)}`

/** A pre-filled issue form. Nothing is sent until the user submits it on GitHub. */
export function contributionUrl(preset: DiscGeometryPreset) {
  const { id: _id, burnedAt: _burnedAt, ...fields } = preset
  // Pairs such as the angle correction's knots stay on one line each, so the link stays short.
  const data = JSON.stringify(fields, null, 2).replace(/\[\s+(-?[\d.e+-]+),\s+(-?[\d.e+-]+)\s+\]/g, '[$1, $2]')
  const query = new URLSearchParams({ template: TEMPLATE, title: `[标定] ${preset.stamperCode}`, data })
  return `${REPOSITORY_URL}/issues/new?${query}`
}

/** The fields the bug form takes from the drive; a diagnostics snapshot carries the same. */
export type BugReportDrive = Partial<Pick<OpticalDriveInfo, 'vendor' | 'product' | 'revision' | 'mediaPresent' | 'mediaType' | 'mediaId'>>

/** The bug form, with what the app already knows filled in; the user adds the system version. */
export function bugReportUrl(version: string, drive?: BugReportDrive | null, extra?: string) {
  const fields: Record<string, string> = { template: BUG_TEMPLATE }
  if (version) fields.version = version
  if (drive) fields.drive = [drive.vendor, drive.product, drive.revision].filter(Boolean).join(' ')
  if (drive?.mediaPresent) fields.disc = [drive.mediaType, drive.mediaId].filter(Boolean).join(', ')
  if (extra) fields.extra = extra
  return `${REPOSITORY_URL}/issues/new?${new URLSearchParams(fields)}`
}

/** A pre-filled rating form for a downloaded calibration; GitHub supplies who is rating. */
export function ratingUrl(target: string, score: number) {
  const data = JSON.stringify({ target, score })
  const query = new URLSearchParams({ template: RATING_TEMPLATE, title: `[评分] #${target} ${score}/5`, data })
  return `${REPOSITORY_URL}/issues/new?${query}`
}
