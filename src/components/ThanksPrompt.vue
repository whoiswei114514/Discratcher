<template>
  <!-- Once, when a calibration shared from here is first found in the library: a present for it. -->
  <UiDialog v-if="login" :title="t('thanks.promptTitle', { name: login })" @close="later">
    <p>{{ t('thanks.promptBody') }}</p>
    <template #actions>
      <UiButton variant="ghost" @click="later">{{ t('thanks.later') }}</UiButton>
      <UiButton variant="solid" :icon="mdiFlowerOutline" @click="make">{{ t('thanks.make') }}</UiButton>
    </template>
  </UiDialog>
</template>

<script setup lang="ts">
import { mdiFlowerOutline } from '@mdi/js'
import { computed, ref, watch } from 'vue'
import { loadIndex } from '../api'
import { contributorHere } from '../catalog'
import { t } from '../i18n'
import { useStudio } from '../stores/studio'
import UiButton from './UiButton.vue'
import UiDialog from './UiDialog.vue'

const s = useStudio()
/** Who to thank, while the prompt is up. */
const login = ref('')
const seenKey = (name: string) => `discratcher.thanks.${name}`

function seen(name: string) {
  try {
    return localStorage.getItem(seenKey(name)) === '1'
  } catch {
    // Storage unavailable: better asked again than never.
    return false
  }
}
function remember() {
  try {
    localStorage.setItem(seenKey(login.value), '1')
  } catch {
    // Storage unavailable: the prompt may come back next time.
  }
}

/** A new calibration here may be one the library already has: look whenever the list changes. */
watch(
  () => s.presets.map((p) => p.id).join(),
  async () => {
    if (login.value || !s.presets.length) return
    try {
      const name = contributorHere(s.presets, await loadIndex())
      if (name && !seen(name)) login.value = name
    } catch {
      // The library cannot be reached: nothing to say yet.
    }
  },
  { immediate: true },
)

/** Up, so that no other prompt opens over it. */
defineExpose({ up: computed(() => !!login.value) })

function later() {
  remember()
  login.value = ''
}

function make() {
  remember()
  login.value = ''
  s.view = 'holo'
  s.thanksOpen = true
}
</script>
