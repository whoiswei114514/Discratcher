<template>
  <div class="row">
    <UiSelect class="grow" :model-value="light.preset.value" :label="t('holo.lampPosition')" :options="presets" @update:model-value="light.setPreset" />
    <UiButton v-if="light.preset.value === 'custom'" icon-only variant="ghost" :icon="mdiContentSaveOutline" :aria-label="t('holo.saveLamp')" @click="startNaming" />
    <UiButton v-else-if="light.preset.value.startsWith('user:')" icon-only variant="ghost" :icon="mdiTrashCanOutline" :aria-label="t('holo.deleteLamp')" @click="light.forget" />
  </div>
  <UiSlider :model-value="light.lampAt.value.azimuthDeg" :label="t('holo.azimuth')" :min="0" :max="359" :step="1" :format="(v) => `${Math.round(v)}°`" @pointerdown="$emit('edit')" @update:model-value="light.setLamp({ azimuthDeg: $event })" />
  <UiSlider :model-value="light.lampAt.value.radiusMm" :label="t('holo.lampRadius')" :min="0" :max="LAMP_REACH_MM" :step="5" :format="cm" @pointerdown="$emit('edit')" @update:model-value="light.setLamp({ radiusMm: $event })" />
  <UiSlider :model-value="light.light.value.lampMm[2]" :label="t('holo.lampUp')" :min="LAMP_MIN_UP_MM" :max="LAMP_MAX_UP_MM" :step="5" :format="cm" @pointerdown="$emit('edit')" @update:model-value="light.setLamp({ upMm: $event })" />
  <UiSlider :model-value="light.light.value.distanceMm" :label="t('holo.distance')" :min="150" :max="600" :step="10" :format="cm" @pointerdown="$emit('edit')" @update:model-value="light.setDistance" />
  <PluginUiPanels
    v-if="pluginTarget && s.uiPanels.length"
    :panels="s.uiPanels"
    :slot="pluginSlot ?? 'sceneLighting'"
    :target="pluginTarget"
    @step="$emit('step')"
    @edit="$emit('edit')"
    @patch="$emit('patch', $event)"
  />
  <!-- On the page itself, clear of the section's fold. -->
  <Teleport to="body">
    <UiDialog v-if="naming" :title="t('holo.saveLamp')" @close="naming = false">
      <label class="field">
        <span class="small muted">{{ t('holo.lampName') }}</span>
        <input ref="nameField" v-model="name" class="text-input" maxlength="40" autocomplete="off" @keydown.enter.prevent="save" @keydown.escape="naming = false" />
      </label>
      <template #actions>
        <UiButton variant="ghost" @click="naming = false">{{ t('common.cancel') }}</UiButton>
        <UiButton variant="solid" :disabled="!name.trim()" @click="save">{{ t('common.save') }}</UiButton>
      </template>
    </UiDialog>
  </Teleport>
</template>

<script setup lang="ts">
// One light: where the lamp is and where you look from.
import { mdiContentSaveOutline, mdiTrashCanOutline } from '@mdi/js'
import { computed, nextTick, ref } from 'vue'
import { LAMP_MAX_UP_MM, LAMP_MIN_UP_MM, LAMP_REACH_MM } from '../holo/constants'
import { namedLamps } from '../holo/lampMatch'
import type { LightControls } from '../holo/sceneLight'
import { t } from '../i18n'
import { useStudio } from '../stores/studio'
import PluginUiPanels from './PluginUiPanels.vue'
import UiButton from './UiButton.vue'
import UiDialog from './UiDialog.vue'
import UiSelect, { type UiSelectOption } from './UiSelect.vue'
import UiSlider from './UiSlider.vue'

const props = defineProps<{ light: LightControls; pluginTarget?: Record<string, unknown>; pluginSlot?: string }>()
defineEmits<{ step: []; edit: []; patch: [patch: Record<string, unknown>] }>()

const s = useStudio()

const presets = computed<UiSelectOption[]>(() => [
  ...namedLamps().map((l) => ({ value: l.id, label: l.builtIn ? t(l.name) : l.name })),
  ...(props.light.preset.value === 'custom' ? [{ value: 'custom', label: t('holo.lampCustom') }] : []),
])
const cm = (x: number) => t('holo.cm', { n: Math.round(Math.abs(x) / 5) / 2 })

const naming = ref(false)
const name = ref('')
const nameField = ref<HTMLInputElement | null>(null)
function startNaming() {
  name.value = ''
  naming.value = true
  void nextTick(() => nameField.value?.focus())
}
function save() {
  const text = name.value.trim()
  if (!text) return
  props.light.save(text)
  naming.value = false
}
</script>

<style scoped>
.row > :not(.grow) { flex: none; }
</style>
