<template>
  <svg
    v-if="mark"
    class="version-mark"
    :viewBox="`0 0 ${mark.size} ${mark.size}`"
    :width="mark.size"
    :height="mark.size"
    shape-rendering="crispEdges"
    aria-hidden="true"
  >
    <path class="frame" :d="mark.frame" />
    <path class="data" :d="mark.path" />
  </svg>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import { encodeVersion } from '../versionMark'

const props = defineProps<{ version: string }>()
const mark = computed(() => encodeVersion(props.version))
</script>

<style scoped>
.version-mark {
  flex: none;
  color: currentColor;
  vertical-align: middle;
}
.version-mark .frame {
  fill: currentColor;
  opacity: 0.18;
}
.version-mark .data {
  fill: currentColor;
  opacity: 0.26;
}
</style>
