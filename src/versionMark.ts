// A tiny 3×3 mark of our own inside a square border: not a QR code and with no finder marks.
// 9 bits encode the version as major (1 bit) | minor (3 bits) | patch (5 bits), covering
// 0.0.0–1.7.31. Before drawing, a reversible 9-bit mix scrambles the code so a small patch
// change visibly changes several cells:
//   mixed = (code * 181 + 73) mod 512
//   pattern = rotate-left(mixed, 4) over 9 bits
// Decoding rotates back, subtracts 73 and multiplies by 181's inverse mod 512 (413).
// The same layout decodes back, so every supported version has one pattern and every
// pattern one version.

export const VERSION_MARK_SIZE = 3
export const VERSION_MARK_BITS = VERSION_MARK_SIZE * VERSION_MARK_SIZE
export const VERSION_MARK_CELL = 3
export const VERSION_MARK_BORDER = 1
export const VERSION_MARK_GAP = 1
/** Whole mark side in CSS pixels: border + gap + three cells + gap + border. */
export const VERSION_MARK_PIXELS = VERSION_MARK_BORDER * 2 + VERSION_MARK_GAP * 2 + VERSION_MARK_SIZE * VERSION_MARK_CELL

const MAX_MAJOR = (1 << 1) - 1
const MAX_MINOR = (1 << 3) - 1
const MAX_PATCH = (1 << 5) - 1
const BITS_MASK = (1 << VERSION_MARK_BITS) - 1
const MIX_MUL = 181
const MIX_ADD = 73
const MIX_INV = 413
const MIX_ROTATE = 4

export interface VersionParts {
  major: number
  minor: number
  patch: number
}

export interface VersionMark {
  /** Side of the whole mark in CSS pixels. */
  size: number
  /** SVG path for the dark cells in a `13 × 13` viewBox. */
  path: string
  /** SVG path for the square border. */
  frame: string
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

/** The 9 pattern bits for `version`, row-major across the 3×3 grid, most significant first. */
export function encodeVersionBits(version: string): boolean[] | null {
  const parts = parseVersion(version)
  if (!parts) return null
  const code = (parts.major << 8) | (parts.minor << 5) | parts.patch
  const mixed = (code * MIX_MUL + MIX_ADD) & BITS_MASK
  const pattern = ((mixed << MIX_ROTATE) | (mixed >>> (VERSION_MARK_BITS - MIX_ROTATE))) & BITS_MASK
  const bits: boolean[] = []
  for (let i = VERSION_MARK_BITS - 1; i >= 0; i--) bits.push(((pattern >>> i) & 1) === 1)
  return bits
}

/** The full 3×3 module grid for `version`. */
export function encodeVersionGrid(version: string): boolean[][] | null {
  const bits = encodeVersionBits(version)
  if (!bits) return null
  return Array.from({ length: VERSION_MARK_SIZE }, (_, row) => bits.slice(row * VERSION_MARK_SIZE, (row + 1) * VERSION_MARK_SIZE))
}

function decodeBits(bits: readonly boolean[]): string | null {
  if (bits.length !== VERSION_MARK_BITS) return null
  let pattern = 0
  for (const bit of bits) pattern = (pattern << 1) | (bit ? 1 : 0)
  const mixed = ((pattern >>> MIX_ROTATE) | (pattern << (VERSION_MARK_BITS - MIX_ROTATE))) & BITS_MASK
  const code = ((mixed - MIX_ADD) * MIX_INV) & BITS_MASK
  const patch = code & MAX_PATCH
  const minor = (code >>> 5) & MAX_MINOR
  const major = (code >>> 8) & MAX_MAJOR
  return `${major}.${minor}.${patch}`
}

/** Decodes either the 9 pattern bits or the full 3×3 module grid. */
export function decodeVersion(input: readonly boolean[] | readonly (readonly boolean[])[]): string | null {
  const nested = Array.isArray(input) && input.length > 0 && Array.isArray(input[0])
  if (!nested) return decodeBits(input as readonly boolean[])
  const grid = input as readonly (readonly boolean[])[]
  if (grid.length !== VERSION_MARK_SIZE || grid.some((row) => row.length !== VERSION_MARK_SIZE)) return null
  return decodeBits(grid.flat())
}

export function encodeVersion(version: string): VersionMark | null {
  const bits = encodeVersionBits(version)
  if (!bits) return null
  const n = VERSION_MARK_PIXELS
  const frame = `M0 0h${n}v${VERSION_MARK_BORDER}H0zM0 ${n - VERSION_MARK_BORDER}h${n}v${VERSION_MARK_BORDER}H0zM0 0h${VERSION_MARK_BORDER}v${n}H0zM${n - VERSION_MARK_BORDER} 0h${VERSION_MARK_BORDER}v${n}H${n - VERSION_MARK_BORDER}z`
  const offset = VERSION_MARK_BORDER + VERSION_MARK_GAP
  let path = ''
  for (let i = 0; i < bits.length; i++) {
    if (!bits[i]) continue
    const row = Math.floor(i / VERSION_MARK_SIZE)
    const col = i % VERSION_MARK_SIZE
    path += `M${offset + col * VERSION_MARK_CELL} ${offset + row * VERSION_MARK_CELL}h${VERSION_MARK_CELL}v${VERSION_MARK_CELL}h-${VERSION_MARK_CELL}z`
  }
  return { size: n, path, frame }
}
