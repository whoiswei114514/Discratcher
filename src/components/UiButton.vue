<template>
  <button class="btn" :class="[variant, size, { icon: iconOnly, external, busy }]" :type="type" :disabled="disabled || busy" :aria-busy="busy || undefined" :data-tooltip="iconOnly ? $attrs['aria-label'] : undefined">
    <UiIcon v-if="busy" class="spin" :path="mdiLoading" />
    <UiIcon v-else-if="icon" :path="icon" />
    <span v-if="$slots.default" class="label"><slot /></span>
    <UiIcon v-if="external" class="leaves" :path="mdiOpenInNew" :size="12" />
  </button>
</template>

<script setup lang="ts">
import { mdiLoading, mdiOpenInNew } from '@mdi/js'
import UiIcon from './UiIcon.vue'

withDefaults(
  defineProps<{ variant?: 'solid' | 'soft' | 'ghost' | 'danger'; size?: 'md' | 'lg'; type?: 'button' | 'submit'; icon?: string; iconOnly?: boolean; /** Opens a page in the browser, and says so with its mark. */ external?: boolean; disabled?: boolean; /** At work: the icon turns, and the button waits. */ busy?: boolean }>(),
  { variant: 'soft', size: 'md', type: 'button' },
)
</script>

<style scoped>
.btn {
  height: var(--oc-size-md);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: var(--oc-space-xs);
  padding: 0 var(--oc-space-md);
  border: 0;
  border-radius: var(--oc-radius-control);
  background-color: transparent;
  white-space: nowrap;
  transition: background-color var(--oc-duration-quick) var(--oc-ease);
}
.btn:hover:not(:disabled) { background-image: linear-gradient(var(--oc-bg-hover), var(--oc-bg-hover)); }
.btn:disabled { opacity: var(--oc-opacity-disabled); cursor: default; }
.solid { background-color: var(--oc-bg-accent); color: var(--oc-accent-fg); }
.solid:hover:not(:disabled) { background-image: none; background-color: var(--oc-bg-accent-hover); }
.soft { background-color: var(--oc-btn-soft); box-shadow: var(--oc-btn-soft-edge); }
.soft:focus-visible { box-shadow: var(--oc-focus-ring); }
.danger { background-color: var(--oc-bg-danger-subtle); color: var(--oc-fg-danger); }
.icon { width: var(--oc-size-md); padding: 0; }
.icon.external { width: auto; gap: 2px; padding: 0 var(--oc-space-2xs); }
.leaves { flex: none; opacity: 0.7; }
/* Busy, the button keeps its colour: it is waiting, not unavailable. */
.btn.busy:disabled { opacity: 1; cursor: progress; }
.spin { animation: spin var(--oc-duration-spin) linear infinite; }
@keyframes spin { to { transform: rotate(360deg); } }
@media (prefers-reduced-motion: reduce) { .spin { animation-duration: calc(var(--oc-duration-spin) * 3); } }
/* A row of icon buttons stays quiet until one is pointed at. */
.ghost.icon:not(:hover:not(:disabled)) { color: var(--oc-fg-muted); }
.lg { height: var(--oc-size-lg); padding: 0 var(--oc-space-lg); }
</style>
