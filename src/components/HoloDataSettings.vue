<template>
  <UiSection name="data" :icon="mdiHarddisk" :title="t('holo.data')">
    <template #actions>
      <UiButton icon-only variant="ghost" :icon="mdiFilePlusOutline" :aria-label="t('holo.dataAddFiles')" @click="ring.addDataFiles" />
      <UiButton icon-only variant="ghost" :icon="mdiFolderPlusOutline" :aria-label="t('holo.dataAddFolder')" @click="ring.addDataFolder" />
    </template>
    <div v-if="sources.length" class="obj-list">
      <div v-for="src in sources" :key="src.path" class="obj-row file">
        <span class="thumb"><UiIcon :path="mdiFileOutline" :size="16" class="muted" /></span>
        <span class="grow ellipsis" :data-tooltip="src.path">{{ fileName(src.path) }}</span>
        <span class="obj-tools"><UiButton icon-only variant="ghost" :icon="mdiTrashCanOutline" :aria-label="t('holo.delete')" @click="ring.removeDataSource(src.path)" /></span>
      </div>
    </div>
    <div v-if="summary" class="facts">
      <div class="fact">
        <span>{{ t('holo.dataUsed') }}</span>
        <span class="mono muted">{{ byHand ? `${bytesText(summary.bytes)} / ${bytesText(summary.capacityBytes)}` : bytesText(summary.bytes) }}</span>
      </div>
      <div v-if="byHand" class="bar"><i :style="{ width: `${Math.min(100, (100 * summary.bytes) / Math.max(1, summary.capacityBytes))}%` }" /></div>
      <div v-else class="fact">
        <span>{{ t('holo.dataOuter') }}</span>
        <span class="mono muted">{{ mm(summary.outerMm) }}</span>
      </div>
    </div>
    <div v-if="ring.dataError.value" class="notice danger">
      <UiIcon :path="mdiAlertOutline" />
      <div class="grow">{{ ring.dataError.value }}</div>
    </div>
    <UiSwitch :model-value="!byHand" @update:model-value="ring.setDataAuto">{{ t('holo.dataAuto') }}</UiSwitch>
    <UiSlider v-if="byHand" :model-value="scene.data!.outerMm!" :label="t('holo.dataOuter')" :min="ring.dataMinMm.value" :max="ring.dataMaxMm.value" :step="0.1" :format="mm" @pointerdown="$emit('edit')" @update:model-value="ring.setDataOuter" />
    <label class="field">
      <span>{{ t('holo.volumeLabel') }}</span>
      <input class="text-input" :value="scene.volumeLabel ?? ''" :maxlength="MAX_VOLUME_LABEL" placeholder="DISCRATCHER_HOLO" autocomplete="off" spellcheck="false" @change="ring.setVolumeLabel($event.target as HTMLInputElement)" @keydown.enter.prevent="($event.target as HTMLInputElement).blur()" />
    </label>
  </UiSection>
</template>

<script setup lang="ts">
// Files in the inner ring: the disc also works as a data disc.
import { mdiAlertOutline, mdiFileOutline, mdiFilePlusOutline, mdiFolderPlusOutline, mdiHarddisk, mdiTrashCanOutline } from '@mdi/js'
import { computed } from 'vue'
import type { useDataRing } from '../holo/dataRing'
import { MAX_VOLUME_LABEL, type HoloScene } from '../holo/scene'
import { t } from '../i18n'
import { fileName } from '../layers'
import UiButton from './UiButton.vue'
import UiIcon from './UiIcon.vue'
import UiSection from './UiSection.vue'
import UiSlider from './UiSlider.vue'
import UiSwitch from './UiSwitch.vue'

const props = defineProps<{ scene: HoloScene; ring: ReturnType<typeof useDataRing> }>()
defineEmits<{ edit: [] }>()

const sources = computed(() => props.ring.dataSources.value)
const summary = computed(() => props.ring.dataSummary.value)
const byHand = computed(() => props.scene.data?.outerMm != null)

const mm = (x: number) => `${x.toFixed(1)} mm`
function bytesText(n: number): string {
  const units = ['B', 'KB', 'MB', 'GB']
  let i = 0
  while (n >= 1024 && i < units.length - 1) { n /= 1024; i++ }
  return `${n.toFixed(i ? 1 : 0)} ${units[i]}`
}
</script>

<style scoped src="./objList.css"></style>
<style scoped>
.file { cursor: default; }
.facts { display: flex; flex-direction: column; gap: var(--oc-space-xs); }
.fact { display: flex; justify-content: space-between; gap: var(--oc-space-sm); }
</style>
