// The editor's zones as a picture, for an assistant: how well each place on the disc suits models or
// colour pictures under a light, drawn over the design by the same shader the editor uses.
import { Mesh, OrthographicCamera, RingGeometry, Scene, Vector2, Vector3, WebGLRenderer, MathUtils } from 'three'
import { physicalOuterMm, portraitHalfMm } from './constants'
import type { HoloLight } from './scene'
import { spinLookDeg, ZONE_KIND_VALUE, zonesMaterial } from './usability'

export interface ZonesAsk {
  kind: 'depth' | 'colour'
  light: HoloLight
  innerMm: number
  outerMm: number
  spin: boolean
  /** `colourReachOf`. */
  colourReach: [number, number]
}

/** Draws the zones over `on`, a picture of the design face on with its view group upright. */
export function drawZones(on: HTMLCanvasElement, z: ZonesAsk) {
  // A renderer of its own, gone at once: the editor's belongs to its view.
  const r = new WebGLRenderer({ alpha: true, antialias: true })
  const material = zonesMaterial()
  const ring = new RingGeometry(z.innerMm, z.outerMm, 128)
  try {
    r.setSize(on.width, on.height, false)
    const half = portraitHalfMm(physicalOuterMm(z.outerMm))
    const cam = new OrthographicCamera(-half, half, half, -half, 1, 10)
    cam.position.z = 5
    const u = material.uniforms
    ;(u.lamp.value as Vector3).set(...z.light.lampMm)
    u.distance.value = z.light.distanceMm
    u.kind.value = ZONE_KIND_VALUE[z.kind]
    u.colourMix.value = z.kind === 'colour' ? 1 : 0
    ;(u.colourReach.value as Vector2).set(...z.colourReach)
    u.inner.value = z.innerMm
    u.outer.value = z.outerMm
    u.spin.value = z.spin ? 1 : 0
    u.lookRad.value = MathUtils.degToRad(spinLookDeg(z.light.lampMm))
    const stage = new Scene()
    stage.add(new Mesh(ring, material))
    r.render(stage, cam)
    on.getContext('2d')!.drawImage(r.domElement, 0, 0, on.width, on.height)
  } finally {
    ring.dispose()
    material.dispose()
    r.dispose()
    r.forceContextLoss()
  }
}
