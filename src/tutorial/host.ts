// When a tour starts and stops: by itself when its page is reached and it is due, or from the
// Help menu.
import { computed, nextTick, onMounted, watch } from 'vue'
import { openDialogs } from '../components/UiDialog.vue'
import { useProcess } from '../stores/process'
import { useStudio } from '../stores/studio'
import { stopTutorial, startTutorial, tutorialDue, tutorialSession, type TutorialId } from './tutorials'

/** The tour that belongs to what is on screen. */
function tourHere(s: ReturnType<typeof useStudio>): TutorialId | null {
  switch (s.view) {
    case 'home': return 'overview'
    case 'models': return 'models'
    case 'calibrate': return 'calibrate'
    case 'holo': return s.holo?.editing() ? 'design' : null
    default: return null
  }
}

function begin(s: ReturnType<typeof useStudio>, id: TutorialId) {
  // The designer's steps point at parts that may be folded away or behind the preview.
  if (id === 'design') s.holo?.showForTour()
  startTutorial(id)
}

/** `blocked` while something else is asking for the user's attention. */
export function useTutorialHost(blocked: () => boolean) {
  const s = useStudio()
  const process = useProcess()
  const here = computed(() => tourHere(s))
  const busy = computed(() => !!s.job || process.status === 'running')
  onMounted(() => {
    watch(
      [here, busy, blocked, tutorialSession, openDialogs],
      ([place, working]) => {
        const running = tutorialSession.value
        if (running && (working || running.id !== place)) stopTutorial()
        if (tutorialSession.value || !place || !tutorialDue(place) || working || blocked() || openDialogs.value) return
        begin(s, place)
      },
      { immediate: true, flush: 'post' },
    )
  })
}

/** This page's tour once more; from a page without one, the overview. */
export function replayTutorial() {
  const s = useStudio()
  stopTutorial()
  const id = tourHere(s) ?? 'overview'
  if (id === 'overview') s.view = 'home'
  void nextTick(() => begin(s, id))
}
