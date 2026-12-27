<template>
  <div class="burn">
    <!-- Why it cannot be burned, right where the button is that will not press. -->
    <div v-if="reason" class="notice warn">
      <UiIcon :path="mdiAlertOutline" />
      <div class="grow">{{ reason }}</div>
    </div>
    <div class="actions" data-tutorial="holo.burn">
      <UiButton variant="solid" size="lg" :icon="mdiFire" :disabled="!ready" @click="$emit('burn')">{{ t('holo.burn') }}</UiButton>
      <UiButton variant="ghost" size="lg" :disabled="!ready" @click="$emit('export')">{{ t('carve.export') }}</UiButton>
    </div>
  </div>
</template>

<script setup lang="ts">
// What the design is for, at the foot of the panel, in reach whatever is scrolled or open above.
import { mdiAlertOutline, mdiFire } from '@mdi/js'
import { t } from '../i18n'
import UiButton from './UiButton.vue'
import UiIcon from './UiIcon.vue'

defineProps<{ ready: boolean; reason: string }>()
defineEmits<{ burn: []; export: [] }>()
</script>

<style scoped>
.burn { flex: none; display: flex; flex-direction: column; gap: var(--oc-space-md); }
.actions { display: flex; gap: var(--oc-space-sm); }
</style>
