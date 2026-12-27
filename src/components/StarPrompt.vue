<template>
  <UiDialog v-if="starAsk" :title="t('star.title', { n: starAsk })" @close="answerStar(false)">
    <p>{{ t('star.body') }}</p>
    <template #actions>
      <UiButton variant="ghost" @click="answerStar(false)">{{ t('star.later') }}</UiButton>
      <UiButton variant="solid" :icon="mdiStarOutline" external @click="go">{{ t('star.go') }}</UiButton>
    </template>
  </UiDialog>
</template>

<script setup lang="ts">
import { mdiStarOutline } from '@mdi/js'
import { openInBrowser } from '../api'
import { t } from '../i18n'
import { notifyError } from '../notices'
import { answerStar, starAsk } from '../starPrompt'
import UiButton from './UiButton.vue'
import UiDialog from './UiDialog.vue'

const REPOSITORY = 'https://github.com/POPCORNBOOM/Discratcher'

async function go() {
  try {
    await openInBrowser(REPOSITORY)
    answerStar(true)
  } catch (e) {
    // No page was opened, so it may be asked again.
    answerStar(false)
    notifyError(String(e))
  }
}
</script>
