<template>
  <span v-if="cells" class="version-mark" aria-hidden="true">
    <i v-for="(on, i) in cells" :key="i" :class="{ on }" />
  </span>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import { encodeVersion } from '../versionMark'

const props = defineProps<{ version: string }>()
const cells = computed(() => encodeVersion(props.version))
</script>

<style scoped>
.version-mark {
  display: inline-grid;
  flex: none;
  grid-template-columns: repeat(5, 2px);
  grid-auto-rows: 2px;
  gap: 1px;
  color: currentColor;
}
.version-mark i {
  display: block;
}
.version-mark i.on {
  background: currentColor;
  opacity: 0.16;
}
</style>
