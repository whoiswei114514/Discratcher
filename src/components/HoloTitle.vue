<template>
  <div class="design-title">
    <h1>{{ t('holo.title') }}</h1>
    <div class="line small muted">
      <input v-if="editing === 'name'" ref="field" v-model="draft" class="text-input typed" :aria-label="t('holo.renameDesign')" autocomplete="off" spellcheck="false" @keydown.enter.prevent="commit" @keydown.escape.prevent="cancel" @blur="leave" />
      <template v-else>
        <span class="ellipsis" :data-tooltip="folder ?? undefined">{{ name }}</span>
        <span v-if="dirty" class="unsaved">{{ t('carve.unsaved') }}</span>
        <UiButton icon-only variant="ghost" :icon="mdiPencilOutline" :aria-label="t('holo.renameDesign')" @click="start('name')" />
      </template>
    </div>
    <div v-if="editing === 'name' && error" class="small error">{{ error }}</div>
    <div class="line small muted">
      <input v-if="editing === 'description'" ref="field" v-model="draft" class="text-input typed" maxlength="200" :aria-label="t('holo.editDescription')" :placeholder="t('holo.addDescription')" autocomplete="off" @keydown.enter.prevent="commit" @keydown.escape.prevent="cancel" @blur="leave" />
      <template v-else>
        <span class="ellipsis" :class="{ placeholder: !scene.description }" :data-tooltip="scene.description" data-tooltip-overflow>{{ scene.description || t('holo.addDescription') }}</span>
        <UiButton icon-only variant="ghost" :icon="mdiPencilOutline" :aria-label="t('holo.editDescription')" @click="start('description')" />
      </template>
    </div>
    <div class="row small size">
      <span class="grow muted">{{ t('holo.discSize') }}</span>
      <UiSegmented :model-value="String(sceneDiscSize(scene))" :options="SIZES" :aria-label="t('holo.discSize')" @update:model-value="$emit('size', $event === '8' ? 8 : 12)" />
    </div>
  </div>
</template>

<script setup lang="ts">
// The design itself: its name and a line about it, both changed in place, and the disc it is for.
import { mdiPencilOutline } from '@mdi/js'
import { nextTick, ref } from 'vue'
import type { DiscSizeCm } from '../holo/constants'
import { designNameError } from '../holo/designFolder'
import { sceneDiscSize, type HoloScene } from '../holo/scene'
import { t } from '../i18n'
import { notifyError } from '../notices'
import UiButton from './UiButton.vue'
import UiSegmented from './UiSegmented.vue'

const props = defineProps<{
  name: string
  /** Where it is saved, once it is. */
  folder: string | null
  dirty: boolean
  scene: HoloScene
}>()
const emit = defineEmits<{ name: [name: string]; describe: [text: string]; size: [cm: DiscSizeCm] }>()

const SIZES = [
  { value: '12', label: '12 cm' },
  { value: '8', label: '8 cm' },
]
const editing = ref<'name' | 'description' | null>(null)
const draft = ref('')
const error = ref('')
const field = ref<HTMLInputElement | null>(null)

function start(what: 'name' | 'description') {
  editing.value = what
  draft.value = what === 'name' ? props.name : (props.scene.description ?? '')
  error.value = ''
  void nextTick(() => {
    field.value?.focus()
    field.value?.select()
  })
}
function cancel() {
  editing.value = null
  error.value = ''
}
/** Enter: a name that cannot be used stays open with the reason; anything else is kept. */
function commit() {
  const what = editing.value
  const text = draft.value.trim()
  if (what === 'name') error.value = designNameError(text)
  if (!what || error.value) return
  cancel()
  if (what === 'description') emit('describe', text)
  else if (text !== props.name) emit('name', text)
}
/** Leaving the field keeps what is good and drops what is not, saying why. */
function leave() {
  commit()
  if (!error.value) return
  notifyError(error.value)
  cancel()
}
/** For when another design takes this one's place. */
defineExpose({ cancel })
</script>

<style scoped>
.design-title { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
.line { display: flex; align-items: center; gap: var(--oc-space-sm); min-width: 0; }
.unsaved { flex: none; color: var(--oc-fg-warning); }
/* The pencils stay quiet until their line is pointed at, or reached with the keyboard. */
.line .btn { opacity: 0; transition: opacity var(--oc-duration-quick) var(--oc-ease); }
.line:hover .btn, .line:focus-within .btn { opacity: 1; }
.placeholder { color: var(--oc-fg-subtle); }
.typed { flex: 1; }
.error { color: var(--oc-fg-danger); }
.size { margin-top: var(--oc-space-xs); }
</style>
