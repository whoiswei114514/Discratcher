<template>
  <UiButton :data-tooltip="text" @click="copy"><slot /></UiButton>
</template>

<script setup lang="ts">
// Every button that puts text on the clipboard: pointed at, it shows exactly what it would copy.
import { notifyError } from '../notices'
import UiButton from './UiButton.vue'

const props = defineProps<{ text: string }>()
const emit = defineEmits<{ copied: [] }>()

async function copy() {
  try {
    await navigator.clipboard.writeText(props.text)
    emit('copied')
  } catch (e) {
    notifyError(String(e))
  }
}
</script>
