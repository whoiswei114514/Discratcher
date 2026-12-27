// The guided tours and where each one has got to.
//
// A step's words are `tour.<tour>.<step>.title` and `.desc` in the locale files; its targets are
// whatever carries the same `data-tutorial`. In a description, a new line starts a new
// paragraph, `> ` a note and `*…*` is stressed.
import { computed, ref, shallowRef } from 'vue'

export interface TutorialStep {
  id: string
  /** Left out, the step is a message pointing nowhere. */
  targets?: string[]
  /** The targets can be used while the step is up; otherwise it is only shown. */
  interactive?: boolean
}

export const TUTORIALS = {
  overview: [
    { id: 'welcome' },
    // Going there ends this tour and starts the library's.
    { id: 'library', targets: ['rail.models', 'home.search'], interactive: true },
  ],
  models: [
    { id: 'intro' },
    { id: 'search', targets: ['models.search', 'models.loupe'], interactive: true },
    { id: 'filter', targets: ['models.advanced'], interactive: true },
    { id: 'missing', targets: ['rail.calibrate'], interactive: true },
  ],
  calibrate: [
    { id: 'insert', targets: ['cal.line'] },
    { id: 'start', targets: ['cal.button'], interactive: true },
  ],
  design: [
    { id: 'add', targets: ['holo.add'], interactive: true },
    { id: 'viewport', targets: ['holo.viewport'] },
    { id: 'positions', targets: ['holo.positions'] },
    { id: 'previewTab', targets: ['holo.tabs'], interactive: true },
    { id: 'preview', targets: ['holo.preview'] },
    { id: 'burn', targets: ['holo.burn'] },
  ],
} satisfies Record<string, TutorialStep[]>

export type TutorialId = keyof typeof TUTORIALS

export interface TutorialSession { id: TutorialId; index: number; total: number; step: TutorialStep }

const STORAGE_KEY = 'discratcher.tutorials.done'
const IDS = Object.keys(TUTORIALS) as TutorialId[]

function storedDone(): TutorialId[] {
  try {
    const list: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? '[]')
    return Array.isArray(list) ? IDS.filter((id) => list.includes(id)) : []
  } catch {
    return []
  }
}
/** The tours that have been shown or turned down; the rest come when their page is reached. */
const done = ref(storedDone())

function setDone(ids: TutorialId[]) {
  done.value = ids
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(ids))
  } catch {
    // Not remembered: the tours come back next time.
  }
}
export const tutorialDue = (id: TutorialId) => !done.value.includes(id)
/** For Settings to list. */
export const spentTutorials = computed(() => IDS.filter((id) => done.value.includes(id)))
export const restoreTutorial = (id: TutorialId) => setDone(done.value.filter((other) => other !== id))

export const tutorialSession = shallowRef<TutorialSession | null>(null)

function at(id: TutorialId, index: number): TutorialSession | null {
  const steps: TutorialStep[] = TUTORIALS[id]
  return steps[index] ? { id, index, total: steps.length, step: steps[index] } : null
}

export function startTutorial(id: TutorialId) {
  if (tutorialSession.value) return
  if (tutorialDue(id)) setDone([...done.value, id])
  tutorialSession.value = at(id, 0)
}

export function nextTutorialStep() {
  const now = tutorialSession.value
  if (now) tutorialSession.value = at(now.id, now.index + 1)
}

/** For the app to say that the user has done what a step asked; ignored at any other step. */
export function completeTutorialStep(id: TutorialId, step: string) {
  const now = tutorialSession.value
  if (now?.id === id && now.step.id === step) nextTutorialStep()
}

/** Puts the tour away because what it points at has gone; the others still come. */
export function stopTutorial() {
  tutorialSession.value = null
}

/** The user ends it, and no tour comes unasked after. */
export function dismissTutorial() {
  setDone(IDS)
  stopTutorial()
}
