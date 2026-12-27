<template>
  <div class="adv">
    <button type="button" class="toggle small" :aria-expanded="open" @click="open = !open">
      <UiIcon :path="mdiChevronRight" :class="{ on: open }" />{{ label ?? t('common.advanced') }}
    </button>
    <UiFold :open="open"><div class="body"><slot /></div></UiFold>
  </div>
</template>

<script setup lang="ts">
import { mdiChevronRight } from '@mdi/js'
import { t } from '../i18n'
import UiFold from './UiFold.vue'
import UiIcon from './UiIcon.vue'

defineProps<{ label?: string }>()
/** Whether the settings inside are shown. */
const open = defineModel<boolean>('open', { default: false })
</script>

<style scoped>
.adv { display: flex; flex-direction: column; }
.toggle { align-self: flex-start; display: inline-flex; align-items: center; gap: 2px; height: var(--oc-size-sm); padding: 0 var(--oc-space-xs) 0 0; border: 0; border-radius: var(--oc-radius-control); background: transparent; color: var(--oc-fg-muted); }
.toggle:hover { color: var(--oc-fg-default); }
.toggle svg { transition: transform var(--oc-duration-fold) var(--oc-ease); }
.toggle svg.on { transform: rotate(90deg); }
/* Under the heading's words, in from the chevron. */
.body { padding: var(--oc-space-sm) 0 0 calc(16px + 2px); display: flex; flex-direction: column; gap: var(--oc-space-sm); }
</style>
