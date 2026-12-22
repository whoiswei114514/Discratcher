<template>
  <button type="button" class="help" :aria-label="label" :data-tooltip="label" data-tooltip-placement="right" @click.stop>
    <UiIcon :path="mdiHelpCircleOutline" :size="13" />
  </button>
</template>

<script setup lang="ts">
import { mdiHelpCircleOutline } from '@mdi/js'
import UiIcon from './UiIcon.vue'

defineProps<{ label: string }>()
</script>

<style scoped>
.help { flex: none; width: var(--oc-size-sm); height: var(--oc-size-sm); display: grid; place-items: center; padding: 0; border: 0; border-radius: 50%; background: transparent; color: var(--oc-fg-muted); cursor: help; }
.help:hover, .help:focus-visible { color: var(--oc-fg-default); background: var(--oc-bg-hover); }
</style>
