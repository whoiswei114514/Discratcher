import { Color, DoubleSide, LinearSRGBColorSpace, ShaderMaterial, Vector2, Vector3, type Texture } from 'three'
import { themeColor } from '../theme'
import { DEFAULT_DISTANCE_MM, DEFAULT_HEAD_SPAN_MM, LAMP_HELD_MM, type Vec3 } from './constants'

/** What the zones show: depth for models, colour for colour pictures, none for dead-only, crop for rim/sector only. */
export type ZoneKind = 'depth' | 'colour' | 'none' | 'crop'

export const ZONE_KIND_VALUE: Record<ZoneKind, number> = { depth: 0, colour: 1, none: 2, crop: 3 }
/**
 * The zones are drawn in three grades, good, fair and poor, each its own colour: the accent, then
 * its hue turned by half of ZONE_HUE_TURN_DEG, then by all of it, fainter each time. Opacity
 * alone left them hard to tell apart. The legend in HoloView is drawn the same way.
 */
export const ZONE_HUE_TURN_DEG = 80
/** How well a place suits, 0 to 1, where fair gives way to good and poor to fair: thirds of what is shown at all (0.12 up). */
export const ZONE_GRADES: [number, number] = [0.41, 0.71]
/** Either side of a grade's edge, how far one grade fades into the next. */
export const ZONE_GRADE_BLEND = 0.07
/**
 * The |g_t| over which colour pictures go from unusable to as good as anywhere. Measured with the
 * colour solver at several lamps and radii (Oklab error, soft colours / red): 0.16 / 0.29 at 0.15,
 * 0.04 / 0.17 at 0.19, 0.03 / 0.13 from 0.21 up, though there a tilt still shifts them more.
 * `colour_suit` in `turntable.rs` is the same.
 */
const COLOUR_REACH: [number, number] = [0.14, 0.26]
/** The same with the dead-zone carriers: 0.17 / 0.30 at 0.07, 0.08 / 0.23 at 0.09, 0.07 / 0.15 at 0.15. Simulated only. */
const COLOUR_REACH_DEAD_ZONE: [number, number] = [0.07, 0.24]
/** The same on a CD, whose marks are twice as long: soft colours 0.36 off at 0, 0.09 at 0.04, 0.08 at 0.08, 0.05 from 0.12 up. Simulated only. */
const COLOUR_REACH_CD: [number, number] = [0.04, 0.14]

/** Where colour works on this kind of disc; the dead-zone carriers are a DVD's alone. */
export const colourReachOf = (media: 'dvd' | 'cd', deadZoneCarriers: boolean) => (media === 'cd' ? COLOUR_REACH_CD : deadZoneCarriers ? COLOUR_REACH_DEAD_ZONE : COLOUR_REACH)

/**
 * Where a spinning position is looked at, degrees clockwise from 12 o'clock: a quarter turn on from
 * the lamp, where turning changes the light along the track least, so colour stays right over the
 * widest turn; 3 o'clock under a lamp straight above. `turntable::spin_look`.
 */
export function spinLookDeg(lamp: Vec3): number {
  const azimuth = Math.hypot(lamp[0], lamp[1]) < 1e-6 ? 0 : (Math.atan2(lamp[0], lamp[1]) * 180) / Math.PI
  return (((azimuth + 90) % 360) + 360) % 360
}

/**
 * Colours the disc by how well each place suits what is selected, more violet the better; where the
 * light cannot work it is hatched. When nothing is selected (`none`), only the lamp's glare band is
 * hatched: where some eye in the head span sees the track part of the light flip sign or come within
 * 0.05 of it, the rainbow streak of the grooves covers everything. Depth and colour both read 0
 * there, so the hatching only grows when something is selected. A spinning position (`spin`) is
 * judged as each place passes `lookRad` (`spinLookDeg`), clockwise from 12 o'clock, so its zones are rings. When a
 * grey carved picture is selected (`crop`), only the crop border is shown. The current position's
 * crop (`cropMap`, in its frame turned by `phi`) is marked by a violet outline while the optical
 * zones remain visible across the whole ring. `g_t` and `g_r` are the parts of light and view
 * direction along the track and radius, as in `holo::scene::g_at`.
 */
/** How strongly the crops' boundary is drawn, and while one of them is picked out over it. */
export const CROP_EDGE = 0.9
export const CROP_EDGE_BACK = 0.3

export function zonesMaterial(initialCropMap: Texture | null = null): ShaderMaterial {
  return new ShaderMaterial({
    transparent: true,
    depthWrite: false,
    side: DoubleSide,
    uniforms: {
      lamp: { value: new Vector3(...LAMP_HELD_MM) },
      distance: { value: DEFAULT_DISTANCE_MM },
      eyeOffset: { value: new Vector2() },
      span: { value: DEFAULT_HEAD_SPAN_MM },
      phi: { value: 0 },
      cropMap: { value: initialCropMap },
      hasCrop: { value: 0 },
      // How strongly the crops' boundary is drawn: back while one of them is picked out.
      edge: { value: CROP_EDGE },
      kind: { value: ZONE_KIND_VALUE.none },
      // With depth or colour shown, how far it has gone over to colour: eased between the two.
      colourMix: { value: 0 },
      inner: { value: 0 },
      outer: { value: 0 },
      hatchMm: { value: 2.4 },
      spin: { value: 0 },
      suit: { value: new Vector2() },
      colourReach: { value: new Vector2(...COLOUR_REACH) },
      lookRad: { value: Math.PI / 2 },
      // The accent, as written (sRGB): the shader's output is not converted.
      accent: { value: new Color().setHex(themeColor('--oc-accent'), LinearSRGBColorSpace) },
      hatch: { value: new Color().setHex(themeColor('--oc-3d-zone-hatch'), LinearSRGBColorSpace) },
    },
    vertexShader: `
      varying vec2 at;
      void main() { at = position.xy; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0); }
    `,
    fragmentShader: `
      varying vec2 at;
      uniform sampler2D cropMap;
      uniform vec3 lamp;
      uniform vec2 eyeOffset;
      uniform float distance, span, colourMix, phi, hasCrop, kind, inner, outer, hatchMm, spin, lookRad, edge;
      // With nothing selected, how much the places that suit models and colour pictures are shown.
      uniform vec2 suit;
      uniform vec2 colourReach;
      uniform vec3 accent, hatch;
      vec3 toLinear(vec3 c) { return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), step(0.04045, c)); }
      vec3 toSrgb(vec3 c) { c = clamp(c, 0.0, 1.0); return mix(c * 12.92, 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, step(0.0031308, c)); }
      // An sRGB colour with its OKLab hue turned by \`rad\`, lightness and chroma kept.
      vec3 turnHue(vec3 srgb, float rad) {
        vec3 l = toLinear(srgb);
        vec3 lms = pow(max(vec3(
          0.4122214708 * l.r + 0.5363325363 * l.g + 0.0514459929 * l.b,
          0.2119034982 * l.r + 0.6806995451 * l.g + 0.1073969566 * l.b,
          0.0883024619 * l.r + 0.2817188376 * l.g + 0.6299787005 * l.b), 0.0), vec3(1.0 / 3.0));
        float L = 0.2104542553 * lms.x + 0.7936177850 * lms.y - 0.0040720468 * lms.z;
        vec2 ab = vec2(1.9779984951 * lms.x - 2.4285922050 * lms.y + 0.4505937099 * lms.z, 0.0259040371 * lms.x + 0.7827717662 * lms.y - 0.8086757660 * lms.z);
        float c = cos(rad), s = sin(rad);
        ab = vec2(ab.x * c - ab.y * s, ab.x * s + ab.y * c);
        vec3 m = vec3(L + 0.3963377774 * ab.x + 0.2158037573 * ab.y, L - 0.1055613458 * ab.x - 0.0638541728 * ab.y, L - 0.0894841775 * ab.x - 1.2914855480 * ab.y);
        m = m * m * m;
        return toSrgb(vec3(
          4.0767416621 * m.x - 3.3077115913 * m.y + 0.2309699292 * m.z,
          -1.2684380046 * m.x + 2.6097574011 * m.y - 0.3413193965 * m.z,
          -0.0041960863 * m.x - 0.7034186147 * m.y + 1.7076147010 * m.z));
      }
      // How well a place suits, 0 to 1, drawn in its grade (ZONE_GRADES): 2 good, 1 fair, 0 poor,
      // each fading into the next across ZONE_GRADE_BLEND either side of their edge.
      vec4 graded(float v) {
        float grade = smoothstep(${(ZONE_GRADES[0] - ZONE_GRADE_BLEND).toFixed(3)}, ${(ZONE_GRADES[0] + ZONE_GRADE_BLEND).toFixed(3)}, v) + smoothstep(${(ZONE_GRADES[1] - ZONE_GRADE_BLEND).toFixed(3)}, ${(ZONE_GRADES[1] + ZONE_GRADE_BLEND).toFixed(3)}, v);
        float turn = (1.0 - grade / 2.0) * ${(ZONE_HUE_TURN_DEG * Math.PI / 180).toFixed(6)};
        return vec4(turnHue(accent, turn), mix(0.2, 0.47, grade / 2.0));
      }
      vec2 gAt(vec3 p, vec2 r, float eyeX) {
        vec3 g = normalize(lamp - p) + normalize(vec3(eyeOffset.x + eyeX, eyeOffset.y, distance) - p);
        return vec2(-g.x * r.y + g.y * r.x, dot(g.xy, r));
      }
      float depthAt(vec3 p, vec2 r) {
        float lo = 1e9, hi = -1e9, grMax = 0.0;
        // Five evenly spaced head positions: smooth enough at disc scale, half the fill cost.
        for (int i = 0; i < 5; i++) {
          vec2 g = gAt(p, r, span * (float(i) / 2.0 - 1.0));
          lo = min(lo, g.x);
          hi = max(hi, g.x);
          grMax = max(grMax, abs(g.y));
        }
        float absLo = min(abs(lo), abs(hi)), absHi = max(abs(lo), abs(hi));
        float band = smoothstep(0.15, 0.22, absLo) * (1.0 - smoothstep(0.70, 0.84, absHi));
        float rr = grMax / 0.55;
        return lo * hi <= 0.0 ? 0.0 : smoothstep(0.056, 0.22, hi - lo) * band * exp(-0.5 * rr * rr);
      }
      bool glareAt(vec3 p, vec2 r) {
        float lo = 1e9, hi = -1e9;
        for (int i = 0; i < 5; i++) {
          float gt = gAt(p, r, span * (float(i) / 2.0 - 1.0)).x;
          lo = min(lo, gt);
          hi = max(hi, gt);
        }
        return lo * hi <= 0.0 || min(abs(lo), abs(hi)) < 0.05;
      }
      float colourAt(vec3 p, vec2 r) {
        // Seen from the head centre, as colour pictures are solved.
        vec2 g = abs(gAt(p, r, 0.0));
        float reach = smoothstep(colourReach.x, colourReach.y, g.x) * (1.0 - smoothstep(0.48, 0.60, g.x));
        float along = min(1.0, pow(0.33 / max(g.x, 0.24), 1.5));
        float br = g.y / 0.46;
        return reach * along * exp(-0.5 * br * br);
      }
      bool cropEdge(vec2 cuv, float px) {
        float lo = 1.0;
        float hi = 0.0;
        vec2 d = vec2(px, 0.0);
        vec2 e = vec2(0.0, px);
        vec2 dg = vec2(px * 0.7071, px * 0.7071);
        float s0 = texture2D(cropMap, cuv + d).r;
        float s1 = texture2D(cropMap, cuv - d).r;
        float s2 = texture2D(cropMap, cuv + e).r;
        float s3 = texture2D(cropMap, cuv - e).r;
        float s4 = texture2D(cropMap, cuv + dg).r;
        float s5 = texture2D(cropMap, cuv - dg).r;
        float s6 = texture2D(cropMap, cuv + vec2(dg.x, -dg.y)).r;
        float s7 = texture2D(cropMap, cuv + vec2(-dg.x, dg.y)).r;
        lo = min(min(min(s0, s1), min(s2, s3)), min(min(s4, s5), min(s6, s7)));
        hi = max(max(max(s0, s1), max(s2, s3)), max(max(s4, s5), max(s6, s7)));
        return lo < 0.5 && hi >= 0.5;
      }
      // The crops' boundary is dashed, where a picture's frame is solid. Its dashes go by the angle
      // along what runs round the disc and by the radius along what runs across it.
      bool dashAt(vec2 q, vec2 cuv, float px, bool rim) {
        float r = length(q);
        vec2 n = vec2(texture2D(cropMap, cuv + vec2(px, 0.0)).r - texture2D(cropMap, cuv - vec2(px, 0.0)).r, texture2D(cropMap, cuv - vec2(0.0, px)).r - texture2D(cropMap, cuv + vec2(0.0, px)).r);
        bool across = !rim && abs(dot(normalize(n + vec2(1e-5)), q / r)) < 0.7071;
        float at = across ? r / 4.0 : atan(q.y, q.x) / 6.2831853 * (r > 0.65 * outer ? 90.0 : 40.0);
        return fract(at) < 0.6;
      }
      void main() {
        float c = cos(phi), s = sin(phi);
        vec2 q = vec2(at.x * c - at.y * s, at.x * s + at.y * c);
        vec4 violet = vec4(accent, 1.0);
        if (hasCrop > 0.5) {
          float across = max(2.0 * outer, 1e-4);
          vec2 cuv = vec2(q.x, -q.y) / across + 0.5;
          float m = texture2D(cropMap, cuv).r;
          float rim = min(length(at) - inner, outer - length(at));
          bool round = m >= 0.5 && rim < 0.6;
          if ((round || cropEdge(cuv, 0.3 / across)) && dashAt(q, cuv, 0.6 / across, round)) {
            gl_FragColor = vec4(violet.rgb, edge);
            return;
          }
        }
        if (kind > 2.5) discard;
        // A spinning position is seen as each place passes the look, so only its radius counts.
        vec2 seen = spin > 0.5 ? length(at) * vec2(sin(lookRad), cos(lookRad)) : at;
        vec3 p = vec3(seen, 0.0);
        vec2 r = normalize(seen);
        float line = fract((at.x + at.y) / 1.41421 / hatchMm);
        vec4 hatched = vec4(hatch, line < 0.22 ? 0.27 : 0.0);
        if (kind < 1.5) {
          // Depth and colour, faded into each other by colourMix.
          float d = colourMix < 0.999 ? depthAt(p, r) : 0.0;
          float k = colourMix > 0.001 ? colourAt(p, r) : 0.0;
          vec4 depthLook = d < 0.12 ? hatched : graded(d);
          vec4 colourLook = k < 0.12 ? hatched : graded(k);
          // Mixed with alpha carried along, so a fade does not flash the hatch through.
          vec4 a = vec4(depthLook.rgb * depthLook.a, depthLook.a), b = vec4(colourLook.rgb * colourLook.a, colourLook.a);
          vec4 m = mix(a, b, colourMix * colourMix * (3.0 - 2.0 * colourMix));
          gl_FragColor = m.a > 0.0 ? vec4(m.rgb / m.a, m.a) : vec4(0.0);
          return;
        }
        bool dead = glareAt(p, r);
        float strength = dead ? 0.0 : max(suit.x > 0.0 ? suit.x * depthAt(p, r) : 0.0, suit.y > 0.0 ? suit.y * colourAt(p, r) : 0.0);
        if (!dead && strength < 0.12) discard;
        gl_FragColor = dead ? hatched : graded(strength);
      }
    `,
  })
}
