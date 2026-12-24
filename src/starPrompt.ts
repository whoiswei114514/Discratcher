// Asks for a star on GitHub after the 4th finished burn or calibration, then the 8th, 16th and so
// on, until the user has once gone to the page.
import { ref } from 'vue'

const KEY = 'discratcher.star'
const FIRST = 4

interface StarState {
  /** Burns and calibrations finished on this machine. */
  count: number
  /** The count the prompt is next shown at. */
  next: number
  /** The user went to the page: never asked again. */
  done: boolean
}

function load(): StarState {
  const fresh = { count: 0, next: FIRST, done: false }
  try {
    const kept = JSON.parse(localStorage.getItem(KEY) ?? 'null') as Partial<StarState> | null
    if (!kept) return fresh
    const n = (v: unknown, d: number) => (typeof v === 'number' && Number.isFinite(v) && v >= 0 ? v : d)
    return { count: n(kept.count, 0), next: Math.max(FIRST, n(kept.next, FIRST)), done: kept.done === true }
  } catch {
    return fresh
  }
}

const state = load()
function keep() {
  try {
    localStorage.setItem(KEY, JSON.stringify(state))
  } catch {
    // Storage unavailable: counted for this session only.
  }
}

/** How many jobs the prompt speaks of while it is up; 0 while it is not. */
export const starAsk = ref(0)

/** A burn or a calibration finished. */
export function countForStar() {
  state.count++
  if (!state.done && state.count >= state.next) {
    // Moved on now rather than on the answer, so an app closed over the prompt does not ask again next time.
    while (state.next <= state.count) state.next *= 2
    starAsk.value = state.count
  }
  keep()
}

/** The prompt was answered; `went` when the user opened the page. */
export function answerStar(went: boolean) {
  starAsk.value = 0
  if (went) state.done = true
  keep()
}
