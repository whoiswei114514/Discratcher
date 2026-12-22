<template>
  <div class="field">
    <div class="field-head">
      <span class="small muted">{{ t('share.code') }}</span>
      <UiHelp :label="t('share.codeHelp')" />
    </div>
    <UiAutocomplete v-model="code" :suggestions="codes" :label="t('share.code')" :placeholder="t('share.codeHint')" :sanitize="sanitizeDiscCode" @pick="brandFor" @submit="emit('submit')" />
  </div>
  <div class="field">
    <div class="field-head">
      <span class="small muted">{{ t('share.brand') }}</span>
      <UiHelp :label="t('share.brandHelp')" />
    </div>
    <UiAutocomplete v-model="brand" :suggestions="brands" :label="t('share.brand')" :placeholder="t('share.brandHint')" @submit="emit('submit')" />
  </div>
  <DiscColorField v-model="color" />
</template>

<script setup lang="ts">
import { computed, onMounted, shallowRef } from 'vue'
import { cachedIndex, fetchIndex, isValidDiscCode, sanitizeDiscCode, type CatalogEntry } from '../catalog'
import { t } from '../i18n'
import { useStudio } from '../stores/studio'
import DiscColorField from './DiscColorField.vue'
import UiAutocomplete from './UiAutocomplete.vue'
import UiHelp from './UiHelp.vue'

/** What a calibration is called and looks like: the same fields when editing it and when sharing it. */
const code = defineModel<string>('code', { required: true })
const brand = defineModel<string>('brand', { required: true })
const color = defineModel<string>('color', { required: true })
const emit = defineEmits<{ submit: [] }>()
const s = useStudio()

// Suggestions come from the library already loaded; a fresh fetch is tried only when none is held, and typing works without it.
const library = shallowRef<CatalogEntry[]>(cachedIndex())
onMounted(() => {
  if (!library.value.length) fetchIndex().then((v) => (library.value = v)).catch(() => {})
})

/** Each distinct value once, the most used first, from the library and the calibrations here. */
function ranked(values: string[]) {
  const count = new Map<string, number>()
  for (const v of values.map((v) => v.trim()).filter(Boolean)) count.set(v, (count.get(v) ?? 0) + 1)
  return [...count.keys()].sort((a, b) => count.get(b)! - count.get(a)! || a.localeCompare(b))
}
const codes = computed(() => ranked([...library.value.map((e) => e.stamperCode), ...s.presets.map((p) => p.stamperCode)]).filter(isValidDiscCode))
const brands = computed(() => ranked([...library.value.map((e) => e.brand), ...s.presets.map((p) => p.brand ?? '')]))

/** Picking a code others have shared fills in the brand they gave it, unless one is typed already. */
function brandFor(picked: string) {
  if (brand.value.trim()) return
  const known = ranked(library.value.filter((e) => e.stamperCode === picked).map((e) => e.brand))
  if (known.length) brand.value = known[0]
}
</script>

<style scoped>
.field { display: flex; flex-direction: column; gap: var(--oc-space-2xs); }
.field-head { display: flex; align-items: center; gap: var(--oc-space-2xs); }
</style>
