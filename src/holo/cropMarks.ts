// A crop shape as a line on the disc: where the pointer finds it, and how it is drawn while pointed
// at or picked. Always dashed, for it is a boundary; a picture's frame is a solid line.
import { BufferGeometry, DoubleSide, Float32BufferAttribute, Mesh, MeshBasicMaterial, type Group } from 'three'
import { layerExtent } from '../layers'
import { tint } from '../theme'
import type { HoloCrop } from './scene'

type Point = [number, number]
const ARC_STEP = Math.PI / 60

/** Round the centre from `from` to `to`, clockwise from the top. */
function arc(radius: number, from: number, to: number): Point[] {
  const n = Math.max(2, Math.ceil(Math.abs(to - from) / ARC_STEP))
  return Array.from({ length: n + 1 }, (_, i) => {
    const a = from + ((to - from) * i) / n
    return [Math.sin(a) * radius, Math.cos(a) * radius]
  })
}

/** The closed lines round `crop` on a ring, mm in its group's frame, y up. None when it takes in the whole ring. */
export function cropLines(crop: HoloCrop, innerMm: number, outerMm: number): Point[][] {
  if (crop.kind === 'sector') {
    const half = (Math.min(crop.deg, crop.side === 'both' ? 90 : 180) * Math.PI) / 180
    if (half >= (crop.side === 'both' ? Math.PI / 2 : Math.PI)) return []
    const axis = (crop.offsetDeg * Math.PI) / 180
    const mids = crop.side === 'both' ? [axis, axis + Math.PI] : [crop.side === 'up' ? axis : axis + Math.PI]
    return mids.map((mid) => {
      const line = [...arc(outerMm, mid - half, mid + half), ...arc(innerMm, mid + half, mid - half)]
      return [...line, line[0]]
    })
  }
  const across = 2 * outerMm
  const [w, h] = layerExtent(crop.kind === 'mask' ? crop : { ...crop, width: 1, height: 1 })
  // In its own box, -1 to 1, y down.
  const corners: Point[] =
    crop.kind === 'mask' ? [[-1, -1], [1, -1], [1, 1], [-1, 1]]
    : crop.kind === 'circle' ? arc(1, 0, 2 * Math.PI)
    : Array.from({ length: crop.sides }, (_, k) => [Math.sin((k * 2 * Math.PI) / crop.sides), -Math.cos((k * 2 * Math.PI) / crop.sides)])
  const turn = (crop.rotationDeg * Math.PI) / 180
  const line = corners.map(([x, y]): Point => {
    const [lx, ly] = [(x * w) / 2, (y * h) / 2]
    return [(crop.x + Math.cos(turn) * lx - Math.sin(turn) * ly) * across, -(crop.y + Math.sin(turn) * lx + Math.cos(turn) * ly) * across]
  })
  return [[...line, line[0]]]
}

const DASH_MM = 2.4
const GAP_MM = 1.6

/** `lines` as dashes `width` mm wide, two triangles for each straight piece. */
function dashes(lines: Point[][], width: number): Float32Array {
  const out: number[] = []
  for (const line of lines) {
    let at = 0
    for (let i = 1; i < line.length; i++) {
      const [[ax, ay], [bx, by]] = [line[i - 1], line[i]]
      const length = Math.hypot(bx - ax, by - ay)
      if (length < 1e-6) continue
      const [ux, uy] = [(bx - ax) / length, (by - ay) / length]
      const [nx, ny] = [(-uy * width) / 2, (ux * width) / 2]
      for (let done = 0; done < length; ) {
        const phase = (at + done) % (DASH_MM + GAP_MM)
        const drawn = phase < DASH_MM
        const end = Math.min(length, done + Math.max(1e-3, (drawn ? DASH_MM : DASH_MM + GAP_MM) - phase))
        if (drawn) {
          const [px, py, qx, qy] = [ax + ux * done, ay + uy * done, ax + ux * end, ay + uy * end]
          out.push(px + nx, py + ny, 0, px - nx, py - ny, 0, qx - nx, qy - ny, 0, px + nx, py + ny, 0, qx - nx, qy - ny, 0, qx + nx, qy + ny, 0)
        }
        done = end
      }
      at += length
    }
  }
  return new Float32Array(out)
}

/** One dashed line over the disc, for whichever crop it is given. */
export function createCropMark(groupFor: (positionId: string) => Group, colour: string, widthMm: number) {
  const mesh = new Mesh(new BufferGeometry(), tint(new MeshBasicMaterial({ transparent: true, side: DoubleSide, depthTest: false, depthWrite: false }), colour))
  mesh.geometry.setAttribute('position', new Float32BufferAttribute(new Float32Array(9), 3))
  mesh.position.z = 0.09
  mesh.renderOrder = 49
  mesh.raycast = () => {}
  mesh.frustumCulled = false
  mesh.visible = false
  let drawn = ''
  return {
    mesh,
    show(crop: HoloCrop | null, positionId: string, innerMm: number, outerMm: number) {
      const lines = crop ? cropLines(crop, innerMm, outerMm) : []
      mesh.visible = lines.length > 0
      if (!mesh.visible) return
      const group = groupFor(positionId)
      if (mesh.parent !== group) group.add(mesh)
      const now = JSON.stringify(lines)
      if (now === drawn) return
      drawn = now
      mesh.geometry.dispose()
      mesh.geometry.setAttribute('position', new Float32BufferAttribute(dashes(lines, widthMm), 3))
    },
    dispose() {
      mesh.removeFromParent()
      mesh.geometry.dispose()
      mesh.material.dispose()
    },
  }
}
