<template>
  <div ref="box" class="auto">
    <input
      ref="input"
      role="combobox"
      aria-autocomplete="list"
      :aria-label="label"
      :aria-expanded="open"
      :aria-controls="open ? listId : undefined"
      :aria-activedescendant="open && active >= 0 ? `${listId}-${active}` : undefined"
      :value="modelValue"
      :placeholder="placeholder"
      spellcheck="false"
      autocomplete="off"
      @input="onInput"
      @compositionstart="composing = true"
      @compositionend="onCompositionEnd"
      @focus="show"
      @blur="close"
      @keydown="onKey"
    />
    <Teleport to="body">
      <div v-if="open" :id="listId" ref="list" class="menu" role="listbox" :aria-label="label" data-overlay :style="placement">
        <button
          v-for="(o, i) in shown"
          :id="`${listId}-${i}`"
          :key="o"
          type="button"
          class="option"
          :class="{ active: i === active }"
          role="option"
          tabindex="-1"
          :aria-selected="i === active"
          @pointerenter="active = i"
          @mousedown.prevent
          @click="pick(o)"
        >
          <span class="grow ellipsis" :data-tooltip="o" data-tooltip-overflow>{{ o }}</span>
        </button>
      </div>
    </Teleport>
  </div>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, useId, watch, type CSSProperties } from 'vue'

/** Free text with suggestions: typing filters them, picking one fills the field, anything else typed stays. */
const props = withDefaults(defineProps<{ modelValue: string; suggestions: readonly string[]; label: string; placeholder?: string; sanitize?: (value: string) => string }>(), { placeholder: undefined, sanitize: undefined })
const emit = defineEmits<{ 'update:modelValue': [string]; pick: [string]; submit: [] }>()

const MAX_SHOWN = 8
const MENU_GAP = 4
const EDGE = 8
const OPTION_HEIGHT = 28

const listId = `auto-${useId()}`
const box = ref<HTMLElement | null>(null)
const input = ref<HTMLInputElement | null>(null)
const list = ref<HTMLElement | null>(null)
const focused = ref(false)
const dismissed = ref(false)
const composing = ref(false)
const active = ref(-1)
const placement = ref<CSSProperties>({})

/** Codes print with uneven spacing, so matching ignores case and punctuation. */
const squash = (s: string) => s.toLocaleLowerCase().replace(/[^\p{L}\p{N}]/gu, '')
const shown = computed(() => {
  const q = squash(props.modelValue)
  // Ones starting with what was typed come first; what is already typed in full is not offered again.
  const hits = props.suggestions.filter((o) => squash(o).includes(q) && o !== props.modelValue)
  return [...hits.filter((o) => squash(o).startsWith(q)), ...hits.filter((o) => !squash(o).startsWith(q))].slice(0, MAX_SHOWN)
})
const open = computed(() => focused.value && !dismissed.value && shown.value.length > 0)

function place() {
  if (!box.value) return
  const r = box.value.getBoundingClientRect()
  const below = window.innerHeight - r.bottom - MENU_GAP - EDGE
  const above = r.top - MENU_GAP - EDGE
  const wanted = shown.value.length * OPTION_HEIGHT + 10
  const flip = below < wanted && above > below
  placement.value = {
    left: `${r.left}px`,
    width: `${r.width}px`,
    maxHeight: `${flip ? above : below}px`,
    ...(flip ? { bottom: `${window.innerHeight - r.top + MENU_GAP}px` } : { top: `${r.bottom + MENU_GAP}px` }),
  }
}

function show() {
  focused.value = true
  dismissed.value = false
  active.value = -1
  place()
}
function close() {
  focused.value = false
}
function accept(e: Event) {
  const el = e.target as HTMLInputElement
  const raw = el.value
  const clean = props.sanitize ? props.sanitize(raw) : raw
  if (clean !== raw) el.value = clean
  emit('update:modelValue', clean)
  dismissed.value = false
  active.value = -1
  nextTick(place)
}
function onInput(e: Event) {
  if (composing.value) {
    emit('update:modelValue', (e.target as HTMLInputElement).value)
    return
  }
  accept(e)
}
function onCompositionEnd(e: Event) {
  composing.value = false
  accept(e)
}
function pick(o: string) {
  const value = props.sanitize ? props.sanitize(o) : o
  emit('update:modelValue', value)
  emit('pick', value)
  dismissed.value = true
}

function onKey(e: KeyboardEvent) {
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
    e.preventDefault()
    if (!open.value) {
      dismissed.value = false
      return
    }
    const n = shown.value.length
    active.value = e.key === 'ArrowDown' ? (active.value + 1) % n : (active.value - 1 + n) % n
  } else if (e.key === 'Enter' && open.value && active.value >= 0) {
    // Enter without a highlighted suggestion keeps what was typed.
    e.preventDefault()
    pick(shown.value[active.value])
  } else if (e.key === 'Enter') {
    // Enter on what was typed is the form's own Enter.
    emit('submit')
  } else if (e.key === 'Escape' && open.value) {
    e.preventDefault()
    e.stopPropagation()
    dismissed.value = true
  }
}

function onScroll(e: Event) {
  if (!list.value?.contains(e.target as Node)) dismissed.value = true
}
function listen(on: boolean) {
  const act = on ? 'addEventListener' : 'removeEventListener'
  window[act]('scroll', onScroll, true)
  window[act]('resize', place)
}

watch(open, (o) => {
  listen(o)
  if (o) place()
})
watch(active, async (i) => {
  await nextTick()
  list.value?.children[i]?.scrollIntoView({ block: 'nearest' })
})
onBeforeUnmount(() => listen(false))
</script>

<style scoped>
.auto { display: flex; min-width: 0; }
.auto input { flex: 1; min-width: 0; height: var(--oc-size-md); padding: 0 var(--oc-space-sm); border: 0; border-radius: var(--oc-radius-control); background: var(--oc-bg-raised); }
.auto input::placeholder { color: var(--oc-fg-muted); }
.menu { position: fixed; z-index: var(--oc-z-overlay); padding: var(--oc-space-2xs); overflow-y: auto; background: var(--oc-bg-surface); border: 1px solid var(--oc-border-default); border-radius: var(--oc-radius-control); box-shadow: var(--oc-shadow-md); }
.option { width: 100%; min-height: var(--oc-size-md); display: flex; align-items: center; padding: 0 var(--oc-space-sm); border: 0; border-radius: 4px; background: transparent; text-align: left; }
.option.active { background-image: linear-gradient(var(--oc-bg-hover), var(--oc-bg-hover)); }
</style>
