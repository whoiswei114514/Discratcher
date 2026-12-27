<template>
  <div class="back" @mousedown.self="$emit('close')">
    <div class="dlg" :class="{ wide }" role="dialog" aria-modal="true" :aria-label="title">
      <div class="title"><slot name="title">{{ title }}</slot></div>
      <div class="body"><slot /></div>
      <div class="foot"><slot name="actions" /></div>
    </div>
  </div>
</template>

<script lang="ts">
import { ref } from 'vue'

/** How many dialogs are up, for whatever has to wait for them to go. */
export const openDialogs = ref(0)
</script>

<script setup lang="ts">
import { onMounted, onUnmounted } from 'vue'

defineProps<{ title: string; wide?: boolean }>()
defineEmits<{ close: [] }>()
onMounted(() => openDialogs.value++)
onUnmounted(() => openDialogs.value--)
</script>

<style scoped>
.back { position: fixed; inset: 0; z-index: 1000; display: grid; place-items: center; background: var(--oc-bg-modal-backdrop); }
.dlg { width: 520px; background: var(--oc-bg-surface); border: 1px solid var(--oc-border-default); border-radius: var(--oc-radius-surface); box-shadow: var(--oc-shadow-lg); padding: var(--oc-space-lg); display: flex; flex-direction: column; gap: var(--oc-space-md); }
.dlg.wide { width: min(820px, calc(100vw - 32px)); }
.body { display: flex; flex-direction: column; gap: var(--oc-space-sm); }
.foot { display: flex; justify-content: flex-end; gap: var(--oc-space-sm); }
</style>
