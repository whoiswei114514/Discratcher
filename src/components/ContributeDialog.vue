<template>
  <UiDialog :title="t('share.title')" @close="$emit('close')">
    <DiscLabelFields v-model:code="code" v-model:brand="brand" v-model:color="color" />
    <div v-if="isMid" class="notice warn small">{{ t('share.notMid') }}</div>
    <label class="pledge small">
      <input v-model="pledged" type="checkbox" />
      <span>{{ t('share.pledge') }}</span>
    </label>
    <template #actions>
      <UiButton variant="ghost" @click="$emit('close')">{{ t('share.later') }}</UiButton>
      <UiButton variant="solid" external :disabled="!isValidDiscCode(code.trim()) || isMid || !pledged" @click="contribute">{{ t('share.submit') }}</UiButton>
    </template>
  </UiDialog>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue'
import { call, isMock, openInBrowser } from '../api'
import { contributionUrl, issueOf, isValidDiscCode, sanitizeDiscCode } from '../catalog'
import { t } from '../i18n'
import { notifyError, notifySuccess } from '../notices'
import { useStudio } from '../stores/studio'
import type { DiscGeometryPreset } from '../types'
import DiscLabelFields from './DiscLabelFields.vue'
import UiButton from './UiButton.vue'
import UiDialog from './UiDialog.vue'

const BRAND_KEY = 'discratcher.brand'

const props = defineProps<{ preset: DiscGeometryPreset }>()
const emit = defineEmits<{ close: [] }>()
const s = useStudio()

const code = ref(sanitizeDiscCode(props.preset.stamperCode))
const brand = ref(props.preset.brand || readBrand())
const color = ref(props.preset.color ?? '')
const pledged = ref(false)
// The drive's media ID is shared by many stampers, so it cannot name one in the library.
const isMid = computed(() => !!props.preset.mediaId && code.value.trim().toUpperCase() === props.preset.mediaId.trim().toUpperCase())

function readBrand() {
  try {
    return localStorage.getItem(BRAND_KEY) ?? ''
  } catch {
    return ''
  }
}

async function contribute() {
  const shared = { ...props.preset, brand: brand.value.trim(), stamperCode: code.value.trim(), color: color.value }
  try {
    localStorage.setItem(BRAND_KEY, shared.brand)
  } catch {
    // Only a convenience for next time.
  }
  try {
    // What was typed in for the library is this calibration's own from now on.
    if (issueOf(props.preset.id) == null) {
      await call('save_preset', { preset: shared })
      await s.refreshPresets()
    }
    await openInBrowser(contributionUrl(shared))
    if (isMock) notifySuccess(t('share.mockDone'))
    emit('close')
  } catch (e) {
    notifyError(String(e))
  }
}
</script>

<style scoped>
.pledge { display: flex; align-items: flex-start; gap: var(--oc-space-sm); cursor: pointer; line-height: 1.5; }
.pledge input { flex: none; width: 14px; height: 14px; margin: 3px 0 0; accent-color: var(--oc-bg-accent); cursor: pointer; }
</style>
