<template>
  <UiSelect v-if="s.severalDrives && s.drives.length" :model-value="s.driveKey" :label="t('drive.label')" :options="options" :disabled="!!s.job" @update:model-value="s.chooseDrive" />
  <div v-if="!bare" class="small muted">{{ status }}<span v-if="mid" class="mono mid" :data-tooltip="t('drive.midTip')">&nbsp; {{ mid }}</span></div>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import { t } from '../i18n'
import { useStudio } from '../stores/studio'
import type { OpticalDriveInfo } from '../types'
import UiSelect from './UiSelect.vue'

/** `bare` leaves the disc's state to the page, which has more to say about it. */
defineProps<{ bare?: boolean }>()
const s = useStudio()
// Strip Windows' \\.\ device prefix so two drives of the same model stay short and distinct.
const shortId = (id: string) => id.replace(/^\\\\\.\\/, '')
// The model name only matters when it has to tell two drives apart.
const modelOf = (d: OpticalDriveInfo) => `${d.vendor} ${d.product}`.trim()
const options = computed(() =>
  s.drives.map((d, i) => {
    const model = modelOf(d)
    const id = shortId(d.id)
    const media = d.mediaPresent && d.mediaType && d.mediaType !== 'None' ? d.mediaType : t('drive.empty')
    // Two of one model, neither with a disc, have nothing but their order to go by.
    const twin = !id && s.drives.some((x) => x !== d && modelOf(x) === model) ? ` #${i + 1}` : ''
    const base = model ? (id && id !== model ? `${model} (${id})` : `${model}${twin}`) : id
    return { value: s.keyOf(d), label: `${base} · ${media}` }
  }),
)
// The disc names itself; the drive only says what it can see of it.
const mid = computed(() => s.drive?.mediaId ?? '')
const status = computed(() => {
  const d = s.drive
  if (!d) return t(s.driveStuck ? 'drive.stuck' : s.driveBusy ? 'drive.busy' : 'drive.none')
  if (d.probing) return t('drive.probing')
  switch (d.disc) {
    case 'none': return t('drive.noDisc')
    case 'unsupported': return t('drive.unsupported', { type: d.mediaType })
    case 'blank': return t('drive.blank')
    case 'erasable': return t('drive.rewritable')
    default: return t('drive.written')
  }
})
</script>

<style scoped>
.mid { margin-left: 0.3em; }
</style>
