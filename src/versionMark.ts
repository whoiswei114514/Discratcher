// A tiny 5x5 matrix that names the running version in screenshots. It is not a QR code:
// it is 25 bits in row-major order, most significant bit first, packed as
// major (5 bits) | minor (8 bits) | patch (12 bits). The same layout is decoded back, so
// every supported version has one pattern and every pattern one version.

export const VERSION_MARK_SIZE = 5
export const VERSION_MARK_BITS = VERSION_MARK_SIZE * VERSION_MARK_SIZE

const MAX_MAJOR = (1 << 5) - 1
const MAX_MINOR = (1 << 8) - 1
const MAX_PATCH = (1 << 12) - 1

export interface VersionParts {
  major: number
  minor: number
  patch: number
}

export function parseVersion(version: string): VersionParts | null {
  const m = /^v?(\d+)\.(\d+)\.(\d+)$/.exec(version.trim())
  if (!m) return null
  const major = Number(m[1])
  const minor = Number(m[2])
  const patch = Number(m[3])
  if (major > MAX_MAJOR || minor > MAX_MINOR || patch > MAX_PATCH) return null
  return { major, minor, patch }
}

export function encodeVersion(version: string): boolean[] | null {
  const parts = parseVersion(version)
  if (!parts) return null
  const value = ((parts.major << 8) | parts.minor) << 12 | parts.patch
  const cells: boolean[] = []
  for (let i = VERSION_MARK_BITS - 1; i >= 0; i--) cells.push(((value >>> i) & 1) === 1)
  return cells
}

export function decodeVersion(cells: readonly boolean[]): string | null {
  if (cells.length !== VERSION_MARK_BITS) return null
  let value = 0
  for (const bit of cells) value = (value * 2 + (bit ? 1 : 0)) >>> 0
  const patch = value & MAX_PATCH
  const minor = (value >>> 12) & MAX_MINOR
  const major = (value >>> 20) & MAX_MAJOR
  return `${major}.${minor}.${patch}`
}
