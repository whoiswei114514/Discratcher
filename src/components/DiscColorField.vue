<template>
  <!-- The recordable side's colour, optional: unset until picked, and it can be unset again. -->
  <div class="disc-color">
    <span class="title-row">
      <span class="small muted">{{ t('share.color') }}</span>
      <UiHelp :label="t('share.colorHelp')" />
    </span>
    <span v-if="!modelValue" class="small muted">{{ t('share.colorNone') }}</span>
    <UiButton v-else variant="ghost" @click="$emit('update:modelValue', '')">{{ t('share.colorClear') }}</UiButton>
    <UiColorPicker
      :model-value="modelValue || UNSET_START"
      :label="t('share.color')"
      class="swatch disc-thumb"
      :style="{ '--dye': modelValue || 'transparent' }"
      @update:model-value="(v) => $emit('update:modelValue', v.toLowerCase())"
    />
  </div>
</template>

<script setup lang="ts">
import { t } from '../i18n'
import UiButton from './UiButton.vue'
import UiColorPicker from './UiColorPicker.vue'
import UiHelp from './UiHelp.vue'

defineProps<{ modelValue: string }>()
defineEmits<{ 'update:modelValue': [string] }>()

/** Where the picker opens before a colour is given: a recordable disc's usual violet grey. */
const UNSET_START = '#8a87a8'
</script>

<style scoped>
.disc-color { display: flex; align-items: center; gap: var(--oc-space-sm); }
.title-row { flex: 1; min-width: 0; display: flex; align-items: center; gap: var(--oc-space-2xs); }
/* The picker's own button, drawn as the disc; the selector outweighs that button's reset. */
.disc-color .swatch { flex: none; width: var(--oc-size-md); height: var(--oc-size-md); border-radius: 50%; }
</style>
