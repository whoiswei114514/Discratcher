// The eye that colour pictures are solved for, drawn as a small camera: straight above the disc's
// centre at the viewing distance, its lens on the centre, with a faint line of sight down to it.
import { BoxGeometry, BufferGeometry, CircleGeometry, CylinderGeometry, Float32BufferAttribute, Group, Line, LineBasicMaterial, Mesh, MeshStandardMaterial, type Material } from 'three'
import { RoundedBoxGeometry } from 'three/examples/jsm/geometries/RoundedBoxGeometry.js'
import { tint } from '../theme'

export interface EyeCamera {
  group: Group
  /** Stand `mm` from the disc, optionally offset by `offsetMm` in the viewer plane. */
  place: (mm: number, offsetMm?: [number, number]) => void
  /** 0 hidden to 1 shown, eased by the caller. */
  fade: (f: number) => void
  dispose: () => void
}

export function createEyeCamera(): EyeCamera {
  const group = new Group()
  const solid = (token: string) => tint(new MeshStandardMaterial({ roughness: 0.55, metalness: 0.1, transparent: true }), token)
  const body = solid('--oc-3d-camera')
  const glass = tint(new MeshStandardMaterial({ roughness: 0.15, metalness: 0.3, transparent: true }), '--oc-3d-camera-lens')
  const sight = tint(new LineBasicMaterial({ transparent: true }), '--oc-accent')
  const materials: Material[] = [body, glass, sight]
  const sightOpacity = 0.45

  // Millimetres; the lens looks down -z, at the disc, with +y up as the viewer has it.
  const shell = new Mesh(new RoundedBoxGeometry(26, 17, 12, 3, 2.5), body)
  const hump = new Mesh(new RoundedBoxGeometry(8, 5, 8, 2, 1.5), body)
  hump.position.set(-4, 9.5, 0)
  const barrel = new Mesh(new CylinderGeometry(5.6, 5.6, 7, 40), body)
  barrel.rotation.x = Math.PI / 2
  barrel.position.z = -9.5
  const lens = new Mesh(new CircleGeometry(4.3, 40), glass)
  // Facing the disc.
  lens.rotation.x = Math.PI
  lens.position.z = -13.05
  const button = new Mesh(new BoxGeometry(4, 1.5, 3), body)
  button.position.set(7, 9.25, 0)
  const line = new Line(new BufferGeometry(), sight)
  line.geometry.setAttribute('position', new Float32BufferAttribute([0, 0, 0, 0, 0, 0], 3))
  const parts = [shell, hump, barrel, lens, button]
  for (const m of parts) {
    m.castShadow = false
    m.raycast = () => {}
  }
  line.raycast = () => {}
  group.add(...parts, line)
  group.renderOrder = 12

  function place(mm: number, offsetMm: [number, number] = [0, 0]) {
    const [ox, oy] = offsetMm
    group.position.set(ox, oy, mm)
    // From the lens down to the disc's centre.
    const at = line.geometry.getAttribute('position') as Float32BufferAttribute
    at.setXYZ(0, 0, 0, -13.05)
    at.setXYZ(1, -ox, -oy, -mm)
    at.needsUpdate = true
    line.geometry.computeBoundingSphere()
  }

  function fade(f: number) {
    const e = f * f * (3 - 2 * f)
    body.opacity = e
    glass.opacity = e
    sight.opacity = e * sightOpacity
    // Opaque once fully in, so it sorts as a solid.
    body.transparent = glass.transparent = e < 1
    group.visible = e > 0
  }

  function dispose() {
    for (const m of [...parts, line]) m.geometry.dispose()
    for (const m of materials) m.dispose()
  }

  return { group, place, fade, dispose }
}
