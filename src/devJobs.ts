// Dev builds only: a pretend job, to look at the process page and its rail entry without
// a drive, a disc or a design. Nothing here calls the backend.
import { CANCELLED } from './api'
import { DEFAULT_DISTANCE_MM, DISC_PHYSICAL_OUTER_MM, LAMP_HELD_MM } from './holo/constants'
import { t } from './i18n'
import { mcpDemo } from './mcp'
import { useProcess, type DiscPicture, type StepContext, type ViewingSetup } from './stores/process'
import { useStudio } from './stores/studio'

const TICK_MS = 200

/** Runs `seconds` of pretend work, failing at `failAt` (0..1) when given. */
function pretend(seconds: number, failAt?: number) {
  return async ({ report }: StepContext) => {
    const p = useProcess()
    const ticks = Math.round((seconds * 1000) / TICK_MS)
    for (let i = 0; i <= ticks; i++) {
      if (p.stopping) throw CANCELLED
      if (failAt != null && i / ticks >= failAt) throw 'Simulated failure'
      report((100 * i) / ticks)
      await new Promise((r) => setTimeout(r, TICK_MS))
    }
  }
}

export function startMockJob(fail = false) {
  useProcess().open({
    title: () => t('holo.burnTitle'),
    note: 'Dev mock',
    writes: false,
    steps: [
      { label: () => t('holo.compose'), estimate: () => 4, run: pretend(4) },
      { label: () => t('process.writeDisc'), estimate: () => 20, dangerous: () => true, run: pretend(20, fail ? 0.6 : undefined) },
    ],
  })
}

/**
 * A pretend hologram burn: the design open in the designer grows on the disc as it is "written",
 * and the viewing guide shows how to look at it. With no design open, colour spokes stand in.
 */
export function startMockHoloBurn() {
  const shown = useStudio().holo?.burnLook()
  const viewing: ViewingSetup[] = shown?.viewing ?? [{ mode: 'real', tiltDeg: 0, lampMm: LAMP_HELD_MM, distanceMm: DEFAULT_DISTANCE_MM }]
  useProcess().open({
    title: () => t('holo.burnTitle'),
    note: 'Dev mock',
    writes: false,
    writeStep: 1,
    viewing,
    picture: shown?.picture ?? testPicture(),
    steps: [
      { label: () => t('holo.compose'), estimate: () => 3, run: pretend(3) },
      { label: () => t('process.writeDisc'), estimate: () => 20, dangerous: () => true, run: pretend(20) },
    ],
  })
}

/** Colour spokes round the disc, for a mock burn with no design open. */
function testPicture(): DiscPicture {
  const px = 512
  const c = document.createElement('canvas')
  c.width = c.height = px
  const g = c.getContext('2d')!
  for (let i = 0; i < 36; i++) {
    g.fillStyle = `hsl(${i * 10} 80% 55%)`
    g.beginPath()
    g.moveTo(px / 2, px / 2)
    g.arc(px / 2, px / 2, px / 2, (i * Math.PI) / 18, ((i + 1) * Math.PI) / 18)
    g.fill()
  }
  return { image: c, halfMm: DISC_PHYSICAL_OUTER_MM }
}

/** The looks of the rail's dots while an agent is at work. */
export const DOT_LOOKS = [
  { title: 'View', kind: 'view' },
  { title: 'Edit', kind: 'edit' },
  { title: 'Render', kind: 'render' },
  { title: 'Files', kind: 'files' },
  { title: 'Prepare', kind: 'prepare' },
  { title: 'Disc', kind: 'disc' },
  { title: 'Failed', kind: 'edit', failed: true },
  { title: 'Resting', kind: null },
] as const
/** Two rounds of the slowest, ms. */
const LOOK_MS = 2800
let looking = 0
/** Shows one look until another is chosen, or lets the dots go. */
export function showDots(look: (typeof DOT_LOOKS)[number] | null) {
  clearTimeout(looking)
  mcpDemo.value = look
}
/** Every look in turn, and then none. */
export function playDots(at = 0) {
  showDots(DOT_LOOKS[at] ?? null)
  if (at < DOT_LOOKS.length) looking = window.setTimeout(() => playDots(at + 1), LOOK_MS)
}

/** A pretend burn that hits the MID mismatch confirmation, even without a real disc. */
export function startMockMidCheck() {
  const want = useStudio().preset?.mediaId || 'CMC MAG. AM3'
  const have = 'MOCK-OTHER-MID'
  useProcess().open({
    title: () => t('holo.burnTitle'),
    note: 'Dev mock: MID mismatch',
    writes: false,
    steps: [
      {
        label: () => t('process.writeDisc'),
        estimate: () => 4,
        dangerous: () => true,
        run: async (ctx) => {
          if (!(await ctx.ask(t('burn.midAsk', { have, want }), t('burn.midContinue')))) throw t('burn.midDeclined')
          await pretend(3)(ctx)
        },
      },
    ],
  })
}
