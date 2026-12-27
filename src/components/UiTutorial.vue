<template>
  <Teleport to="body">
    <Transition name="tour" appear>
      <div v-if="session" v-show="!covered" ref="layer" class="tour-layer">
        <svg class="mask" aria-hidden="true">
          <defs>
            <mask id="tour-mask" maskUnits="userSpaceOnUse">
              <rect width="100%" height="100%" fill="white" />
              <rect v-for="(f, i) in frames" :key="i" v-bind="f" rx="6" fill="black" />
            </mask>
          </defs>
          <rect width="100%" height="100%" mask="url(#tour-mask)" class="shade" />
          <path :d="shield" fill-rule="evenodd" class="shield" />
          <template v-for="(h, i) in holes" :key="i">
            <path :d="tutorialConnector(space, h)" class="connector" />
            <rect v-bind="frames[i]" rx="6" class="outline" />
          </template>
        </svg>
        <span v-for="(h, i) in clickable" :key="i" class="click-hint" aria-hidden="true" :style="{ left: `${h.right + 4}px`, top: `${h.bottom + 4}px` }">
          <UiIcon :path="mdiCursorDefaultClickOutline" />
        </span>
        <div ref="card" class="card" role="dialog" :aria-label="t(`${key}.title`)" :style="{ left: `${space.left}px`, top: `${space.top}px`, width: `${space.right - space.left}px`, maxHeight: `${space.bottom - space.top}px` }">
          <div ref="body" class="body" aria-live="polite">
            <div class="small muted tabular">{{ session.index + 1 }} / {{ session.total }}</div>
            <strong>{{ t(`${key}.title`) }}</strong>
            <p v-for="(line, i) in lines" :key="i" class="muted" :class="{ note: line.note }"><template v-for="(part, j) in line.parts" :key="j"><strong v-if="j % 2">{{ part }}</strong><template v-else>{{ part }}</template></template></p>
            <p v-if="missing" class="small muted" role="status">{{ t('tour.missing') }}</p>
            <div class="actions">
              <UiButton variant="ghost" @click="dismissTutorial">{{ t('tour.exit') }}</UiButton>
              <UiButton class="next" variant="solid" @click="nextTutorialStep">{{ t(welcome ? 'tour.start' : last ? 'common.done' : 'tour.next') }}</UiButton>
            </div>
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<script setup lang="ts">
import { mdiCursorDefaultClickOutline } from '@mdi/js'
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import { t } from '../i18n'
import { findTutorialSpace, tutorialConnector, type Box } from '../tutorial/layout'
import { dismissTutorial, nextTutorialStep, tutorialSession as session } from '../tutorial/tutorials'
import UiButton from './UiButton.vue'
import { openDialogs } from './UiDialog.vue'
import UiIcon from './UiIcon.vue'

const layer = ref<HTMLElement | null>(null)
const card = ref<HTMLElement | null>(null)
const body = ref<HTMLElement | null>(null)
const holes = shallowRef<Box[]>([])
/** Those a click does something on. */
const clickable = shallowRef<Box[]>([])
const space = shallowRef<Box>({ left: 8, top: 8, right: 348, bottom: 260 })
const screen = shallowRef({ width: innerWidth, height: innerHeight })
const missing = ref(false)
/** The window's own buttons, where the page draws them: never shut off. */
const controls = shallowRef<DOMRect | null>(null)
/** A dialog is up: the tour waits behind it, out of the way. */
const covered = computed(() => openDialogs.value > 0)
let targets: HTMLElement[] = []
let queued = 0
/** How long a target may take to appear before the step says it is not there, ms. */
const TARGET_WAIT_MS = 700
let since = 0

const key = computed(() => `tour.${session.value?.id}.${session.value?.step.id}`)
const welcome = computed(() => session.value?.step.id === 'welcome')
const last = computed(() => !!session.value && session.value.index === session.value.total - 1)
const lines = computed(() => t(`${key.value}.desc`).split('\n').map((line) => ({ note: line.startsWith('> '), parts: line.replace(/^> /, '').split('*') })))
const frames = computed(() => holes.value.map((h) => ({ x: h.left - 4, y: h.top - 4, width: h.right - h.left + 8, height: h.bottom - h.top + 8 })))
/** Takes every click off the page, but for targets that are there to be used. */
const shield = computed(() => {
  const open = [...(session.value?.step.interactive ? holes.value : []), ...(controls.value ? [controls.value] : [])]
  const cut = open.map((h) => `M${h.left} ${h.top}H${h.right}V${h.bottom}H${h.left}Z`)
  return `M0 0H${screen.value.width}V${screen.value.height}H0Z${cut.join('')}`
})

function find(name: string) {
  return [...document.querySelectorAll<HTMLElement>(`[data-tutorial="${name}"]`)].find((el) => {
    const { width, height } = el.getBoundingClientRect()
    return width > 0 && height > 0
  })
}

function locate() {
  queued = 0
  const step = session.value?.step
  if (!step) return
  screen.value = { width: innerWidth, height: innerHeight }
  controls.value = document.querySelector('.titlebar .controls')?.getBoundingClientRect() ?? null
  targets = (step.targets ?? []).map(find).filter((el) => el !== undefined)
  // A view on its way in: leave the card where it is, and look again.
  if (step.targets && !targets.length && performance.now() - since < TARGET_WAIT_MS) {
    holes.value = clickable.value = []
    missing.value = false
    window.setTimeout(refresh, 100)
    return
  }
  const seen = targets.map((el) => ({ el, box: visiblePart(el) })).filter((x): x is { el: HTMLElement; box: Box } => !!x.box)
  holes.value = seen.map((x) => x.box)
  clickable.value = step.interactive ? seen.filter((x) => x.el.matches('button, input') || x.el.querySelector('button')).map((x) => x.box) : []
  missing.value = !!step.targets && !seen.length
  // Rounded up: offsetHeight rounds to nearest and could leave the card a fraction short.
  const height = body.value && Math.ceil(body.value.getBoundingClientRect().height)
  space.value = findTutorialSpace(holes.value, innerWidth, innerHeight, height ? height + 2 : 260)
}
/** What of it shows: inside the window and every box it scrolls in. */
function visiblePart(el: HTMLElement): Box | null {
  let { left, top, right, bottom } = el.getBoundingClientRect()
  for (let up = el.parentElement; up && up !== document.body; up = up.parentElement) {
    if (getComputedStyle(up).overflow === 'visible') continue
    const r = up.getBoundingClientRect()
    left = Math.max(left, r.left); top = Math.max(top, r.top)
    right = Math.min(right, r.right); bottom = Math.min(bottom, r.bottom)
  }
  left = Math.max(left, 0); top = Math.max(top, 0)
  right = Math.min(right, innerWidth); bottom = Math.min(bottom, innerHeight)
  return right > left && bottom > top ? { left, top, right, bottom } : null
}
const refresh = () => {
  if (session.value) queued ||= requestAnimationFrame(locate)
}

/** The card, a target in use, and the window's own buttons. */
function reachable(at: EventTarget | null) {
  if (!(at instanceof Element)) return false
  if (card.value?.contains(at) || at.closest('.titlebar .controls')) return true
  if (!session.value?.step.interactive) return false
  // A menu a target has opened stands on the page itself.
  return targets.some((el) => el.contains(at) || (!!at.closest('[role="menu"]') && !!el.querySelector('[aria-haspopup="menu"][aria-expanded="true"]')))
}
function restrictPointer(e: Event) {
  if (!session.value || covered.value || reachable(e.target)) return
  e.preventDefault()
  e.stopImmediatePropagation()
}
// The page's shortcuts would act behind the shade: only Escape, and keys for what is in reach.
function restrictKeys(e: KeyboardEvent) {
  if (!session.value || covered.value) return
  if (e.key === 'Escape') {
    dismissTutorial()
  } else if (e.key === 'Tab') {
    // Round the card's buttons and a target in use, never out into the rest of the page.
    const inUse = session.value.step.interactive ? targets.flatMap((el) => [el, ...el.querySelectorAll<HTMLElement>('*')]).filter((el) => el.matches('button:not(:disabled), input:not(:disabled), [tabindex="0"]')) : []
    const stops = [...inUse, ...card.value!.querySelectorAll('button')]
    const from = stops.indexOf(document.activeElement as HTMLElement)
    stops[(from + (e.shiftKey ? -1 : 1) + stops.length) % stops.length].focus()
  } else if (card.value?.contains(e.target as Node)) {
    // Enter and Space press them; the page hears none of it.
    e.stopImmediatePropagation()
    if (['Enter', ' '].includes(e.key)) return
  } else if (reachable(e.target)) {
    return
  }
  e.preventDefault()
  e.stopImmediatePropagation()
}

const observer = new MutationObserver((records) => {
  if (records.some((r) => !layer.value?.contains(r.target))) refresh()
})
const sizes = new ResizeObserver(refresh)
watch(covered, refresh)
watch(
  () => session.value?.step,
  (step) => {
    observer.disconnect()
    sizes.disconnect()
    if (!step) return
    observer.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ['style', 'class', 'inert'] })
    since = performance.now()
    locate()
    targets[0]?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
    for (const el of targets) sizes.observe(el)
    if (body.value) sizes.observe(body.value)
    // A field the step asks to be typed in gets the caret; otherwise Enter moves on.
    const field = (step.interactive && targets.find((el) => el.matches('input'))) || card.value?.querySelector<HTMLElement>('.next')
    field?.focus({ preventScroll: true })
    refresh()
  },
  { flush: 'post' },
)

const POINTER_EVENTS = ['pointerdown', 'mousedown', 'click', 'dblclick', 'auxclick', 'contextmenu']
onMounted(() => {
  addEventListener('resize', refresh)
  addEventListener('scroll', refresh, true)
  addEventListener('transitionend', refresh, true)
  addEventListener('keydown', restrictKeys, true)
  for (const type of POINTER_EVENTS) addEventListener(type, restrictPointer, true)
})
onBeforeUnmount(() => {
  cancelAnimationFrame(queued)
  observer.disconnect()
  sizes.disconnect()
  removeEventListener('resize', refresh)
  removeEventListener('scroll', refresh, true)
  removeEventListener('transitionend', refresh, true)
  removeEventListener('keydown', restrictKeys, true)
  for (const type of POINTER_EVENTS) removeEventListener(type, restrictPointer, true)
})
</script>

<style scoped>
/* Under the menus, pickers and tooltips that a target in use may open. */
.tour-layer { position: fixed; inset: 0; z-index: calc(var(--oc-z-overlay) - 1); pointer-events: none; }
.tour-enter-active, .tour-leave-active { transition: opacity var(--oc-duration) var(--oc-ease); }
.tour-enter-from, .tour-leave-to { opacity: 0; }
.tour-leave-active * { pointer-events: none !important; }
.mask { position: fixed; inset: 0; width: 100%; height: 100%; }
.shade { fill: var(--oc-bg-modal-backdrop); }
.shield { fill: transparent; pointer-events: fill; }
.outline { fill: none; stroke: var(--oc-accent); stroke-width: 2; }
.connector { fill: none; stroke: var(--oc-accent); stroke-width: 1.5; }
.click-hint { position: fixed; transform: translate(-50%, -50%); display: inline-flex; padding: var(--oc-space-2xs); color: var(--oc-fg-accent); background: var(--oc-bg-surface); border: 1px solid var(--oc-accent); border-radius: var(--oc-radius-control); }
.card { position: fixed; overflow-y: auto; pointer-events: auto; background: var(--oc-bg-surface); border: 1px solid var(--oc-border-default); border-radius: var(--oc-radius-surface); box-shadow: var(--oc-shadow-lg); user-select: none; transition: left var(--oc-duration-layout) var(--oc-ease), top var(--oc-duration-layout) var(--oc-ease), width var(--oc-duration-layout) var(--oc-ease); }
.body { display: flex; flex-direction: column; gap: var(--oc-space-sm); padding: var(--oc-space-md); }
.body strong { font-weight: 600; }
.body p { margin: 0; line-height: 1.6; }
.body p strong { color: var(--oc-fg-default); }
.body p.note { padding-left: var(--oc-space-sm); border-left: 2px solid var(--oc-border-default); }
.actions { display: flex; justify-content: flex-end; gap: var(--oc-space-sm); margin-top: var(--oc-space-2xs); }
@media (prefers-reduced-motion: reduce) { .card, .tour-enter-active, .tour-leave-active { transition: none; } }
</style>
