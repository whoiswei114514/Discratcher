<template>
  <UiDialog v-if="!overwrite" :title="asNew ? t('holo.saveDesignAs') : t('holo.saveDesign')" @close="close">
    <label class="field">
      <span class="small muted">{{ t('holo.designName') }}</span>
      <input ref="nameInput" v-model="name" class="text-input" autocomplete="off" @keydown.enter.prevent="submit" @keydown.escape="close" />
      <span v-if="nameError" class="small field-error">{{ nameError }}</span>
    </label>
    <div class="field">
      <span class="small muted">{{ t('holo.designLocation') }}</span>
      <div class="location-row">
        <span class="grow small muted ellipsis" :data-tooltip="location || undefined">{{ location }}</span>
        <UiButton variant="ghost" :disabled="busy" @click="chooseLocation">{{ t('holo.chooseLocation') }}</UiButton>
      </div>
    </div>
    <div v-if="target" class="small muted ellipsis" :data-tooltip="target" data-tooltip-overflow>
      {{ t('holo.willCreate', { path: target }) }}
    </div>
    <div v-if="error" class="notice danger">
      <UiIcon :path="mdiAlertOctagonOutline" />
      <div class="grow">{{ error }}</div>
    </div>
    <template #actions>
      <UiButton variant="ghost" :disabled="busy" @click="close">{{ t('common.cancel') }}</UiButton>
      <UiButton variant="solid" :disabled="!canSubmit" @click="submit">{{ t('holo.save') }}</UiButton>
    </template>
  </UiDialog>
  <UiDialog v-else :title="t('holo.overwriteTitle')" @close="overwrite = false">
    <p>{{ t('holo.overwriteBody', { name: trimmedName }) }}</p>
    <template #actions>
      <UiButton variant="ghost" :disabled="busy" @click="overwrite = false">{{ t('common.cancel') }}</UiButton>
      <UiButton variant="danger" :disabled="busy" @click="confirmOverwrite">{{ t('holo.overwrite') }}</UiButton>
    </template>
  </UiDialog>
</template>

<script setup lang="ts">
// Asks for the name and folder a design is saved under, and before one already there is replaced.
import { mdiAlertOctagonOutline } from '@mdi/js'
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import { call, pickFolder } from '../api'
import { designNameError, joinFolderPath, type DesignFolderState } from '../holo/designFolder'
import { t } from '../i18n'
import UiButton from './UiButton.vue'
import UiDialog from './UiDialog.vue'
import UiIcon from './UiIcon.vue'

const props = defineProps<{
  asNew: boolean
  /** The name and the folder to put it in that are offered at first. */
  initialName: string
  initialLocation: string
  /** Saves the design in `dir`; false when that failed, which it has said itself. */
  save: (dir: string, location: string) => Promise<boolean>
}>()
const emit = defineEmits<{
  /** Saved, or given up. */
  close: []
}>()

const name = ref(props.initialName)
const location = ref(props.initialLocation)
const error = ref('')
const busy = ref(false)
/** The folder holds a design already: asking whether to replace it. */
const overwrite = ref(false)
const nameInput = ref<HTMLInputElement | null>(null)

const trimmedName = computed(() => name.value.trim())
const nameError = computed(() => designNameError(trimmedName.value))
const target = computed(() => (location.value.trim() && trimmedName.value ? joinFolderPath(location.value, trimmedName.value) : ''))
const canSubmit = computed(() => !busy.value && !nameError.value && !!location.value.trim())
watch([name, location], () => (error.value = ''))

onMounted(() => void nextTick(() => {
  nameInput.value?.focus()
  nameInput.value?.select()
}))

function close() {
  if (!busy.value) emit('close')
}
async function chooseLocation() {
  const picked = await pickFolder(location.value || undefined)
  if (picked) location.value = picked
}

async function saveHere() {
  if (await props.save(target.value, location.value.trim())) emit('close')
}
async function submit() {
  if (!canSubmit.value) return
  busy.value = true
  error.value = ''
  try {
    const state = await call<DesignFolderState>('design_folder_state', { dir: target.value })
    if (state === 'other') error.value = t('holo.folderOccupied')
    else if (state === 'design') overwrite.value = true
    else await saveHere()
  } catch (e) {
    error.value = String(e)
  } finally {
    busy.value = false
  }
}
async function confirmOverwrite() {
  if (busy.value) return
  busy.value = true
  try {
    await saveHere()
    overwrite.value = false
  } finally {
    busy.value = false
  }
}
</script>

<style scoped>
.field-error { color: var(--oc-fg-danger); }
.location-row { display: flex; align-items: center; gap: var(--oc-space-sm); min-width: 0; }
.location-row > :not(.grow) { flex: none; }
</style>
