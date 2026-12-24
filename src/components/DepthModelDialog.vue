<template>
  <UiDialog :title="t('depth.needTitle')" @close="$emit('close')">
    <p>{{ t('depth.needBody', { n: DEPTH_MODEL_MB }) }}</p>
    <template #actions>
      <UiButton variant="ghost" @click="$emit('close')">{{ t('common.cancel') }}</UiButton>
      <UiButton variant="soft" :icon="mdiFolderOpenOutline" @click="fromFile">{{ t('depth.fromFile') }}</UiButton>
      <UiButton variant="solid" :icon="mdiDownload" @click="$emit('install', null)">{{ t('depth.download') }}</UiButton>
    </template>
  </UiDialog>
</template>

<script setup lang="ts">
import { mdiDownload, mdiFolderOpenOutline } from '@mdi/js'
import { pickDepthModel } from '../api'
import { DEPTH_MODEL_MB } from '../depthModel'
import { t } from '../i18n'
import UiButton from './UiButton.vue'
import UiDialog from './UiDialog.vue'

const emit = defineEmits<{ close: []; /** From a file the user has, or by download. */ install: [from: string | null] }>()
async function fromFile() {
  const file = await pickDepthModel()
  if (file) emit('install', file)
}
</script>
