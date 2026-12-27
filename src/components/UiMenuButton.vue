<template>
  <UiButton ref="button" icon-only variant="ghost" :icon="icon" :aria-label="label" aria-haspopup="menu" :aria-expanded="open" @click.stop="toggle" @keydown.enter.stop />
  <Teleport to="body">
    <div v-if="open" ref="menu" class="menu" role="menu" :aria-label="label" :style="place" @keydown="onKey">
      <button
        v-for="a in actions"
        :key="a.key"
        type="button"
        class="item"
        :class="{ danger: a.danger }"
        role="menuitem"
        :disabled="a.disabled"
        :data-tooltip="a.tooltip"
        data-tooltip-placement="left"
        @click="pick(a)"
      >
        <UiIcon :path="a.icon" />
        <span class="grow ellipsis">{{ a.title }}</span>
      </button>
    </div>
  </Teleport>
</template>

<script setup lang="ts">
// A row's lesser actions behind one button. The menu is set on the page itself, so a row's own
// stacking (its glass) never covers it, and it opens below the button, or above
// where there is no room, its right edge on the button's.
import { computed, nextTick, onBeforeUnmount, ref } from 'vue'
import UiButton from './UiButton.vue'
import UiIcon from './UiIcon.vue'

export interface MenuItem {
  key: string
  title: string
  icon: string
  disabled?: boolean
  /** Why it is disabled, or more about it. */
  tooltip?: string
  danger?: boolean
  run: () => void
}

defineProps<{ label: string; icon: string; actions: MenuItem[] }>()
const open = ref(false)
const button = ref<InstanceType<typeof UiButton> | null>(null)
const menu = ref<HTMLElement | null>(null)
const anchor = ref<DOMRect | null>(null)
const up = ref(false)
/** Room kept between the button and the menu, and from the window's edge. */
const GAP_PX = 4

const place = computed(() => {
  const r = anchor.value
  if (!r) return {}
  const right = `${Math.max(GAP_PX, window.innerWidth - r.right)}px`
  return up.value ? { bottom: `${window.innerHeight - r.top + GAP_PX}px`, right } : { top: `${r.bottom + GAP_PX}px`, right }
})

function el(): HTMLElement | null {
  return (button.value?.$el as HTMLElement | undefined) ?? null
}
function close() {
  open.value = false
  document.removeEventListener('pointerdown', outside, true)
  window.removeEventListener('blur', close)
  window.removeEventListener('resize', close)
  document.removeEventListener('scroll', close, true)
}
function outside(e: PointerEvent) {
  const t = e.target as Node
  if (!menu.value?.contains(t) && !el()?.contains(t)) close()
}
async function toggle() {
  if (open.value) return close()
  anchor.value = el()?.getBoundingClientRect() ?? null
  up.value = false
  open.value = true
  document.addEventListener('pointerdown', outside, true)
  window.addEventListener('blur', close)
  window.addEventListener('resize', close)
  document.addEventListener('scroll', close, true)
  await nextTick()
  const tall = menu.value?.offsetHeight ?? 0
  up.value = !!anchor.value && anchor.value.bottom + tall + 2 * GAP_PX > window.innerHeight && anchor.value.top > tall + 2 * GAP_PX
  menu.value?.querySelector<HTMLButtonElement>('.item:not(:disabled)')?.focus()
}
function pick(a: MenuItem) {
  close()
  a.run()
}
function onKey(e: KeyboardEvent) {
  const items = [...(menu.value?.querySelectorAll<HTMLButtonElement>('.item:not(:disabled)') ?? [])]
  const at = items.indexOf(document.activeElement as HTMLButtonElement)
  if (e.key === 'Escape') {
    e.preventDefault()
    close()
    el()?.focus()
  } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
    e.preventDefault()
    const step = e.key === 'ArrowDown' ? 1 : -1
    items[(at + step + items.length) % items.length]?.focus()
  }
}
onBeforeUnmount(close)
</script>

<style scoped>
.menu { position: fixed; z-index: var(--oc-z-overlay); min-width: 180px; padding: 3px; background: var(--oc-bg-surface); border: 1px solid var(--oc-border-default); border-radius: var(--oc-radius-control); box-shadow: var(--oc-shadow-md); }
.item { width: 100%; height: var(--oc-size-md); display: flex; align-items: center; gap: var(--oc-space-xs); padding: 0 var(--oc-space-sm); border: 0; border-radius: 4px; background: transparent; color: var(--oc-fg-default); text-align: left; }
.item:hover:not(:disabled), .item:focus-visible { background-color: var(--oc-bg-hover); box-shadow: none; }
.item:disabled { opacity: var(--oc-opacity-disabled); }
.item svg { flex: none; color: var(--oc-fg-muted); }
.item.danger, .item.danger svg { color: var(--oc-fg-danger); }
</style>
