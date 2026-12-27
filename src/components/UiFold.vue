<template>
  <Transition name="fold">
    <div v-if="open" class="fold"><div class="clip"><slot /></div></div>
  </Transition>
</template>

<script setup lang="ts">
// What unfolds under a control: it slides open to its own height and shut again. Not there while shut.
defineProps<{ open: boolean }>()
</script>

<style scoped>
.fold { display: grid; grid-template: 1fr / minmax(0, 1fr); }
.clip { min-width: 0; }
.fold-enter-active, .fold-leave-active { transition: grid-template-rows var(--oc-duration-fold) var(--oc-ease), opacity var(--oc-duration-fold) var(--oc-ease); }
.fold-enter-from, .fold-leave-to { grid-template-rows: 0fr; opacity: 0; }
/* Cut off only on the way, so that focus rings and shadows show whole once open. */
.fold-enter-active > .clip, .fold-leave-active > .clip { min-height: 0; overflow: hidden; }
.fold-leave-active { pointer-events: none; }
</style>
