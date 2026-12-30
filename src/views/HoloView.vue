<template>
  <div
    class="page holo"
    @dragover.prevent="onDragOver"
    @dragleave="onDragLeave"
    @drop.prevent="onDrop"
  >
    <Transition name="page"><HoloStart v-if="home" :inert="opening" @create="wizardOpen = true" @browse="openDesign" @open="openDesignAt" /></Transition>
    <Transition name="fade">
    <aside v-show="!home" class="side" :inert="opening">
      <div class="flow fields">
        <HoloTitle ref="title" :name="designName" :folder="designDir" :dirty="dirty" :scene="scene" @name="renameDesign" @describe="setDescription" @size="setDiscSize" />

        <div v-if="missingFiles.length" class="notice warn">
          <UiIcon :path="mdiAlertOutline" />
          <div class="grow">{{ t('holo.missingFiles', { files: missingFiles.join(', ') }) }}</div>
          <UiButton icon-only variant="ghost" :icon="mdiClose" :aria-label="t('common.cancel')" @click="missingFiles = []" />
        </div>

        <div v-if="loadError" class="notice danger">
          <UiIcon :path="mdiAlertOctagonOutline" />
          <div class="grow">{{ loadError }}</div>
          <UiButton icon-only variant="ghost" :icon="mdiClose" :aria-label="t('common.cancel')" @click="loadError = ''" />
        </div>

        <UiAccordion v-model="openGroup">
          <!-- Where on the disc this position is, how it is solved, its crops and what it shows. -->
          <UiSection name="positions" :icon="mdiCrosshairsGps" :title="t('holo.positions')">
            <HoloPositions :positions="scene.positions" :shown="position" :picked="selected.groups" :max="MAX_POSITIONS" :history="dragHistory" @pick="(id, e) => pick({ kind: 'group', id }, e)" @add="addPosition" @duplicate="duplicatePosition" @remove="removePosition" @spin="setPositionSpin" @turn="setPhi" @edit="beginControlEdit" @place="placePositions" />

            <UiAccordion v-model="positionPart">
              <HoloCrops :crops="position.crops" :picked="selected.cropId" :thumbnails="smallPictures" :history="dragHistory" @pick="selectCrop" @add="addCropKind" @toggle="toggleCropVisibility" @duplicate="duplicateCrop" @delete="removeCrop" @place="placeCrops" />

              <HoloContents v-model:expanded="expandedId" :group="position" :picked="selected.items" :frame="selectedFrame" :thumbnails="smallPictures" :loading="loadingMesh" :history="dragHistory" @pick="(id, e) => pick({ kind: 'item', id }, e)" @frame="pickFrame" @add="ADD[$event]()" @add-frames="addFrames" @remove-frame="removeFrame" @toggle="toggleVisibility" @duplicate="duplicateItems" @delete="deleteItems" @place="placeItems" />

              <!-- This group's own lamp, in place of the global one. -->
              <UiSection name="light" :icon="mdiSpotlightBeam" :title="t('holo.lightSource')">
                <UiSegmented :model-value="light.own.value ? 'own' : 'global'" :options="lightScopes" :aria-label="t('holo.lightSource')" @update:model-value="light.setOwn($event === 'own')" />
              </UiSection>
            </UiAccordion>
          </UiSection>

          <HoloDataSettings :scene="scene" :ring="ring" @edit="beginControlEdit" />

          <!-- The lamp and where you look from, for every position without its own. -->
          <UiSection name="lighting" :icon="mdiLightbulbOutline" :title="t('holo.lighting')">
            <p v-if="followingLight < scene.positions.length" class="small muted">{{ t('holo.lightFollowing', { n: followingLight, of: scene.positions.length }) }}</p>
            <HoloLightSettings :light="light.global" :plugin-target="lightingTarget" @step="pushHistory" @edit="beginControlEdit" @patch="patchSceneLighting" />
            <UiSwitch v-model="showEye">{{ t('holo.showEye') }}</UiSwitch>
          </UiSection>
        </UiAccordion>
      </div>

      <HoloBurn :ready="canBurn" :reason="burnReason" @burn="burnDesign" @export="exportDesignIso" />
    </aside>
    </Transition>

    <!-- Centre stage: Edit | Preview -->
    <Transition name="fade">
    <div v-show="!home" class="stage" :inert="opening" :style="{ '--bar': `${barHeight}px` }">
      <HoloStageBar v-model:tab="tab" v-model:mode="gizmoMode" v-model:snap="snap" v-model:isolate="isolate" class="over" :shown="shownTab" :can-undo="!!undoStack.length" :can-redo="!!redoStack.length" :can-render="hasPreviewSource" :can-focus="!!handleId" :has-selection="hasSelection" :readout="previewReadout" @do="STAGE_ACTIONS[$event]()" @height="barHeight = $event">
        <template v-if="isDev">
          <UiButton icon-only variant="ghost" :icon="mdiImageOutline" aria-label="Thumbnail (dev)" @click="devThumb" />
        </template>
      </HoloStageBar>

      <!-- The settings of what is picked, or of the group's own light, beside the disc in edit and preview alike. -->
      <Transition name="fade">
      <HoloSettingsPanel v-if="panelName !== null" :name="panelName" :resets="!ownLightOpen && (!!selectedCrop || !!selectedModel)" @reset="selectedCrop ? cropSettings?.reset() : resetModel()" @close="closePanel">
        <HoloLightSettings v-if="ownLightOpen" :light="light.group" plugin-slot="groupLighting" :plugin-target="groupLightingTarget" @step="pushHistory" @edit="beginControlEdit" @patch="patchGroupLighting" />
        <HoloCropSettings v-else-if="selectedCrop" ref="cropSettings" :crop="selectedCrop" @step="pushHistory" @edit="beginControlEdit" @changed="syncPickedCrops" @replace="replaceSelectedMaskImage" />
        <HoloModelSettings v-else-if="selectedModel" v-model:exact="modelExact" v-model:matrix-open="matrixOpen" :models="pickedModels" :neutral="neutralNow" @step="pushHistory" @edit="beginControlEdit" @neutral="setNeutral" />
        <HoloTextSettings v-else-if="selectedImage?.text" :image="selectedImage" :text="selectedImage.text" :outer-mm="radii.outer" :mid-mm="midMm" @step="pushHistory" @edit="beginControlEdit" @draw="changeText" @colour="setPicturesColour" @exposure="setPicturesExposure" />
        <HoloPictureSettings
          v-else-if="selectedImage && editLayer"
          :images="pickedPictures"
          :layer="editLayer"
          :frame="selectedFrame"
          :spin="!!position.spin"
          :dark="!!pictures[editLayer.path]?.suggestInvert"
          :relief="reliefOf(selectedImage)"
          :relief-busy="reliefBusy"
          @step="pushHistory"
          @edit="beginControlEdit"
          @patch="patchSelectedPictures"
          @colour="setPicturesColour"
          @exposure="setPicturesExposure"
          @invert="invertPicture"
          @reset="resetPicture"
          @depth="giveDepth(selectedImage.id)"
          @relief="changeRelief(selectedImage.id, $event)"
        >
          <UiAdvanced v-if="selectedImage.colour && media === 'dvd'" :label="t('holo.deadZoneCarriers')">
            <UiSwitch :model-value="!!scene.deadZoneCarriers" @update:model-value="setDeadZoneCarriers">{{ t('holo.deadZoneCarriersOn') }}</UiSwitch>
            <p class="small muted">{{ t('holo.deadZoneCarriersHint') }}</p>
          </UiAdvanced>
        </HoloPictureSettings>
      </HoloSettingsPanel>
      </Transition>

      <!-- Edit viewport -->
      <Transition name="stage">
      <div v-show="shownTab === 'edit'" class="stage-body" data-tutorial="holo.viewport">
        <HoloViewport3D
          v-show="!showingViewportEditor"
          ref="viewportRef"
          :objects="drawnModels"
          :positions="scene.positions"
          :position-id="position.id"
          :meshes="meshCache"
          :selected-id="rendering ? null : handleId"
          :group-ids="selected.items"
          :mode="gizmoMode"
          :snap="snap"
          :inner-radius-mm="radii.inner"
          :data-outer-mm="ring.dataSummary.value?.outerMm"
          :outer-radius-mm="radii.outer"
          :lamp-mm="editedLight.light.value.lampMm"
          :show-light="lightOpen || selected.lamp"
          :show-eye="showEye"
          :distance-mm="editedLight.light.value.distanceMm"
          :eye-offset-mm="sceneEyeOffset"
          :images="drawnPictures"
          :thumbnails="thumbnails"
          :selected-image-id="rendering ? null : selectedImage?.id ?? null"
          :selected-crop-id="rendering ? null : selected.cropId"
          :isolate="isolate && !rendering"
          :zones="zones"
          :zones-spin="selectedImageZonesSpin"
          :colour-reach="colourReach"
          @pick="pickOnDisc"
          @image-transform="onImageTransform"
          @crop-transform="onCropTransform"
          @position="pick({ kind: 'group', id: $event })"
          @transform-start="pushHistory"
          @transform-change="onTransformChange"
        />
        <PluginViewportEditor
          v-if="showingViewportEditor && selectedImage && activeViewportEditor"
          :spec="activeViewportEditor"
          :image="selectedImage"
          :position="position"
          :selected-frame="selectedFrame"
          :thumbnails="thumbnails"
          :inner-radius-mm="radii.inner"
          :data-outer-mm="ring.dataSummary.value?.outerMm"
          :outer-radius-mm="radii.outer"
          :lamp-mm="editedLight.light.value.lampMm"
          :panel-open="panelName !== null"
          @step="pushHistory"
          @select-frame="onViewportSelectFrame"
          @patch="patchSelectedPictures"
          @bypass="viewportEditorBypassed = true"
        />
        <div v-if="!showingViewportEditor && activeViewportEditor && viewportEditorBypassed" class="viewport-return">
          <UiButton variant="solid" @click="viewportEditorBypassed = false">
            {{ locale.toLowerCase().startsWith('zh') ? `返回${activeViewportEditor.titleZh || activeViewportEditor.title || '展开视图'}` : `Back to ${activeViewportEditor.title || activeViewportEditor.titleZh || 'unfolded view'}` }}
          </UiButton>
        </div>
        <div v-if="dropHover" class="drop-scrim">
          <UiIcon :path="mdiFilePlusOutline" :size="28" />
          <span>{{ t('holo.dropHint') }}</span>
        </div>
        <div v-if="!hasItems && !loadingMesh && !opening && !dropHover" class="hint">{{ t('holo.dropHint') }}</div>
        <div v-if="!showingViewportEditor" class="float left small muted gestures edit-gestures">
          <span v-for="g in EDIT_GESTURES" :key="g.text" class="gesture"><UiIcon :path="g.icon" :size="16" />{{ t(g.text) }}</span>
        </div>
        <HoloLegend v-if="!showingViewportEditor && (zones !== 'crop' || isCropped)" class="float" :zones="zones" />
      </div>
      </Transition>

      <!-- Preview: drag round the disc to turn it, move across it to tilt it -->
      <Transition name="stage">
      <div v-show="shownTab === 'preview'" class="stage-body" data-tutorial="holo.preview">
        <HoloPreview v-if="previewVisited" v-model:turn="lookTurn" v-model:preview-t="previewT" :mode="previewMode.mode" :active="tab === 'preview' && hasPreviewSource" :weights="weights" :tables="tables" :inner-radius-mm="radii.inner" :outer-radius-mm="radii.outer" :lamp-mm="light.group.light.value.lampMm" :distance-mm="light.group.light.value.distanceMm" :eye-offset-mm="sceneEyeOffset" :tilt-deg="previewMode.tiltDeg" />
        <div v-if="!hasPreviewSource && !opening" class="hint">{{ t('holo.previewEmpty') }}</div>
        <div v-if="previewBusy" class="float small muted">{{ t('holo.previewSolve') }}</div>
        <div v-if="hasPreviewSource" class="float left small muted gestures">
          <span v-for="g in PREVIEW_GESTURES" :key="g.text" class="gesture"><UiIcon :path="g.icon" :size="16" />{{ t(g.text) }}</span>
        </div>
      </div>
      </Transition>
    </div>
    </Transition>
    <Transition name="waiting">
      <div v-if="(opening && !wizardOpen) || loadingMesh" class="waiting" :class="{ through: !opening }">
        <UiLoading :label="t(opening ? 'holo.opening' : 'holo.loadingModel')" :progress="loading" />
      </div>
    </Transition>

    <AddImagesDialog v-if="imagesAsk" :count="imagesAsk.count" @close="imagesAsk.answer(null)" @pick="imagesAsk.answer" />
    <AddVideoDialog v-if="videoPath" :path="videoPath" @close="videoPath = ''" @add="takeVideo" />
    <DepthModelDialog v-if="depthFor" @close="depthFor = ''" @install="installForDepth" />
    <RenderDialog v-if="renderOpen" :preview="renderPreview" :tilt-deg="previewMode.tiltDeg" :busy="renderBusy" @close="renderOpen = false" @save="saveRender" />
    <NewDesignDialog v-if="wizardOpen" :create="startDesign" :loading="loading" :pick="wizardPick" @close="wizardOpen = false; wizardPick = undefined" />
    <UiDialog v-if="templateOverwrite" :title="t('holo.templateOverwriteTitle')" @close="templateOverwrite = ''">
      <p>{{ t('holo.templateOverwriteBody', { name: templateOverwrite }) }}</p>
      <template #actions>
        <UiButton variant="ghost" @click="templateOverwrite = ''">{{ t('common.cancel') }}</UiButton>
        <UiButton variant="danger" @click="saveAsTemplate(true)">{{ t('holo.overwrite') }}</UiButton>
      </template>
    </UiDialog>
    <UiDialog v-if="pendingDiscard" :title="t('holo.discardTitle')" @close="pendingDiscard = null">
      <p>{{ t('holo.discardBody') }}</p>
      <template #actions>
        <UiButton variant="ghost" @click="pendingDiscard = null">{{ t('common.cancel') }}</UiButton>
        <UiButton variant="danger" @click="discardAndGo">{{ t('holo.discard') }}</UiButton>
        <UiButton variant="solid" @click="saveAndGo">{{ t('holo.saveDesign') }}</UiButton>
      </template>
    </UiDialog>
    <SaveDesignDialog
      v-if="saveDialog"
      :as-new="saveDialog.asNew"
      :initial-name="designName"
      :initial-location="saveDialog.location"
      :save="commitSaveDesign"
      @close="closeSaveDialog"
    />
  </div>
</template>

<script setup lang="ts">
import { composeThumb, THUMB_DISC } from '../holo/designThumb'
import { thanksScene } from '../holo/thanksDisc'
import { mdiAlertOctagonOutline, mdiAlertOutline, mdiClose, mdiCrosshairsGps, mdiCursorDefaultOutline, mdiFilePlusOutline, mdiImageOutline, mdiLightbulbOutline, mdiMouse, mdiMouseLeftClickOutline, mdiMouseRightClickOutline, mdiMouseScrollWheel, mdiSpotlightBeam } from '@mdi/js'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowReactive, shallowRef, watch } from 'vue'
import { call, on, defaultDesignLocation, pickDesign, pickImage, pickImages, pickModel, pickPngSave, pickFolder, pickSavePath, pickVideo, CANCELLED, revealPath, openInBrowser } from '../api'
import { discImageFor } from '../disc'
import type { LocalTemplate } from '../holo/templates'
import { colourReachOf, type ZoneKind } from '../holo/usability'
import AddImagesDialog, { type ImagesAs } from '../components/AddImagesDialog.vue'
import AddVideoDialog from '../components/AddVideoDialog.vue'
import DepthModelDialog from '../components/DepthModelDialog.vue'
import RenderDialog, { type RenderChoice } from '../components/RenderDialog.vue'
import HoloBurn from '../components/HoloBurn.vue'
import HoloContents, { type AddKind } from '../components/HoloContents.vue'
import HoloCrops from '../components/HoloCrops.vue'
import HoloCropSettings from '../components/HoloCropSettings.vue'
import HoloDataSettings from '../components/HoloDataSettings.vue'
import HoloLegend from '../components/HoloLegend.vue'
import HoloLightSettings from '../components/HoloLightSettings.vue'
import HoloSettingsPanel from '../components/HoloSettingsPanel.vue'
import HoloModelSettings from '../components/HoloModelSettings.vue'
import HoloPictureSettings from '../components/HoloPictureSettings.vue'
import HoloPositions from '../components/HoloPositions.vue'
import HoloPreview from '../components/HoloPreview.vue'
import HoloStageBar, { GIZMOS, type StageAction } from '../components/HoloStageBar.vue'
import HoloStart from '../components/HoloStart.vue'
import HoloTextSettings from '../components/HoloTextSettings.vue'
import HoloTitle from '../components/HoloTitle.vue'
import HoloViewport3D, { type DiscThing, type GizmoMode } from '../components/HoloViewport3D.vue'
import PluginViewportEditor from '../components/PluginViewportEditor.vue'
import UiAccordion from '../components/UiAccordion.vue'
import UiAdvanced from '../components/UiAdvanced.vue'
import UiButton from '../components/UiButton.vue'
import UiIcon from '../components/UiIcon.vue'
import UiSection from '../components/UiSection.vue'
import UiSegmented from '../components/UiSegmented.vue'
import UiSwitch from '../components/UiSwitch.vue'
import {
  DEFAULT_DISTANCE_MM,
  DEFAULT_PICTURE_EXPOSURE,
  LAMP_HELD_MM,
  LAMP_ID,
  LAMP_PRESETS,
  tiltOrDefault,
  transformTiltDeg,
  DEFAULT_TRANSFORM_TILT_DEG,
  physicalOuterOfSize,
  portraitHalfMm,
  type DiscSizeCm,
  type LampPresetId,
  type Vec3,
} from '../holo/constants'
import {
  defaultModelMotion,
  defaultMotion,
  IDENTITY_MATRIX_STRINGS,
  makeMotion,
  readMotion,
  VAR_NAME,
  type HoloMotion,
  type MotionVar,
} from '../holo/motion'
import { decodeDisplayMesh, type DisplayMeshData } from '../holo/sampleMesh'
import {
  asVolumeLabel,
  cloneCrop,
  clonePlain,
  cloneScene,
  CROP_MODES,
  CROP_SIDES,
  DEFAULT_CROP_DEG,
  defaultInkStyle,
  defaultObjectPlacement,
  discRadiiMm,
  emptyScene,
  fileBaseName,
  filesIn,
  freePhi,
  makeCircleCrop,
  makeCropId,
  makeMaskCrop,
  makeObjectId,
  makePolygonCrop,
  makePosition,
  makeSectorCrop,
  MAX_CROP_OFFSET_DEG,
  wrapDeg,
  round1,
  sceneDiscSize,
  validateScene,
  type CropKind,
  type CropSide,
  type HoloCrop,
  type HoloImage,
  DEFAULT_PARALLAX,
  type HoloItem,
  type HoloMode,
  type HoloPosition,
  allModels,
  allPictures,
  isModel,
  isPicture,
  itemUnderNewIds,
  placedModels,
  placedPictures,
  positionOf,
  removeItem,
  type HoloScene,
  type HoloSceneObject,
  lightOf,
} from '../holo/scene'
import { hasActiveCrop } from '../holo/cropGlsl'
import { issueOf, mediaOf, sizeCm } from '../catalog'
import { locale, t } from '../i18n'
import { notifyError, notifySuccess } from '../notices'
import { useProcess, type BurnPlan, type DiscPicture, type StepContext, type ViewingSetup } from '../stores/process'
import { COMPOSE_SECONDS } from '../etaModel'
import { useStudio, type BridgeImportPayload, type BridgeSceneCommand } from '../stores/studio'
import { completeTutorialStep, tutorialSession } from '../tutorial/tutorials'
import type { ArtworkAnalysis, Layer } from '../types'
import { fileName, makeLayer, nudge, readLayer, resetPlacement } from '../layers'
import { placedGroup } from '../holo/listDrag'
import { frameAt, frameRows, frameTime, framesOf, isAnimation, MAX_ANIMATION_FRAMES, setFrames, wholeOf } from '../holo/animation'
import { drawDiscText, layText, textPlace, type DiscText } from '../holo/discText'
import { createAiTools, saveShots, type AiDesigner } from '../holo/aiTools'
import { createDiscTools } from '../holo/discTools'
import { DEFAULT_RELIEF, useRelief } from '../holo/relief'
import { tiltsAcross, useRenders, type RenderLook } from '../holo/renders'
import type { SimulatedLook } from '../holo/simulatedDisc'
import { takeFrames, VIDEO_EXT_RE, type OpenVideo, type VideoClip } from '../holo/video'
import { installDepthModel, readDepthModel } from '../depthModel'
import { designerTools } from '../mcp'
import { cropLabel } from '../holo/cropWords'
import { useDataRing } from '../holo/dataRing'
import { designNameError } from '../holo/designFolder'
import { useSceneHistory } from '../holo/history'
import { loadRecents } from '../holo/recents'
import { previewPreset } from '../holo/referenceDiscs'
import { useSceneLight } from '../holo/sceneLight'
import { useSelection, type Target } from '../holo/selection'
import { submissionUrl } from '../holo/community'
import NewDesignDialog, { type DesignStart, type DesignTarget } from '../components/NewDesignDialog.vue'
import SaveDesignDialog from '../components/SaveDesignDialog.vue'
import UiDialog from '../components/UiDialog.vue'
import UiLoading, { type Loading } from '../components/UiLoading.vue'

const s = useStudio()
const p = useProcess()

// ---- Scene & editor state ----
const tab = ref<'edit' | 'preview'>('edit')
/**
 * The view on screen, a step behind `tab`: on the way to the preview the edit view first swings
 * straight down onto the disc, turned as the preview shows it, and only then hands over; on the
 * way back it takes over face-on and swings back to where it was.
 */
const shownTab = ref<'edit' | 'preview'>('edit')
/** How long the edit view takes to swing face-on and back, ms. */
const SWING_MS = 420
const gizmoMode = ref<GizmoMode>('all')
const snap = ref(false)
/** The 3D view shows only the selected model or picture. */
const isolate = ref(false)
const scene = ref<HoloScene>(emptyScene())
const { undoStack, redoStack, pushHistory, beginControlEdit, dragHistory, clearHistory, stepBack, stepForward } = useSceneHistory(scene)
const { selected, position, pickedPositions, pickedItems, selectedCrop, selectedModel, selectedImage, handleId, click, selectGroup, selectItems, selectCrop, selectFrame, selectLamp, leaveCrop, showGroup, heir, begin } = useSelection(scene)
/** Whether the edit view draws the eye colour pictures are solved for: a view setting, not saved. */
const showEye = ref(false)
/** The settings group open in the side panel. */
const openGroup = ref('positions')
/** Which part of the position group is open: its crops, its contents or its light. */
const positionPart = ref('contents')
function openPositionPart(part: 'crops' | 'contents' | 'light') {
  openGroup.value = 'positions'
  positionPart.value = part
}
// What is picked, in a list or on the disc, has its settings open.
watch([() => selected.value.kind, () => selected.value.items[0], () => selected.value.cropId, () => selected.value.lamp], ([kind, , , lamp]) => {
  if (lamp) {
    if (openGroup.value === 'lighting') return
    if (light.own.value) openPositionPart('light')
    else openGroup.value = 'lighting'
  } else if (kind !== 'group') openPositionPart(kind === 'crop' ? 'crops' : 'contents')
})
const MAX_POSITIONS = 24
/** Every model and every picture in the design, whichever position holds it. */
const sceneModels = computed(() => allModels(scene.value))
const scenePictures = computed(() => allPictures(scene.value))
const hasItems = computed(() => scene.value.positions.some((q) => q.items.length > 0))
/** What the viewport draws, each with the position holding it. */
const drawnModels = computed(() => placedModels(scene.value))
const drawnPictures = computed(() => {
  const spinning = new Set(scene.value.positions.filter((q) => q.spin).map((q) => q.id))
  // An animation shows the frame the preview is tilted to, placed and toned as that frame is.
  return placedPictures(scene.value).map((i) => (isAnimation(i) && !spinning.has(i.positionId) ? { ...i, ...frameDrawn(i), id: i.id } : i))
})
const positionModels = computed(() => position.value.items.filter(isModel))
/** How far the preview is turned from where its group faces; another group starts from its own. */
const turnedBy = ref(0)
watch(() => position.value.id, () => (turnedBy.value = 0))
/** The angle at the top in the preview. */
const lookTurn = computed({ get: () => position.value.phiDeg + turnedBy.value, set: (deg) => (turnedBy.value = deg - position.value.phiDeg) })
/** What the preview draws: the solved disc, and what each sequence looks like. */
const weights = shallowRef<ArrayBuffer | null>(null)
const tables = shallowRef<ArrayBuffer | null>(null)
let tablesFor = ''
const previewVisited = ref(false)
const missingFiles = ref<string[]>([])
const loadingMesh = ref(false)
/** Kept on the page: the title bar's notice is gone before a slow load is noticed. */
const loadError = ref('')
const dropHover = ref(false)
const viewportRef = ref<InstanceType<typeof HoloViewport3D> | null>(null)

// Cached decoded meshes keyed by model path
const meshCache = shallowReactive(new Map<string, DisplayMeshData>())

interface PluginFileImporterView {
  pluginId: string
  pluginName: string
  extensions: string[]
  label: string
  labelZh?: string | null
}
const pluginImporters = ref<PluginFileImporterView[]>([])
async function refreshPluginImporters() {
  try {
    pluginImporters.value = await call<PluginFileImporterView[]>('plugin_file_importers')
  } catch {
    pluginImporters.value = []
  }
}
const pluginImportExtensions = computed(() => {
  const seen = new Set<string>()
  for (const imp of pluginImporters.value) {
    for (const raw of imp.extensions) {
      const ext = raw.replace(/^\./, '').trim().toLowerCase()
      if (ext) seen.add(ext)
    }
  }
  return [...seen]
})

// Shared hologram optical parameters
const opts = { chromaWeight: 1, exposure: 0.6 }

// Editor-only preview parameter for transform mode (not saved, not sent to solver).
const previewT = ref(0.5)
/** The selected model's exact position, turn and size replace its depth and size sliders. */
const modelExact = ref(false)
/** The transform matrix shown for a preset; a custom one always is. */
const matrixOpen = ref(false)
/**
 * How the preview and the viewing guide treat a position: as the selected model there is made,
 * else animated if any of its models is (the top one's tilt), else real parallax.
 */
function lookOf(q: HoloPosition): { mode: HoloMode; tiltDeg: number } {
  const mine = q.items.filter((o): o is HoloSceneObject => isModel(o) && o.visible)
  const animations = q.spin ? [] : q.items.filter((i): i is HoloImage => isPicture(i) && isAnimation(i))
  const model = mine.find((o) => o.id === selected.value.items[0])
  if (model) return { mode: model.mode, tiltDeg: tiltOrDefault(model.tiltDeg) }
  const animation = animations.find((i) => i.id === selected.value.items[0])
  if (animation) return { mode: 'transform', tiltDeg: tiltOrDefault(animation.tiltDeg) }
  const moving = mine.find((o) => o.mode === 'transform')
  if (moving) return { mode: 'transform', tiltDeg: tiltOrDefault(moving.tiltDeg) }
  if (animations.length) return { mode: 'transform', tiltDeg: tiltOrDefault(animations[0].tiltDeg) }
  return { mode: 'real', tiltDeg: DEFAULT_TRANSFORM_TILT_DEG }
}
/** The frame of an animation that is drawn: the one picked in the list, to be placed, else the one the preview is tilted to. */
function frameDrawn(i: HoloImage): Layer {
  const frames = framesOf(i)
  return frames[i.id === selectedImage.value?.id && selectedFrame.value !== null ? selectedFrame.value : frameAt(previewT.value, frames.length)]
}
const previewMode = computed(() => lookOf(position.value))

// ---- Preview state ----
const previewBusy = ref(false)
/** What the mouse does in each view, as an icon and a few words. */
const EDIT_GESTURES = [
  { icon: mdiMouseLeftClickOutline, text: 'holo.gesturePick' },
  { icon: mdiMouse, text: 'holo.gestureOrbit' },
  { icon: mdiMouseRightClickOutline, text: 'holo.gesturePan' },
  { icon: mdiMouseScrollWheel, text: 'holo.gestureZoom' },
]
const PREVIEW_GESTURES = [
  { icon: mdiMouseLeftClickOutline, text: 'holo.gestureDrag' },
  { icon: mdiMouseScrollWheel, text: 'holo.gestureWheel' },
  { icon: mdiCursorDefaultOutline, text: 'holo.gestureTilt' },
]
let previewTimer = 0

// ---- Derived values ----
const designSize = computed<DiscSizeCm>(() => sceneDiscSize(scene.value))
const presetSize = computed<DiscSizeCm | null>(() => (s.preset ? sizeCm(s.preset) : null))
const sizeMismatch = computed(() => presetSize.value != null && presetSize.value !== designSize.value)
const ready = computed(() => !!s.preset && !sizeMismatch.value)
/** The kind of disc the design is shown on: the calibration's. */
const media = computed(() => mediaOf(previewPreset(s.preset, designSize.value)))
const colourReach = computed(() => colourReachOf(media.value, !!scene.value.deadZoneCarriers))
const visibleObjects = computed(() => sceneModels.value.filter((o) => o.visible))
const hasPreviewSource = computed(() => visibleObjects.value.length > 0 || scenePictures.value.length > 0)
/** The stage bar's, px. */
const barHeight = ref(32)
const canBurn = computed(() => ready.value && hasPreviewSource.value && !s.job)
/** Why a design cannot be burned with the disc picked. */
const burnReason = computed(() => (!s.preset ? t('holo.needPreset') : sizeMismatch.value ? t('holo.sizeMismatch', { design: designSize.value, preset: presetSize.value ?? 12 }) : ''))
const radii = computed(() => discRadiiMm(s.preset, designSize.value))
function setDiscSize(next: DiscSizeCm) {
  if (next === designSize.value) return
  pushHistory()
  scene.value.discSizeCm = next
  sceneChanged()
}

const deg = (x: number) => `${x.toFixed(1)}°`
const degInt = (x: number) => `${Math.round(x)}°`
const previewReadout = computed(() =>
  previewMode.value.mode === 'transform'
    ? `${degInt(lookTurn.value)}  ${deg(transformTiltDeg(previewMode.value.tiltDeg, previewT.value))}`
    : degInt(lookTurn.value),
)

// ---- Data in the inner ring ----
const ring = useDataRing({
  scene,
  preset: () => previewPreset(s.preset, designSize.value),
  radii: () => radii.value,
  pushHistory,
})

// ---- Undo and redo ----
function undo() {
  if (stepBack()) void ensureMeshesLoaded(sceneModels.value)
}
function redo() {
  if (stepForward()) void ensureMeshesLoaded(sceneModels.value)
}

// ---- Selecting: the lists, the settings and the disc all go by `useSelection` ----
function pick(to: Target, e?: MouseEvent | KeyboardEvent) {
  turnedBy.value = 0
  click(to, e)
}
function pickOnDisc(thing: DiscThing | null, e: PointerEvent) {
  // What was being typed is taken before its field goes.
  if (document.activeElement instanceof HTMLElement) document.activeElement.blur()
  if (thing?.kind === 'lamp') selectLamp()
  else if (thing) click(thing, e)
  else selectGroup()
}
const title = ref<InstanceType<typeof HoloTitle> | null>(null)
const cropSettings = ref<InstanceType<typeof HoloCropSettings> | null>(null)
/** The shown group's own light is being set: its settings take the panel. */
const ownLightOpen = computed(() => openGroup.value === 'positions' && positionPart.value === 'light' && light.own.value)
/** What the settings panel is headed with; null when it has nothing to set. */
const panelName = computed(() => {
  if (ownLightOpen.value) return t('holo.lightSource')
  return selectedCrop.value ? cropLabel(selectedCrop.value) : pickedItems.value[0]?.name ?? null
})
function closePanel() {
  if (ownLightOpen.value) positionPart.value = ''
  leaveCrop()
}

const ADD: Record<AddKind, () => Promise<void>> = { picture: addImage, sequenceFolder: addSequenceFromFolder, model: addModelFromPicker, video: addVideo, text: addText }
/** A group as it is now, for what was started in it a while ago; the shown one once it is gone. */
const groupNow = (id: string) => scene.value.positions.find((q) => q.id === id) ?? position.value

// ---- Mesh loading & scene mutations ----
async function loadMeshForPath(path: string): Promise<DisplayMeshData> {
  const existing = meshCache.get(path)
  if (existing) return existing
  const buf = await call<ArrayBuffer>('holo_load_mesh', { path })
  const decoded = decodeDisplayMesh(buf)
  meshCache.set(path, decoded)
  return decoded
}

async function ensureMeshesLoaded(objects: HoloSceneObject[], each: () => void = () => {}): Promise<string[]> {
  const missing: string[] = []
  const uniquePaths = Array.from(new Set(objects.map((o) => o.path)))
  await Promise.all(uniquePaths.map((path) => loadMeshForPath(path).then(() => {}, () => void missing.push(path)).then(each)))
  return missing
}

async function addModelPath(path: string, displayName?: string) {
  if (position.value.spin) {
    notifyError(t('holo.spinNoModels'))
    return
  }
  const into = position.value.id
  loadingMesh.value = true
  loadError.value = ''
  try {
    await loadMeshForPath(path)
    pushHistory()
    const q = groupNow(into)
    const place = defaultObjectPlacement(s.preset, q.items.filter(isModel).length, designSize.value)
    const obj: HoloSceneObject = {
      kind: 'model',
      id: makeObjectId(),
      path,
      name: displayName ?? fileBaseName(path),
      visible: true,
      style: defaultInkStyle(),
      motion: defaultModelMotion(),
      mode: 'transform',
      parallax: DEFAULT_PARALLAX,
      tiltDeg: 0,
      ...place,
    }
    q.items.unshift(obj)
    selectItems([obj.id])
    tab.value = 'edit'
  } catch (e) {
    loadError.value = String(e)
  } finally {
    loadingMesh.value = false
  }
}

async function importViaPlugin(path: string) {
  loadingMesh.value = true
  loadError.value = ''
  try {
    await call('plugin_import_file', { filePath: path })
    await drainBridgeImports()
  } catch (e) {
    const msg = String(e)
    loadError.value = msg
    notifyError(msg)
  } finally {
    loadingMesh.value = false
  }
}

function isPluginImporterPath(path: string): boolean {
  const ext = path.split('.').pop()?.toLowerCase() ?? ''
  return !!ext && pluginImportExtensions.value.includes(ext) && !MODEL_EXT_RE.test(path) && !IMAGE_EXT_RE.test(path)
}

async function addModelFromPicker() {
  const path = await pickModel(pluginImportExtensions.value)
  if (!path) return
  if (isPluginImporterPath(path)) {
    await importViaPlugin(path)
    return
  }
  await addModelPath(path)
}

/** The selected model and any picked with it: what its settings change. Where they go and how big they are stay each one's own. */
const pickedModels = computed(() => pickedItems.value.filter(isModel))
/** The selected picture and any picked with it. */
const pickedPictures = computed(() => pickedItems.value.filter(isPicture))
/** Several groups picked together: their crops, light and neutral colour change as one. */
const manyPicked = computed(() => pickedPositions.value.length > 1)

function addPosition() {
  if (scene.value.positions.length >= MAX_POSITIONS) return
  pushHistory()
  const q = makePosition(freePhi(scene.value.positions))
  scene.value.positions.push(q)
  selectGroup(q.id)
}

/** A copy of the shown view group, with all it holds, just after it and at the widest free turn. */
function duplicatePosition() {
  if (scene.value.positions.length >= MAX_POSITIONS) return
  const src = position.value
  pushHistory()
  const copy: HoloPosition = JSON.parse(JSON.stringify(src))
  copy.id = makeObjectId()
  if (!copy.spin) copy.phiDeg = freePhi(scene.value.positions)
  copy.crops = copy.crops.map((c) => cloneCrop(c, true))
  copy.items = copy.items.map(itemUnderNewIds)
  scene.value.positions.splice(scene.value.positions.indexOf(src) + 1, 0, copy)
  selectGroup(copy.id)
}

/** Deletes the shown view group with all it shows; a design keeps at least one. */
function removePosition() {
  if (scene.value.positions.length < 2) return
  pushHistory()
  scene.value.positions = scene.value.positions.filter((q) => q !== position.value)
}
function placePositions(ids: string[], id: string, to: number) {
  scene.value.positions = placedGroup(scene.value.positions, ids, id, to)
}
function placeItems(ids: string[], id: string, to: number) {
  position.value.items = placedGroup(position.value.items, ids, id, to)
}

/** A spinning position is solved whatever the turn, so it holds pictures only and stays unturned. */
function setPositionSpin(spin: boolean) {
  const q = position.value
  if (!!q.spin === spin) return
  if (spin && positionModels.value.length) {
    notifyError(t('holo.spinNoModels'))
    return
  }
  pushHistory()
  if (spin) {
    q.spin = true
    q.phiDeg = 0
    turnedBy.value = 0
  } else {
    delete q.spin
  }
}

function setPhi(deg: number) {
  position.value.phiDeg = wrapDeg(deg)
  turnedBy.value = 0
}

// ---- Multi-shape crops ----
/** With several positions picked, their crops are the shown one's: call after any change to these. */
function syncPickedCrops() {
  if (!manyPicked.value) return
  const lead = position.value
  for (const q of pickedPositions.value) {
    if (q.id === lead.id) continue
    const used = new Set<string>()
    q.crops = lead.crops.map((c, idx) => {
      const existingId = q.crops[idx]?.id
      const id = existingId && !used.has(existingId) ? existingId : makeCropId()
      used.add(id)
      return { ...cloneCrop(c), id }
    })
  }
}

function addCrop(crop: HoloCrop) {
  pushHistory()
  position.value.crops.push(crop)
  syncPickedCrops()
  selectCrop(crop.id)
}

function addCropKind(kind: CropKind) {
  if (kind === 'mask') void addMaskCrop()
  else addCrop(kind === 'circle' ? makeCircleCrop() : kind === 'polygon' ? makePolygonCrop() : makeSectorCrop())
}

async function addMaskCrop() {
  const file = await pickImage()
  if (!file) return
  try {
    const [a] = await readPictures([file])
    addCrop(makeMaskCrop(file, a))
  } catch (e) {
    notifyError(String(e))
  }
}

async function replaceSelectedMaskImage() {
  const c = selectedCrop.value
  if (!c || c.kind !== 'mask') return
  const file = await pickImage()
  if (!file) return
  try {
    const [a] = await readPictures([file])
    pushHistory()
    c.path = file
    c.name = fileBaseName(file)
    c.width = Math.max(1, a.width)
    c.height = Math.max(1, a.height)
    c.channel = a.hasAlpha ? 'alpha' : 'luma'
    syncPickedCrops()
  } catch (e) {
    notifyError(String(e))
  }
}

function toggleCropVisibility(id: string) {
  const c = position.value.crops.find((x) => x.id === id)
  if (!c) return
  pushHistory()
  c.visible = !c.visible
  syncPickedCrops()
}

function duplicateCrop(id: string) {
  const at = position.value.crops.findIndex((c) => c.id === id)
  if (at < 0) return
  pushHistory()
  const copy = cloneCrop(position.value.crops[at], true)
  if (copy.kind !== 'sector') {
    copy.x = Math.round(Math.min(0.45, copy.x + 0.04) * 1000) / 1000
    copy.y = Math.round(Math.min(0.45, copy.y + 0.04) * 1000) / 1000
  } else {
    copy.offsetDeg = Math.round((((copy.offsetDeg + 15 + 180) % 360) - 180))
  }
  position.value.crops.splice(at + 1, 0, copy)
  syncPickedCrops()
  selectCrop(copy.id)
}

function removeCrop(id: string) {
  const next = selected.value.cropId === id ? heir('crop', [id]) : null
  pushHistory()
  position.value.crops = position.value.crops.filter((c) => c.id !== id)
  syncPickedCrops()
  if (next?.kind === 'crop') selectCrop(next.id)
  else if (next) leaveCrop()
}

/** Crops are worked in list order: a later one has the last word. */
function placeCrops(ids: string[], id: string, to: number) {
  position.value.crops = placedGroup(position.value.crops, ids, id, to)
  syncPickedCrops()
}

function onCropTransform(p: { id: string; x: number; y: number; size: number; stretchX: number; stretchY: number; rotationDeg: number }) {
  const c = position.value.crops.find((x) => x.id === p.id && x.kind !== 'sector')
  if (!c || c.kind === 'sector') return
  Object.assign(c, { x: p.x, y: p.y, size: p.size, stretchX: p.stretchX, stretchY: p.stretchY, rotationDeg: p.rotationDeg })
  syncPickedCrops()
}

/** How flat pictures are dithered: the burn safety settings. */
function carveTone() {
  return { servoSafeDither: s.config.servoSafeDither, maxDarkDutyCycle: s.config.maxDarkDutyCycle }
}

// ---- Pictures ----
/** The place among its frames of the one picked; null when the whole animation, or a still picture, is selected. */
const selectedFrame = computed(() => {
  const img = selectedImage.value
  if (!img || !isAnimation(img)) return null
  const k = frameRows(img).findIndex((f) => f.id === selected.value.frameId)
  return k < 0 ? null : k
})
/** What the position holds that has zones of its own; an empty one may come to hold either. */
const zoneKinds = computed<ZoneKind[]>(() => {
  const held = position.value.items
  if (!held.length) return ['depth', 'colour']
  const kinds: ZoneKind[] = []
  if (held.some(isModel)) kinds.push('depth')
  if (held.some((i) => !isModel(i) && i.colour)) kinds.push('colour')
  return kinds
})
/** With no model or picture picked, the zones for models and for colour pictures take turns where both matter. */
const takingTurns = computed(() => !selectedImage.value && !selectedModel.value && zoneKinds.value.length > 1)
const ZONE_TURN_MS = 3000
const turnShowsColour = ref(false)
let zoneTurnTimer = 0
watch(takingTurns, (on) => {
  window.clearInterval(zoneTurnTimer)
  turnShowsColour.value = false
  if (on) zoneTurnTimer = window.setInterval(() => (turnShowsColour.value = !turnShowsColour.value), ZONE_TURN_MS)
}, { immediate: true })
onBeforeUnmount(() => window.clearInterval(zoneTurnTimer))
/** The disc's zones follow the selection: colour or crop-only for a picture, depth for a model,
 * and when neither is picked whatever the position holds, depth and colour in turn if both. */
const zones = computed<ZoneKind>(() => {
  if (selectedImage.value) return selectedImage.value.colour ? 'colour' : 'crop'
  if (selectedModel.value) return 'depth'
  return zoneKinds.value[turnShowsColour.value ? 1 : 0] ?? 'crop'
})
const isCropped = computed(() => hasActiveCrop(position.value))
/** Thumbnails and tone hints, by path. */
const pictures = ref<Record<string, ArtworkAnalysis>>({})
const smallPictures = computed<Record<string, string>>(() => Object.fromEntries(Object.entries(pictures.value).map(([p, a]) => [p, a.thumbnail])))
const thumbnails = computed(() => ({ ...smallPictures.value, ...sharp.value }))
const allImagePaths = computed(() => [...new Set(filesIn(scene.value.positions).pictures.map((f) => f.path))])
watch(() => allImagePaths.value.join('\n'), async (joined) => {
  for (const path of joined ? joined.split('\n') : []) {
    if (pictures.value[path]) continue
    try {
      pictures.value[path] = await call<ArtworkAnalysis>('analyze_artwork', { imagePath: path })
    } catch {
      // Shown as missing when the scene is opened; a picture gone since keeps a blank thumbnail.
      // A text can be drawn again: undoing past a save asks for one the save cleared away.
      const gone = scenePictures.value.filter((i) => i.path === path && i.text)
      if (!gone.length) continue
      const drawn = await drawDiscText(gone[0].text!, gone[0].colour).catch(() => null)
      if (drawn) for (const i of gone) Object.assign(i, drawn)
    }
  }
}, { immediate: true })

const IMAGE_READ_CONCURRENCY = 2
async function mapLimit<T, R>(items: readonly T[], limit: number, fn: (item: T, index: number) => Promise<R>): Promise<R[]> {
  const out = new Array<R>(items.length)
  let next = 0
  const worker = async () => {
    while (next < items.length) {
      const i = next++
      out[i] = await fn(items[i], i)
    }
  }
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, worker))
  return out
}

/** Read these picture files, keeping their thumbnails. */
async function readPictures(files: string[]): Promise<ArtworkAnalysis[]> {
  const read = await mapLimit(files, IMAGE_READ_CONCURRENCY, (f) => call<ArtworkAnalysis>('analyze_artwork', { imagePath: f }))
  files.forEach((f, k) => (pictures.value[f] = read[k]))
  return read
}
/** Name order, frame 2 before frame 10. */
const byName = (a: string, b: string) => a.localeCompare(b, undefined, { numeric: true })

/** Add the pictures picked, in name order. */
async function addImage() {
  const files = (await pickImages()).sort(byName)
  if (files.length) await addImagePaths(files)
}

/** Several pictures at once: asking whether they are frames of one animation. */
const imagesAsk = shallowRef<{ count: number; answer: (as: ImagesAs | null) => void } | null>(null)
function askImages(count: number): Promise<ImagesAs | null> {
  return new Promise((resolve) => {
    imagesAsk.value = { count, answer: (as) => { imagesAsk.value = null; resolve(as) } }
  })
}

/** Add pictures, each an item of its own and all of one size, filling the disc when the position had none; or as one animation, if they are its frames. */
async function addImagePaths(files: string[]) {
  const into = position.value.id
  // Seen from every angle there is no tilt to animate.
  const as = files.length > 1 && !position.value.spin ? await askImages(files.length) : 'apart'
  if (!as) return
  try {
    const read = await readPictures(files)
    if (as === 'sequence') {
      addAnimation(groupNow(into), fileName(files[0]), files.map((path, k) => ({ path, name: fileName(path), width: read[k].width, height: read[k].height })), read[0])
      return
    }
    pushHistory()
    const q = groupNow(into)
    const fill = !q.items.some(isPicture)
    files.forEach((f, k) => {
      const l = makeLayer(f, read[k], fill)
      q.items.unshift({ ...l, invert: false, kind: 'picture', colour: true })
    })
    selectItems([q.items[0].id])
    tab.value = 'edit'
  } catch (e) {
    notifyError(String(e))
  }
}

/** Adds one picture showing `frames` in turn as the disc tilts; `first` is what was read of the first. */
function addAnimation(q: HoloPosition, name: string, frames: (Pick<Layer, 'path' | 'width' | 'height'> & { name?: string })[], first: ArtworkAnalysis) {
  pushHistory()
  const img: HoloImage = { ...makeLayer(frames[0].path, first, !q.items.some(isPicture)), name, invert: false, kind: 'picture', colour: s.hasPluginCapability('holoSolver') }
  const [lead] = frameRows(img)
  setFrames(img, frames.map((f) => ({ ...lead, ...f, id: crypto.randomUUID() })))
  q.items.unshift(img)
  selectItems([img.id])
  tab.value = 'edit'
}

// ---- A video, as a tilt animation ----
/** The video whose part is being picked. */
const videoPath = ref('')
async function addVideo() {
  const file = await pickVideo()
  if (file) openVideoDialog(file)
}
function openVideoDialog(file: string) {
  if (position.value.spin) notifyError(t('video.spin'))
  else videoPath.value = file
}
/** Take the frames, on the page every long job runs on, then add them where the user was. */
function takeVideo(video: OpenVideo, clip: VideoClip) {
  videoPath.value = ''
  const into = position.value.id
  p.open({
    title: () => t('video.title'),
    note: video.name,
    writes: false,
    steps: [{
      label: () => t('video.taking'),
      estimate: () => clip.frames * 0.25,
      run: async (ctx) => {
        const frames = await takeFrames(video, clip, (done, of) => {
          if (p.stopping) throw CANCELLED
          ctx.report((100 * done) / of)
        })
        const read = await readPictures(frames.map((f) => f.path))
        const q = scene.value.positions.find((x) => x.id === into && !x.spin) ?? position.value
        addAnimation(q, video.name, frames, read[0])
      },
    }],
    cleanup: async () => video.close(),
    onDone: () => p.close(),
  })
}

// ---- Depth: a still picture that shifts as the disc tilts ----
const { reliefOf, makeRelief, changeRelief, reliefBusy } = useRelief({
  find: (id) => scenePictures.value.find((i) => i.id === id),
  read: readPictures,
  step: pushHistory,
  failed: (e) => notifyError(String(e)),
})
/** The picture waiting for the depth model to be installed. */
const depthFor = ref('')
async function giveDepth(id: string) {
  if (!(await readDepthModel())) {
    depthFor.value = id
    return
  }
  try {
    await makeRelief(id, DEFAULT_RELIEF)
  } catch (e) {
    notifyError(String(e))
  }
}
function installForDepth(from: string | null) {
  const id = depthFor.value
  depthFor.value = ''
  installDepthModel(from, () => void giveDepth(id))
}

// ---- Text ----
/** Halfway across the picture's band, mm: where a text starts. */
const midMm = computed(() => (radii.value.inner + radii.value.outer) / 2)
const NEW_TEXT_MM = 6

async function addText() {
  const into = position.value.id
  const text: DiscText = { text: t('holo.textSample'), font: 'sans', outline: 0.1 }
  try {
    const drawn = await drawDiscText(text, false)
    const [a] = await readPictures([drawn.path])
    const across = 2 * radii.value.outer
    const img: HoloImage = { ...makeLayer(drawn.path, a, false), ...drawn, name: text.text, invert: false, pixelated: false, y: -midMm.value / across, kind: 'picture', colour: false, text }
    layText(img, text, { sizeMm: NEW_TEXT_MM, radiusMm: 0, deg: 0, inward: false }, across)
    pushHistory()
    groupNow(into).items.unshift(img)
    selectItems([img.id])
    tab.value = 'edit'
  } catch (e) {
    notifyError(String(e))
  }
}

/** The text being drawn again, so that a change made meanwhile adds to it and is drawn instead. */
let drawing: { id: string; text: DiscText; step: boolean } | null = null
/** Draw the selected text again with `change`, its letters staying the size they are and where they are. */
async function changeText(change: Partial<DiscText>, step: boolean) {
  const at = selectedImage.value
  if (!at?.text) return
  const before = drawing?.id === at.id ? drawing : null
  const now = { id: at.id, text: { ...(before ?? { text: at.text }).text, ...change }, step: step || !!before?.step }
  drawing = now
  try {
    // A slider asks more often than a long line can be drawn: only the last ask in a frame is.
    await new Promise(requestAnimationFrame)
    if (drawing !== now) return
    const drawn = await drawDiscText(now.text, at.colour)
    await readPictures([drawn.path])
    const img = scenePictures.value.find((i) => i.id === now.id)
    if (drawing !== now || !img?.text) return
    if (now.step) pushHistory()
    const across = 2 * radii.value.outer
    const place = textPlace(img, img.text, across)
    Object.assign(img, drawn, { name: now.text.text, text: now.text })
    layText(img, now.text, place, across)
  } catch (e) {
    notifyError(String(e))
  } finally {
    if (drawing === now) drawing = null
  }
}

/** A copy of a model or a picture, nudged aside so it can be told apart. */
function copyOfItem(item: HoloItem): HoloItem {
  const copy = itemUnderNewIds(item)
  if (copy.kind === 'model') copy.positionMm[0] = round1(copy.positionMm[0] + 6)
  // Along an arc, aside is further round it.
  else if (copy.text && copy.ring) copy.rotationDeg = wrapDeg(copy.rotationDeg + 15)
  else for (const f of framesOf(copy)) nudge(f)
  return copy
}

/** Copy these models and pictures, each just above its own, as one step; the copies are then the ones picked. */
function duplicateItems(ids: string[]) {
  const originals = ids.flatMap((id) => {
    const q = positionOf(scene.value, id)
    const item = q?.items.find((i) => i.id === id)
    return q && item ? [{ q, item }] : []
  })
  if (!originals.length) return
  pushHistory()
  const copies = originals.map(({ q, item }) => {
    const copy = copyOfItem(item)
    q.items.splice(q.items.indexOf(item), 0, copy)
    return copy
  })
  selectItems(copies.map((c) => c.id))
}

/** Delete these models and pictures as one step; what is selected goes to the next of them only when none of it is left. */
function deleteItems(ids: string[]) {
  const [lead, ...more] = selected.value.items
  const next = lead && [lead, ...more].every((id) => ids.includes(id)) ? heir('item', [lead, ...ids.filter((id) => id !== lead)]) : null
  pushHistory()
  for (const id of ids) removeItem(scene.value, id)
  if (next) click(next)
}

function resetPicture() {
  const img = selectedImage.value
  if (!img) return
  pushHistory()
  const layers = selectedFrame.value === null ? framesOf(img) : [framesOf(img)[selectedFrame.value]]
  for (const l of layers) resetPlacement(l, position.value.items.find(isPicture) === img)
}

function invertPicture() {
  if (!editLayer.value) return
  pushHistory()
  editLayer.value.invert = true
}

async function setPicturesColour(colour: boolean) {
  // Texts redraw in the new mode; animations stay monochrome unless an active solver plugin supports colour sequences.
  const allowAnim = s.hasPluginCapability('holoSolver')
  const imgs = pickedPictures.value.filter((i) => allowAnim || !isAnimation(i))
  if (imgs.every((i) => i.colour === colour)) return
  pushHistory()
  for (const i of imgs) i.colour = colour
  for (const i of imgs) {
    if (!i.text) continue
    try {
      const drawn = await drawDiscText(i.text, colour)
      await readPictures([drawn.path])
      // The scene may have been stepped back while the text was drawing.
      const img = scenePictures.value.find((x) => x.id === i.id)
      if (img?.colour === colour) Object.assign(img, drawn)
    } catch (e) {
      notifyError(String(e))
    }
  }
}

/** What the place and tone controls change: the picked frame, the whole animation, or the picture. */
const editLayer = computed<Layer | null>(() => {
  const img = selectedImage.value
  if (!img || !isAnimation(img)) return img
  return selectedFrame.value === null ? wholeOf(img) : framesOf(img)[selectedFrame.value]
})

// ---- An animation's frames ----
/** The one whose frames are listed. */
const expandedId = ref<string | null>(null)
/** Pick a frame to place and tone it on its own; the preview tilts to it. */
function pickFrame(img: HoloImage, k: number) {
  selectFrame(img.id, frameRows(img)[k].id)
  previewT.value = frameTime(k, framesOf(img).length)
}
function removeFrame(img: HoloImage, id: string) {
  pushHistory()
  setFrames(img, frameRows(img).filter((f) => f.id !== id))
}
/**
 * Pictures picked to follow `img` as frames, in name order: a still picture becomes a tilt
 * animation, grey as a transform model is. Each new frame starts placed and toned as the last.
 */
async function addFrames(img: HoloImage) {
  const picked = (await pickImages()).sort(byName)
  if (!picked.length) return
  const rows = frameRows(img)
  if (rows.length + picked.length > MAX_ANIMATION_FRAMES) {
    notifyError(t('holo.framesTooMany', { n: MAX_ANIMATION_FRAMES }))
    return
  }
  try {
    const read = await readPictures(picked)
    const last = rows[rows.length - 1]
    pushHistory()
    setFrames(img, [...rows, ...picked.map((path, k) => ({ ...last, id: crypto.randomUUID(), path, name: fileName(path), width: read[k].width, height: read[k].height }))])
    expandedId.value = img.id
  } catch (e) {
    notifyError(String(e))
  }
}

async function addSequenceFromFolder() {
  const dir = await pickFolder()
  if (!dir) return
  try {
    const files = await call<string[]>('bridge_list_sequence_dir', { dir })
    if (!files.length) {
      notifyError(t('holo.framesEmpty'))
      return
    }
    await addAnimationFrames(files, { name: fileBaseName(dir) })
  } catch (e) {
    notifyError(String(e))
  }
}

function patchSelectedPictures(patch: Record<string, unknown>) {
  for (const img of pickedPictures.value) {
    if (img.text) continue
    const raw = img as unknown as Record<string, unknown>
    for (const [k, v] of Object.entries(patch)) {
      if (v === undefined || v === null) delete raw[k]
      else raw[k] = v
    }
  }
  sceneChanged()
}

const selectedImageZonesSpin = computed<boolean | undefined>(() => {
  const img = selectedImage.value
  if (!img || (!isAnimation(img) && !img.colour)) return undefined
  const raw = (img as unknown as Record<string, unknown>).spin
  return raw === true ? true : undefined
})

function evalActiveWhen(rule: Record<string, unknown> | null | undefined, target: Record<string, unknown>): boolean {
  if (!rule) return true
  const all = rule.all
  if (Array.isArray(all) && all.length > 0 && !all.every((sub) => evalActiveWhen(sub as Record<string, unknown>, target))) {
    return false
  }
  const any = rule.any
  if (Array.isArray(any) && any.length > 0 && !any.some((sub) => evalActiveWhen(sub as Record<string, unknown>, target))) {
    return false
  }
  if (rule.not && typeof rule.not === 'object' && evalActiveWhen(rule.not as Record<string, unknown>, target)) {
    return false
  }
  const field = typeof rule.field === 'string' ? rule.field : ''
  if (!field) return true
  const cur = target[field]
  if ('equals' in rule && cur !== rule.equals) return false
  if ('notEquals' in rule && cur === rule.notEquals) return false
  if (Array.isArray(rule.in) && !rule.in.includes(cur)) return false
  return true
}

const activeViewportEditor = computed(() => {
  const img = selectedImage.value
  if (!img || !isAnimation(img)) return null
  const raw = img as unknown as Record<string, unknown>
  return (
    s.viewportEditors.find(
      (ed) => ed.target === 'animation' && evalActiveWhen(ed.activeWhen, raw),
    ) ?? null
  )
})

const viewportEditorBypassed = ref(false)
watch(
  () => [activeViewportEditor.value?.pluginId ?? '', activeViewportEditor.value?.id ?? '', selectedImage.value?.id ?? ''].join('|'),
  () => {
    viewportEditorBypassed.value = false
  },
)

const showingViewportEditor = computed(
  () => !rendering.value && !!activeViewportEditor.value && !viewportEditorBypassed.value,
)

function onViewportSelectFrame(k: number | null) {
  const img = selectedImage.value
  if (!img) return
  if (k === null) selectFrame(img.id, null)
  else pickFrame(img, k)
}

const sceneEyeOffset = computed<[number, number] | undefined>(() => {
  const raw = (scene.value as unknown as Record<string, unknown>).eyeOffsetMm
  if (Array.isArray(raw) && raw.length >= 2 && typeof raw[0] === 'number' && typeof raw[1] === 'number') {
    return [raw[0], raw[1]]
  }
  return undefined
})

const lightingTarget = computed<Record<string, unknown>>(() => ({
  ...(scene.value as unknown as Record<string, unknown>),
  lampMm: [...light.global.light.value.lampMm],
  distanceMm: light.global.light.value.distanceMm,
}))

const groupLightingTarget = computed<Record<string, unknown>>(() => ({
  ...(scene.value as unknown as Record<string, unknown>),
  lampMm: [...light.group.light.value.lampMm],
  distanceMm: light.group.light.value.distanceMm,
}))

function patchSceneLighting(patch: Record<string, unknown>) {
  const raw = scene.value as unknown as Record<string, unknown>
  for (const [k, v] of Object.entries(patch)) {
    if (k === 'lampMm' && Array.isArray(v) && v.length === 3 && v.every((n) => typeof n === 'number' && Number.isFinite(n))) {
      light.global.setLight({ lampMm: [...v] as Vec3 })
    } else if (k === 'distanceMm' && typeof v === 'number' && Number.isFinite(v)) {
      light.global.setDistance(v)
    } else if (v === undefined || v === null) {
      delete raw[k]
    } else {
      raw[k] = clonePlain(v)
    }
  }
  sceneChanged()
}

function patchGroupLighting(patch: Record<string, unknown>) {
  const raw = scene.value as unknown as Record<string, unknown>
  for (const [k, v] of Object.entries(patch)) {
    if (k === 'lampMm' && Array.isArray(v) && v.length === 3 && v.every((n) => typeof n === 'number' && Number.isFinite(n))) {
      light.group.setLight({ lampMm: [...v] as Vec3 })
    } else if (k === 'distanceMm' && typeof v === 'number' && Number.isFinite(v)) {
      light.group.setDistance(v)
    } else if (v === undefined || v === null) {
      delete raw[k]
    } else {
      raw[k] = clonePlain(v)
    }
  }
  sceneChanged()
}

/** The experimental dead-zone carriers, for the whole design; off is left unsaved. */
function setDeadZoneCarriers(on: boolean) {
  pushHistory()
  if (on) scene.value.deadZoneCarriers = true
  else delete scene.value.deadZoneCarriers
}

/** Target brightness scale for the selected colour picture; the default is left unsaved. */
function setPicturesExposure(v: number) {
  const next = Math.round(v * 20) / 20
  for (const img of pickedPictures.value) {
    if (!img.colour) continue
    if (next === DEFAULT_PICTURE_EXPOSURE) delete img.exposure
    else img.exposure = next
  }
}

/** The position's neutral colour, or the default for its models: real parallax's when it has any. */
const neutralNow = computed(() => position.value.neutral ?? (positionModels.value.some((o) => o.mode === 'real') || !positionModels.value.length ? opts.chromaWeight : 0))

function setNeutral(v: number) {
  for (const q of pickedPositions.value) q.neutral = Math.round(v * 100) / 100
}

function toggleVisibility(ids: string[], visible: boolean) {
  pushHistory()
  for (const o of sceneModels.value) if (ids.includes(o.id)) o.visible = visible
}

/** Whether the keys, the toolbar and the menu have something to copy or delete. */
const hasSelection = computed(() => selected.value.items.length > 0 || !!selectedCrop.value)
function deleteSelected() {
  if (selected.value.items.length) deleteItems(selected.value.items)
  else if (selected.value.cropId) removeCrop(selected.value.cropId)
}
function duplicateSelected() {
  if (selected.value.items.length) duplicateItems(selected.value.items)
  else if (selected.value.cropId) duplicateCrop(selected.value.cropId)
}

function resetModel() {
  const obj = selectedModel.value
  if (!obj) return
  pushHistory()
  const place = defaultObjectPlacement(s.preset, 0, designSize.value)
  obj.positionMm = [...place.positionMm] as Vec3
  obj.rotationDeg = [...place.rotationDeg] as Vec3
  obj.scaleMm = [...place.scaleMm] as Vec3
}

function onTransformChange(payload: { id: string; positionMm: Vec3; rotationDeg: Vec3; scaleMm: Vec3 }) {
  if (payload.id === LAMP_ID) {
    editedLight.value.setLight({ lampMm: payload.positionMm })
    return
  }
  const obj = sceneModels.value.find((o) => o.id === payload.id)
  if (!obj) return
  obj.positionMm = payload.positionMm
  obj.rotationDeg = payload.rotationDeg
  obj.scaleMm = payload.scaleMm
}

/** A picture moved, turned or sized with the handles in the 3D view. */
function onImageTransform(p: { id: string; x: number; y: number; size: number; stretchX: number; stretchY: number; rotationDeg: number }) {
  const img = scenePictures.value.find((i) => i.id === p.id)
  if (!img) return
  // An animation's handles are on the frame drawn: picked in the list it moves alone, else all move with it.
  const spinning = scene.value.positions.some((q) => q.spin && q.items.includes(img))
  const drawn = isAnimation(img) && !spinning ? frameDrawn(img) : img
  const alone = img.id === selectedImage.value?.id && selectedFrame.value !== null
  const target = isAnimation(img) && !alone ? wholeOf(img, drawn) : drawn
  Object.assign(target, { x: p.x, y: p.y, size: p.size, stretchX: p.stretchX, stretchY: p.stretchY, rotationDeg: p.rotationDeg })
}


// ---- Light ----
const light = useSceneLight({ scene, position: () => position.value, picked: () => pickedPositions.value, pushHistory })
/** The light on the disc being edited: the shown group's, or the global one while that is being set. */
const editedLight = computed(() => (openGroup.value === 'lighting' ? light.global : light.group))
const lightOpen = computed(() => openGroup.value === 'lighting' || (openGroup.value === 'positions' && positionPart.value === 'light'))
const lightScopes = computed(() => [
  { value: 'global', label: t('holo.lightGlobal') },
  { value: 'own', label: t('holo.lightOwn') },
])
/** How many groups are under the global light. */
const followingLight = computed(() => scene.value.positions.filter((q) => !q.lampMm).length)

// A scene from before the light was saved with it takes the usual one.
watch(scene, (sc) => {
  sc.lampMm ??= [...LAMP_HELD_MM]
  sc.distanceMm ??= DEFAULT_DISTANCE_MM
}, { immediate: true })

// ---- Designs: a folder holding design.json and every file the design uses ----
/** The design's folder, once saved or opened. */
const designDir = ref<string | null>(null)
/** The scene as last saved, opened or started, to tell unsaved changes. */
const savedScene = ref('')
/** The scene as text in one key order, so an undo that rebuilds it in another still matches. */
const sceneText = (sc: HoloScene) => JSON.stringify(cloneScene(sc))
const markSaved = () => (savedScene.value = sceneText(scene.value))
/** Changed since last saved, opened or started from a template. */
const dirty = computed(() => sceneText(scene.value) !== savedScene.value)
// Nothing is open at the start: the empty scene is the baseline, not an unsaved change.
markSaved()
/** The name given to a design not yet saved: the save dialog starts from it. */
const draftName = ref('')
const designName = computed(() => (designDir.value ? fileName(designDir.value) : draftName.value || t('holo.untitled')))

// ---- The start list: new from a template, open a folder, or one opened or saved before ----
/** The list shows instead of the editor: on first coming to the designer, and once a design is closed. */
const home = ref(true)
/** Back to the list with nothing open; unsaved changes are asked about first (`guardUnsaved`). */
function closeDesign() {
  const empty = emptyScene()
  scene.value = empty
  selectGroup(empty.positions[0].id)
  designDir.value = null
  draftName.value = ''
  title.value?.cancel()
  missingFiles.value = []
  clearHistory()
  markSaved()
  tab.value = 'edit'
  home.value = true
  void loadRecents()
}
/** The editor, once a design is in it. */
function enterDesign() {
  home.value = false
}
/** Something that would replace the design, waiting for the user to let unsaved changes go. */
const pendingDiscard = ref<null | (() => void)>(null)
function guardUnsaved(then: () => void) {
  if (dirty.value) pendingDiscard.value = then
  else then()
}
function discardAndGo() {
  const then = pendingDiscard.value
  pendingDiscard.value = null
  then?.()
}
/** What waits for the save dialog to finish saving; dropped if it is cancelled. */
let afterSave: (() => void) | null = null
/** Save first, then go on: straight into the design's folder, or through the save dialog. */
async function saveAndGo() {
  const then = pendingDiscard.value
  pendingDiscard.value = null
  if (!then) return
  if (designDir.value) {
    if (await commitSaveDesign(designDir.value)) {
      await thumbsWritten()
      then()
    }
    return
  }
  afterSave = then
  await openSaveDialog(false)
}

// Closing the window or quitting with unsaved changes asks here first.
watch(dirty, (d) => void call('set_unsaved', { unsaved: d }).catch(() => {}), { immediate: true })
const quitApp = () => void call('quit_app')
let unlistenQuit: (() => void) | null = null
void on('app://confirm-quit', () => {
  if (!dirty.value) return quitApp()
  s.view = 'holo'
  pendingDiscard.value = quitApp
}).then((u) => (unlistenQuit = u))

function setDescription(text: string) {
  if (text === (scene.value.description ?? '')) return
  pushHistory()
  if (text) scene.value.description = text
  else delete scene.value.description
}

/** Moves every path inside the folder `from` to the folder `to`, wherever the design keeps one. */
function rebaseDesign(from: string, to: string) {
  const rebase = (p: string) => (p === from || p.startsWith(`${from}/`) || p.startsWith(`${from}\\`) ? to + p.slice(from.length) : p)
  const apply = (sc: HoloScene) => {
    const { models, pictures } = filesIn(sc.positions)
    for (const f of [...models, ...pictures]) f.path = rebase(f.path)
  }
  apply(scene.value)
  undoStack.value.forEach(apply)
  redoStack.value.forEach(apply)
  // What was loaded for the old paths is the same for the new.
  for (const [k, v] of [...meshCache]) if (rebase(k) !== k) meshCache.set(rebase(k), v)
  for (const k of Object.keys(pictures.value)) if (rebase(k) !== k) pictures.value[rebase(k)] = pictures.value[k]
  // The saved copy moves too, so a rename alone is not a change.
  if (savedScene.value) {
    const saved = JSON.parse(savedScene.value) as HoloScene
    apply(saved)
    savedScene.value = JSON.stringify(saved)
  }
}

/** Before it is saved a name is only remembered; after, it is the folder's. */
async function renameDesign(name: string) {
  const old = designDir.value
  if (!old) {
    draftName.value = name === t('holo.untitled') ? '' : name
    return
  }
  if (name === fileName(old)) return
  try {
    const next = await call<string>('design_rename', { dir: old, name })
    rebaseDesign(old, next)
    designDir.value = next
    void loadRecents()
    notifySuccess(t('holo.renamed', { name: fileName(next) }))
  } catch (e) {
    notifyError(String(e))
  }
}

// ---- Templates: a design saved to the app's own folder, to start new ones from ----
const templateOverwrite = ref('')
/** Saves the design as a template named after it, asking first before replacing one. */
async function saveAsTemplate(overwrite = false) {
  const name = designName.value.trim()
  templateOverwrite.value = ''
  const error = designNameError(name)
  if (error) {
    notifyError(error)
    return
  }
  try {
    if (!overwrite) {
      const kept = await call<LocalTemplate[]>('design_templates')
      if (kept.some((u) => !u.source && u.name.toLowerCase() === name.toLowerCase())) {
        templateOverwrite.value = name
        return
      }
    }
    await call('design_template_save', { name, scene: cloneScene(scene.value) })
    notifySuccess(t('holo.templateSaved', { name }))
  } catch (e) {
    notifyError(String(e))
  }
}

/**
 * A submission to the community library: the app writes the package and opens the form, the user
 * drops the package in and sends it. Nothing is sent from here.
 */
async function submitTemplate() {
  const name = designName.value.trim()
  const description = scene.value.description ?? ''
  // The picture shows the design, not what is selected in it.
  tab.value = 'edit'
  selectGroup()
  await nextTick()
  const thumb = (await designThumb(512)) ?? ''
  if (!thumb) {
    notifyError(t('holo.submitNoPicture'))
    return
  }
  const sc = cloneScene(scene.value)
  try {
    const file = await call<string>('community_export', { scene: sc, name, description, thumb })
    await revealPath(file)
    await openInBrowser(submissionUrl(name, description))
    notifySuccess(t('holo.submitReady'))
  } catch (e) {
    notifyError(String(e))
  }
}

const saveDialog = ref<{ asNew: boolean; location: string } | null>(null)
async function openSaveDialog(asNew: boolean) {
  if (!saveDialog.value) saveDialog.value = { asNew, location: s.designLocation || (await defaultDesignLocation()) }
}
/** Saved, and what waited for that has gone on, or given up, and it is dropped. */
function closeSaveDialog() {
  saveDialog.value = null
  afterSave = null
}

/** The scene's weights once its solve has caught up with it; null when there is nothing to solve. */
async function settledWeights(): Promise<ArrayBuffer | null> {
  clearTimeout(previewTimer)
  while (solvedVersion !== sceneVersion) {
    if (solving) await new Promise((r) => setTimeout(r, 50))
    else await solveScene()
  }
  return weights.value
}

/** What the solved disc at `q` is drawn from, once the solve has caught up; null with nothing to solve. */
async function solvedLook(q: HoloPosition): Promise<SimulatedLook | null> {
  const solved = await settledWeights()
  if (solveError) throw solveError
  return solved && tables.value
    ? { weights: solved, tables: tables.value, innerRadiusMm: radii.value.inner, outerRadiusMm: radii.value.outer, turnDeg: q.spin ? 0 : q.phiDeg, ...lightOf(scene.value, q), ...(sceneEyeOffset.value ? { eyeOffsetMm: sceneEyeOffset.value } : {}) }
    : null
}

// ---- Renders: the disc as a picture of any size, or a sequence across its tilt ----
const { renders, rendering, sharp } = useRenders({
  viewport: viewportRef,
  solved: solvedLook,
  pictures: () => drawnPictures.value,
})
const renderOpen = ref(false)
const renderBusy = ref(false)
/** The dialog's own picture, px square: sharp on any screen. */
const RENDER_PREVIEW_PX = 500
async function renderPreview(look: RenderLook): Promise<string> {
  for await (const shot of renders(position.value, { look, px: RENDER_PREVIEW_PX })) return shot.toDataURL('image/png')
  throw t('render.noView')
}
async function saveRender({ look, px, frames }: RenderChoice) {
  const name = `${designName.value}-${t(`render.${look}`)}`
  const q = position.value
  if (frames) {
    const parent = await pickFolder()
    if (!parent) return
    renderOpen.value = false
    const tiltsDeg = tiltsAcross(lookOf(q).tiltDeg, frames)
    let folder = ''
    p.open({
      title: () => t('render.sequence'),
      note: name,
      writes: false,
      doneMessage: () => t('render.sequenceDone', { n: frames, name: fileName(folder) }),
      steps: [{
        label: () => t('render.drawing'),
        estimate: () => (frames * px * px) / 1.5e7,
        run: async (ctx) => {
          await saveShots(renders(q, { look, px, tiltsDeg }), parent, name, (done, dir) => {
            folder = dir
            if (p.stopping) throw CANCELLED
            ctx.report((100 * done) / frames)
          })
        },
      }],
      onDone: () => void revealPath(folder),
    })
    return
  }
  const out = await pickPngSave(`${name}.png`)
  if (!out) return
  renderBusy.value = true
  try {
    for await (const shot of renders(q, { look, px })) await call('render_save', { path: out, png: shot.toDataURL('image/png') })
    renderOpen.value = false
    notifySuccess(t('render.saved', { name: fileName(out) }))
  } catch (e) {
    notifyError(String(e))
  } finally {
    renderBusy.value = false
  }
}

/** The design's picture (holo/designThumb), `px` square, as a PNG data URL; null before the view is up. */
async function designThumb(px: number): Promise<string | null> {
  const shot = await designShots(Math.round(px * THUMB_DISC))
  return shot ? composeThumb(shot.design, shot.simulated, px) : null
}

/** The design's disc face on, `px` square: as designed, and as solved and seen once the solve is done. */
async function designShots(px: number) {
  return viewportRef.value?.portraits(px, await solvedLook(position.value).catch(() => null)) ?? null
}

/** A saved design's two thumbnails, one disc each, made once its solve is done; a failure only leaves the old ones. */
async function keepThumb(dir: string) {
  try {
    const version = sceneVersion
    const q = position.value
    const turnDeg = q.spin ? 0 : q.phiDeg
    const lit = lightOf(scene.value, q)
    // As designed, at once: whatever comes after saving (closing, opening another) changes the view.
    const now = viewportRef.value?.portraits(THUMB_PX, null)
    if (!now) return
    // As seen: from the solve of this very design, already done or done soon; else it waits for the next save.
    const solved = solvedVersion === version ? weights.value : await Promise.race([settledWeights(), wait(SEEN_WAIT_MS).then(() => null)])
    const look = solved && tables.value && sceneVersion === version
      ? { weights: solved, tables: tables.value, innerRadiusMm: radii.value.inner, outerRadiusMm: radii.value.outer, turnDeg, ...lit, ...(sceneEyeOffset.value ? { eyeOffsetMm: sceneEyeOffset.value } : {}) }
      : null
    const seen = look ? viewportRef.value?.portraits(THUMB_PX, look)?.simulated : null
    await call('design_thumb_save', { dir, png: now.design.toDataURL('image/png'), seen: seen?.toDataURL('image/png') ?? null })
  } catch {
    // The design is saved; its pictures are only for the list of designs.
  }
}

/** A design just opened may have been changed outside the app: its thumbnails are made again once the view has drawn it, unless it is being changed already. */
async function refreshThumbs(dir: string) {
  await nextTick()
  await wait(THUMB_SETTLE_MS)
  if (designDir.value === dir && !dirty.value) thumbing = keepThumb(dir)
}
/** How long an opened design is given to draw its models and pictures, ms. */
const THUMB_SETTLE_MS = 600

/** How long a saved design's look is waited for, ms, while its solve finishes. */
const SEEN_WAIT_MS = 4000
const wait = (ms: number) => new Promise<void>((done) => setTimeout(done, ms))
/** The last save's thumbnails, being made. */
let thumbing: Promise<void> = Promise.resolve()
/** Before leaving a design just saved, or quitting: its thumbnails written, or a little patience spent. */
const thumbsWritten = () => Promise.race([thumbing, wait(3000)])

/** A thumbnail's side, px: the list shows it at 36, so this is sharp on any screen. */
const THUMB_PX = 128

const isDev = import.meta.env.DEV
/** Development: the current design's picture, large, written to the cache and shown in Finder. */
async function devThumb() {
  try {
    const png = await designThumb(1024)
    if (!png) return
    await revealPath(await call<string>('dev_image_save', { png }))
  } catch (e) {
    notifyError(String(e))
  }
}

async function commitSaveDesign(dir: string, rememberLocation?: string): Promise<boolean> {
  try {
    const sent = cloneScene(scene.value)
    const saved = validateScene(await call<HoloScene>('design_save', { dir, scene: sent }))
    // Only the paths change: they now point at the copies inside the folder.
    for (const q of scene.value.positions) {
      const sq = saved.positions.find((x) => x.id === q.id)
      if (!sq) continue
      // By id within the position: the save may have taken a while, and the design moved on. What
      // has another file since keeps that one.
      const paths = (p: HoloPosition) => new Map(Object.values(filesIn([p])).flat().map((f) => [f.id, f.path]))
      const [was, savedPath] = [paths(sent.positions.find((x) => x.id === q.id)!), paths(sq)]
      for (const f of Object.values(filesIn([q])).flat()) if (f.path === was.get(f.id)) f.path = savedPath.get(f.id) ?? f.path
    }
    // Read again if undoing brings it back: the save clears what the design no longer uses.
    const used = new Set(filesIn(scene.value.positions).pictures.map((f) => f.path))
    for (const path of Object.keys(pictures.value)) if (!used.has(path)) delete pictures.value[path]
    await ensureMeshesLoaded(sceneModels.value)
    designDir.value = dir
    if (rememberLocation) s.designLocation = rememberLocation
    markSaved()
    notifySuccess(t('holo.saved', { name: fileName(dir) }))
    thumbing = keepThumb(dir)
    const next = afterSave
    afterSave = null
    if (next) {
      await thumbsWritten()
      next()
    }
    return true
  } catch (e) {
    notifyError(String(e))
    return false
  }
}

/** Save into the design's folder, or open the save dialog when there is none yet or `asNew`. */
async function saveDesign(asNew = false) {
  if (!asNew && designDir.value) {
    await commitSaveDesign(designDir.value)
    return
  }
  await openSaveDialog(asNew)
}

async function openDesign() {
  const path = await pickDesign()
  if (path) await openDesignAt(path)
}

/** A design being read and drawn, step by step: its own file, each file it uses, and the view. */
const loading = ref<Loading | null>(null)
const opening = computed(() => !!loading.value)
async function whileOpening<T>(work: () => Promise<T>): Promise<T> {
  loading.value = { done: 0, total: 1 }
  try {
    return await work()
  } finally {
    loading.value = null
  }
}
const stepDone = () => {
  if (loading.value) loading.value.done++
}

/** The editor is up at once, and waits there for the design. */
async function openDesignAt(path: string) {
  if (opening.value) return
  const from = home.value
  await whileOpening(async () => {
    enterDesign()
    try {
      const opened = await call<{ scene: unknown; dir: string | null; thumbsCurrent?: boolean }>('design_open', { path })
      await applyLoadedScene(validateScene(opened.scene), opened.dir)
      notifySuccess(t('holo.opened', { name: fileName(opened.dir ?? path) }))
      if (opened.dir && !opened.thumbsCurrent && !missingFiles.value.length) void refreshThumbs(opened.dir)
    } catch (e) {
      home.value = from
      notifyError(String(e))
      void loadRecents()
    }
  })
}

const wizardOpen = ref(false)
/** The card the dialog opens on, when something asked for one. */
const wizardPick = ref<string | undefined>()

// The contributor disc asked for from elsewhere (App's thanks): the dialog opens on it.
watch(
  () => s.thanksOpen,
  (asked) => {
    if (!asked) return
    s.thanksOpen = false
    wizardPick.value = 'thanks'
    guardUnsaved(() => (wizardOpen.value = true))
  },
  { immediate: true },
)

/** A new design from the dialog, saved in its folder straight away. A template that cannot be read leaves the dialog open with why. */
async function startDesign(start: DesignStart, target: DesignTarget) {
  await whileOpening(() => loadStart(start))
  if (target.description) scene.value.description = target.description
  draftName.value = target.name
  // Saved first, so a folder that cannot be written keeps the dialog open.
  if (!(await commitSaveDesign(target.dir, target.location))) throw t('wizard.saveFailed')
  wizardOpen.value = false
  enterDesign()
}

async function loadStart(start: DesignStart) {
  const defaultSize: DiscSizeCm = s.preset ? sizeCm(s.preset) : 12
  if (start.kind === 'blank') {
    const fresh = emptyScene(defaultSize)
    fresh.lampMm = [...LAMP_HELD_MM] as Vec3
    fresh.distanceMm = DEFAULT_DISTANCE_MM
    await applyLoadedScene(fresh, null)
  } else if (start.kind === 'thanks') {
    const made = await thanksScene({ login: start.login, others: start.others, innerMm: radii.value.inner, outerMm: radii.value.outer, thanks: t('thanks.line'), lotusName: t('thanks.lotus'), leafName: t('thanks.leaf') })
    const validated = validateScene(JSON.parse(JSON.stringify(made)))
    validated.discSizeCm = defaultSize
    await applyLoadedScene(validated, null)
  } else {
    const opened = await call<{ scene: unknown }>('design_template_open', { name: start.name })
    await applyLoadedScene(validateScene(opened.scene), null)
  }
}

async function applyLoadedScene(loaded: HoloScene, dir: string | null) {
  // All at once: an animation alone can be 40 files. A picture or crop mask is there if it can be read.
  const read: Record<string, ArtworkAnalysis> = {}
  const unread: string[] = []
  const paths = [...new Set(filesIn(loaded.positions).pictures.map((f) => f.path))]
  const models = allModels(loaded)
  if (loading.value) loading.value = { done: 1, total: 2 + new Set(models.map((o) => o.path)).size + paths.length }
  const [missing] = await Promise.all([
    ensureMeshesLoaded(models, stepDone),
    mapLimit(paths, IMAGE_READ_CONCURRENCY, (path) => call<ArtworkAnalysis>('analyze_artwork', { imagePath: path }).then((a) => { read[path] = a }, () => { unread.push(path) }).then(stepDone)),
  ])
  missing.push(...unread)
  pictures.value = { ...pictures.value, ...read }
  const missingSet = new Set(missing)
  const positions = loaded.positions.map((q) => ({
    ...q,
    // An animation loses only the frames that are gone, be it the first.
    items: q.items.filter((i) => {
      if (!isPicture(i) || !isAnimation(i)) return !missingSet.has(i.path)
      const rows = frameRows(i)
      const kept = rows.filter((f) => !missingSet.has(f.path))
      if (kept.length && kept.length < rows.length) setFrames(i, kept)
      return kept.length > 0
    }),
    crops: q.crops.filter((c) => c.kind !== 'mask' || !missingSet.has(c.path)),
  }))
  missingFiles.value = missing.map((p) => fileName(p))
  // Everything else as it was read: only what cannot be found is left out.
  scene.value = { ...loaded, positions }
  begin()
  turnedBy.value = 0
  designDir.value = dir
  draftName.value = ''
  title.value?.cancel()
  clearHistory()
  markSaved()
  await nextTick()
  await Promise.race([viewportRef.value?.settled(), wait(DRAWN_WAIT_MS)])
  stepDone()
}
/** How long an opened design's first drawing is waited for, ms: a window out of sight draws nothing. */
const DRAWN_WAIT_MS = 3000


// ---- Drag & drop (HTML5 + Tauri native file drop) ----
const MODEL_EXT_RE = /\.(obj|glb|gltf)$/i
const IMAGE_EXT_RE = /\.(png|jpe?g|webp|bmp|tiff?)$/i
/** Dropped files go in as models, pictures or a video by their extensions, the pictures together; anything else is ignored. */
async function addDropped(files: { path: string; name?: string }[]) {
  // A drop is the system's, not the page's: the tour's shade does not stop it.
  if (tutorialSession.value && tutorialSession.value.step.id !== 'add') return
  if (imagesAsk.value) return
  for (const f of files) {
    if (MODEL_EXT_RE.test(f.path)) await addModelPath(f.path, f.name)
    else if (isPluginImporterPath(f.path)) await importViaPlugin(f.path)
  }
  const images = files.map((f) => f.path).filter((p) => IMAGE_EXT_RE.test(p)).sort(byName)
  if (images.length) await addImagePaths(images)
  const video = files.find((f) => VIDEO_EXT_RE.test(f.path))
  if (video) openVideoDialog(video.path)
}
function onDragOver(e: DragEvent) {
  if (e.dataTransfer?.types.includes('Files')) dropHover.value = true
}
function onDragLeave(e: DragEvent) {
  if (e.currentTarget === e.target) dropHover.value = false
}
async function onDrop(e: DragEvent) {
  dropHover.value = false
  if (home.value || opening.value) return
  const files = Array.from(e.dataTransfer?.files ?? [])
  await addDropped(files.map((f) => ({ path: (f as File & { path?: string }).path ?? f.name, name: fileBaseName(f.name) })))
}

let unlistenTauriDrop: (() => void) | null = null
async function setupTauriFileDrop() {
  if (!('__TAURI_INTERNALS__' in window)) return
  try {
    const { getCurrentWebview } = await import('@tauri-apps/api/webview')
    unlistenTauriDrop = await getCurrentWebview().onDragDropEvent((ev) => {
      if (s.view !== 'holo' || home.value || opening.value) return
      if (ev.payload.type === 'enter' || ev.payload.type === 'over') {
        dropHover.value = true
      } else if (ev.payload.type === 'leave') {
        dropHover.value = false
      } else if (ev.payload.type === 'drop') {
        dropHover.value = false
        void addDropped(ev.payload.paths.map((path) => ({ path })))
      }
    })
  } catch {
    // Webview drop API unavailable; HTML5 fallback remains active.
  }
}

// ---- Preview & Burn pipeline ----
const KNOWN_SCENE_KEYS = new Set([
  'version',
  'discSizeCm',
  'positions',
  'lampMm',
  'distanceMm',
  'data',
  'description',
  'volumeLabel',
  'deadZoneCarriers',
])

function extraSceneOptions(): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  for (const [k, v] of Object.entries(scene.value as unknown as Record<string, unknown>)) {
    if (!KNOWN_SCENE_KEYS.has(k) && v !== undefined && v !== null) out[k] = clonePlain(v)
  }
  return out
}

const sceneOptions = () => ({
  ...extraSceneOptions(),
  distanceMm: scene.value.distanceMm ?? DEFAULT_DISTANCE_MM,
  chromaWeight: opts.chromaWeight,
  exposure: opts.exposure,
  grid: GRID,
})

/**
 * Looks at every 8th, 4th, 2nd cell of the full grid, then every cell, as a map loads: each
 * coarse look's cells are the full grid's own, so the finer ones solve only what is new.
 */
const LOOK_STRIDES = [8, 4, 2, 1]
/** A coarse look shows only once the change has taken this long, so a quick one is not seen blurred first. */
const COARSE_AFTER_MS = 100
/** A cell of 0.23 mm, about the length of disc one sync frame takes: finer shows nothing more. */
const GRID = 512
let sceneVersion = 0
let solvedVersion = -1
let solving = false
/** Why the last solve failed; empty when it did not. */
let solveError = ''

/** Solves the scene as it is now, coarse first; a change on the way starts over. */
async function solveScene() {
  if (solving) return
  solving = true
  solveError = ''
  try {
    while (solvedVersion !== sceneVersion) {
      const version = sceneVersion
      // Nothing to solve: what the last scene left must not stay.
      if (!visibleObjects.value.length && !scenePictures.value.length) {
        weights.value = null
        solvedVersion = version
        break
      }
      const request = { scene: cloneScene(scene.value), options: sceneOptions(), preset: previewPreset(s.preset, designSize.value) }
      previewBusy.value = true
      const deadZoneCarriers = !!request.scene.deadZoneCarriers
      const key = `${request.preset.id} ${request.preset.channelBitLengthNm} ${request.preset.basePitchUm} ${deadZoneCarriers}`
      let fresh = tablesFor === key ? null : await call<ArrayBuffer>('holo_response_tables', { preset: request.preset, deadZoneCarriers })
      // The tables change with the weights solved for them: what is shown until then needs its own.
      const show = (solved: ArrayBuffer) => {
        if (fresh) [tables.value, tablesFor, fresh] = [fresh, key, null]
        weights.value = solved
      }
      const began = performance.now()
      for (const stride of LOOK_STRIDES) {
        const options = { ...request.options, stride }
        const solved = await call<ArrayBuffer>('holo_scene_weights', { ...request, options, tone: carveTone() })
        if (version !== sceneVersion) break
        if (stride === 1) {
          show(solved)
          solvedVersion = version
        } else if (!weights.value || performance.now() - began >= COARSE_AFTER_MS) {
          show(solved)
        }
      }
    }
  } catch (e) {
    solvedVersion = sceneVersion
    solveError = String(e)
    notifyError(solveError)
  } finally {
    solving = false
    previewBusy.value = false
  }
}

/** Something that is burned changed. Worked out in the background too, so the preview is ready. */
function sceneChanged() {
  sceneVersion++
  clearTimeout(previewTimer)
  previewTimer = window.setTimeout(() => void solveScene(), tab.value === 'preview' ? 120 : 500)
}

/** What the disc is made from, read once when asked: burning and exporting make the same image. */
function discImage() {
  const preset = s.preset!
  const sceneSnapshot = cloneScene(scene.value)
  const sceneOpts = sceneOptions()
  // Flat pictures show in any light; a disc of nothing else needs no viewing guide.
  const tone = carveTone()
  const guidePos = positionModels.value.some((o) => o.visible)
    ? position.value
    : sceneSnapshot.positions.find((q) => q.items.some((o) => isModel(o) && o.visible)) ?? null
  const sectors = discImageFor(s.drive, preset)
  // Counted now, worded when shown, so a change of language reaches the burn page.
  const models = visibleObjects.value.length
  const pictures = scenePictures.value.length
  const note = () => (models ? t('holo.burnNoteModels', { n: models }) : t('holo.burnNoteImages', { n: pictures }))
  const build = async (path: string, ctx: StepContext) => {
    ctx.report(5, () => t('holo.previewSolve'))
    await call('holo_build_scene_iso', { preset, scene: sceneSnapshot, options: sceneOpts, tone, outputIsoPath: path, discImage: sectors })
  }
  return { guidePos, note, build }
}

// ---- External Bridge automation ----
const KNOWN_BRIDGE_IMPORT_KEYS = new Set([
  'kind',
  'path',
  'dir',
  'frames',
  'name',
  'colour',
  'tiltDeg',
  'exposure',
  'analysis',
  'sourceKey',
  'liveUpdate',
  'focusWindow',
  'motion',
  'mode',
  'positionMm',
  'rotationDeg',
  'scaleMm',
  'firstAnalysis',
])

function extractExtraKeys(raw: Record<string, unknown>, known: Set<string>): Record<string, unknown> {
  const extra: Record<string, unknown> = {}
  for (const [k, v] of Object.entries(raw)) {
    if (!known.has(k) && v !== undefined && v !== null) extra[k] = v
  }
  return extra
}

function applyExtraPatch(target: Record<string, unknown>, raw: Record<string, unknown>, known: Set<string>) {
  for (const [k, v] of Object.entries(raw)) {
    if (known.has(k)) continue
    if (v === null) delete target[k]
    else if (v !== undefined) target[k] = clonePlain(v)
  }
}

function ensureOpenSceneForAutomation(discSizeCm?: DiscSizeCm, name?: string) {
  if (!home.value) return
  const defaultSize: DiscSizeCm = discSizeCm ?? (s.preset && s.preset.media !== 'cd' ? sizeCm(s.preset) : 12)
  const fresh = emptyScene(defaultSize)
  fresh.lampMm = [...LAMP_HELD_MM] as Vec3
  fresh.distanceMm = DEFAULT_DISTANCE_MM
  scene.value = fresh
  selectGroup(fresh.positions[0].id)
  turnedBy.value = 0
  designDir.value = null
  draftName.value = name ?? ''
  missingFiles.value = []
  clearHistory()
  markSaved()
  enterDesign()
}

function findBySourceKey<K extends HoloItem['kind']>(
  kind: K,
  sourceKey: string | undefined,
): { pos: HoloPosition; item: Extract<HoloItem, { kind: K }> } | null {
  if (!sourceKey) return null
  for (const pos of scene.value.positions) {
    for (const item of pos.items) {
      if (item.kind === kind && (item as unknown as Record<string, unknown>).sourceKey === sourceKey) {
        return { pos, item: item as Extract<HoloItem, { kind: K }> }
      }
    }
  }
  return null
}

function evictUnusedModelCache(oldPath: string) {
  if (!sceneModels.value.some((m) => m.path === oldPath)) {
    meshCache.delete(oldPath)
  }
}

function evictUnusedPictureCache(oldPath: string) {
  const stillUsed = filesIn(scene.value.positions).pictures.some((p) => p.path === oldPath)
  if (!stillUsed) {
    delete pictures.value[oldPath]
  }
}

async function addAnimationFrames(
  rawFrames: string[],
  optsArg?: {
    name?: string
    colour?: boolean
    tiltDeg?: number
    exposure?: number
    firstAnalysis?: ArtworkAnalysis
    sourceKey?: string
    [key: string]: unknown
  },
) {
  const frames = rawFrames.filter((f) => typeof f === 'string' && f.trim().length > 0).slice(0, MAX_ANIMATION_FRAMES)
  if (!frames.length) return
  try {
    const first = frames[0]
    const a0 = optsArg?.firstAnalysis ?? pictures.value[first] ?? (await call<ArtworkAnalysis>('analyze_artwork', { imagePath: first }))
    pictures.value[first] = a0
    const tailReads = await mapLimit(
      frames.slice(1),
      IMAGE_READ_CONCURRENCY,
      async (f) => {
        const a = pictures.value[f] ?? (await call<ArtworkAnalysis>('analyze_artwork', { imagePath: f }))
        pictures.value[f] = a
        return { path: f, a }
      },
    )
    pushHistory()
    const fill = !position.value.items.some(isPicture)
    const base = makeLayer(first, a0, fill)
    const rest: Layer[] = tailReads.map(({ path, a }) => makeLayer(path, a, fill))
    const extra = optsArg ? extractExtraKeys(optsArg, KNOWN_BRIDGE_IMPORT_KEYS) : {}
    const animated: HoloImage = {
      ...extra,
      ...base,
      invert: false,
      kind: 'picture',
      name: optsArg?.name || (frames.length > 1 ? `${fileBaseName(first)} (${frames.length}f)` : base.name),
      colour: optsArg?.colour ?? true,
      ...(typeof optsArg?.exposure === 'number' && Number.isFinite(optsArg.exposure)
        ? { exposure: Math.min(1.5, Math.max(0.3, optsArg.exposure)) }
        : {}),
      ...(rest.length ? { frames: rest, frameId: crypto.randomUUID() } : {}),
      ...(typeof optsArg?.tiltDeg === 'number' && Number.isFinite(optsArg.tiltDeg)
        ? { tiltDeg: Math.min(30, Math.max(1, optsArg.tiltDeg)) }
        : rest.length
          ? { tiltDeg: 5 }
          : {}),
      ...(optsArg?.sourceKey ? { sourceKey: optsArg.sourceKey } : {}),
    }
    position.value.items.unshift(animated)
    previewT.value = 0
    selectItems([animated.id])
    if (rest.length) expandedId.value = animated.id
    openPositionPart('contents')
    tab.value = 'edit'
  } catch (e) {
    notifyError(String(e))
  }
}

function buildMotionPatch(raw: Record<string, unknown>): HoloMotion {
  const preset = typeof raw.preset === 'string' ? raw.preset : 'none'
  if (preset !== 'custom' && !Array.isArray(raw.matrix)) {
    const vars: MotionVar[] = []
    if (typeof raw.angle === 'number' && Number.isFinite(raw.angle)) vars.push({ name: 'angle', value: raw.angle })
    if (typeof raw.distance === 'number' && Number.isFinite(raw.distance)) vars.push({ name: 'distance', value: raw.distance })
    if (typeof raw.start === 'number' && Number.isFinite(raw.start)) vars.push({ name: 'start', value: raw.start })
    if (Array.isArray(raw.vars)) {
      for (const v of raw.vars) {
        const x = v as Record<string, unknown> | null
        if (x && typeof x.name === 'string' && VAR_NAME.test(x.name) && typeof x.value === 'number' && Number.isFinite(x.value)) {
          if (!vars.some((e) => e.name === x.name)) vars.push({ name: x.name, value: x.value })
        }
      }
    }
    const built = makeMotion(preset, [], vars)
    if (built) return built
  }
  const matrix =
    Array.isArray(raw.matrix) && raw.matrix.length === 16 && raw.matrix.every((v) => typeof v === 'string')
      ? [...(raw.matrix as string[])]
      : [...IDENTITY_MATRIX_STRINGS]
  const vars: MotionVar[] = Array.isArray(raw.vars)
    ? (raw.vars as unknown[]).flatMap((v) => {
        const x = v as Record<string, unknown> | null
        return x && typeof x.name === 'string' && VAR_NAME.test(x.name) && typeof x.value === 'number' && Number.isFinite(x.value)
          ? [{ name: x.name, value: x.value }]
          : []
      })
    : []
  return readMotion(preset, matrix, vars) ?? defaultMotion()
}

async function handleBridgeImport(payload: BridgeImportPayload) {
  ensureOpenSceneForAutomation()
  const isLive = !!payload.liveUpdate && !!payload.sourceKey
  const rawPayload = payload as unknown as Record<string, unknown>
  const extraFields = extractExtraKeys(rawPayload, KNOWN_BRIDGE_IMPORT_KEYS)

  if (payload.kind === 'model') {
    const linked = isLive ? findBySourceKey('model', payload.sourceKey) : null
    if (linked) {
      loadingMesh.value = true
      loadError.value = ''
      try {
        await loadMeshForPath(payload.path)
        const oldPath = linked.item.path
        linked.item.path = payload.path
        if (payload.motion && typeof payload.motion === 'object') {
          linked.item.motion = buildMotionPatch(payload.motion)
        }
        applyExtraPatch(linked.item as unknown as Record<string, unknown>, rawPayload, KNOWN_BRIDGE_IMPORT_KEYS)
        if (oldPath !== payload.path) evictUnusedModelCache(oldPath)
      } catch (e) {
        const msg = String(e)
        loadError.value = msg
        if (!payload.liveUpdate) notifyError(msg)
      } finally {
        loadingMesh.value = false
      }
      return
    }

    if (position.value.spin) {
      const nonSpin = scene.value.positions.find((q) => !q.spin)
      if (nonSpin) {
        showGroup(nonSpin.id)
      } else {
        const q = makePosition(freePhi(scene.value.positions))
        scene.value.positions.push(q)
        selectGroup(q.id)
      }
    }
    loadingMesh.value = true
    loadError.value = ''
    try {
      await loadMeshForPath(payload.path)
      pushHistory()
      const place = defaultObjectPlacement(s.preset, positionModels.value.length, designSize.value)
      const obj: HoloSceneObject = {
        ...extraFields,
        kind: 'model',
        id: makeObjectId(),
        path: payload.path,
        name: payload.name || fileBaseName(payload.path),
        visible: true,
        style: defaultInkStyle(),
        motion: payload.motion ? buildMotionPatch(payload.motion) : defaultMotion(),
        mode: payload.mode === 'transform' ? 'transform' : 'real',
        parallax: DEFAULT_PARALLAX,
        tiltDeg: typeof payload.tiltDeg === 'number' && Number.isFinite(payload.tiltDeg) ? Math.min(30, Math.max(0, payload.tiltDeg)) : 0,
        ...(payload.sourceKey ? { sourceKey: payload.sourceKey } : {}),
        positionMm: payload.positionMm ?? place.positionMm,
        rotationDeg: payload.rotationDeg ?? place.rotationDeg,
        scaleMm: payload.scaleMm ?? place.scaleMm,
      }
      position.value.items.unshift(obj)
      selectItems([obj.id])
      openPositionPart('contents')
      tab.value = 'edit'
    } catch (e) {
      const msg = String(e)
      loadError.value = msg
      notifyError(msg)
    } finally {
      loadingMesh.value = false
    }
    return
  }

  if (payload.kind === 'picture') {
    try {
      const analysisPayload = rawPayload.analysis as ArtworkAnalysis | undefined
      const a = analysisPayload ?? (await call<ArtworkAnalysis>('analyze_artwork', { imagePath: payload.path }))
      pictures.value[payload.path] = a
      const linked = isLive ? findBySourceKey('picture', payload.sourceKey) : null
      if (linked) {
        const oldPath = linked.item.path
        linked.item.path = payload.path
        linked.item.width = a.width
        linked.item.height = a.height
        if (typeof payload.colour === 'boolean') linked.item.colour = payload.colour
        if (typeof payload.exposure === 'number' && Number.isFinite(payload.exposure)) {
          linked.item.exposure = Math.min(1.5, Math.max(0.3, payload.exposure))
        }
        applyExtraPatch(linked.item as unknown as Record<string, unknown>, rawPayload, KNOWN_BRIDGE_IMPORT_KEYS)
        if (oldPath !== payload.path) evictUnusedPictureCache(oldPath)
        return
      }
      pushHistory()
      const l = makeLayer(payload.path, a, !position.value.items.some(isPicture))
      if (payload.name) l.name = payload.name
      position.value.items.unshift({
        ...extraFields,
        ...l,
        invert: false,
        kind: 'picture',
        colour: payload.colour ?? true,
        ...(typeof payload.exposure === 'number' && Number.isFinite(payload.exposure)
          ? { exposure: Math.min(1.5, Math.max(0.3, payload.exposure)) }
          : {}),
        ...(payload.sourceKey ? { sourceKey: payload.sourceKey } : {}),
      })
      selectItems([l.id])
      openPositionPart('contents')
      tab.value = 'edit'
    } catch (e) {
      if (!payload.liveUpdate) notifyError(String(e))
    }
    return
  }

  if (payload.kind === 'sequence') {
    const frames = payload.frames.filter((f) => typeof f === 'string' && f.trim().length > 0).slice(0, MAX_ANIMATION_FRAMES)
    if (!frames.length) return
    const analysisPayload = rawPayload.analysis as ArtworkAnalysis | undefined
    const linked = isLive ? findBySourceKey('picture', payload.sourceKey) : null
    if (linked) {
      try {
        const oldRows = frameRows(linked.item)
        const oldPaths = oldRows.map((r) => r.path)
        const analyses = await mapLimit(
          frames,
          IMAGE_READ_CONCURRENCY,
          async (f, idx) => {
            const a = (idx === 0 ? analysisPayload : undefined) ?? pictures.value[f] ?? (await call<ArtworkAnalysis>('analyze_artwork', { imagePath: f }))
            pictures.value[f] = a
            return { path: f, a }
          },
        )
        const fallbackTemplate = oldRows[0] ?? makeLayer(frames[0], analyses[0].a, !position.value.items.some(isPicture))
        const nextRows: Layer[] = analyses.map(({ path, a }, idx) => {
          const prev = oldRows[idx] ?? fallbackTemplate
          return {
            ...prev,
            id: oldRows[idx]?.id ?? crypto.randomUUID(),
            path,
            name: fileName(path),
            width: a.width,
            height: a.height,
          }
        })
        setFrames(linked.item, nextRows)
        if (typeof payload.colour === 'boolean') linked.item.colour = payload.colour
        if (typeof payload.tiltDeg === 'number' && Number.isFinite(payload.tiltDeg)) {
          linked.item.tiltDeg = Math.min(30, Math.max(1, payload.tiltDeg))
        }
        if (typeof payload.exposure === 'number' && Number.isFinite(payload.exposure)) {
          linked.item.exposure = Math.min(1.5, Math.max(0.3, payload.exposure))
        }
        applyExtraPatch(linked.item as unknown as Record<string, unknown>, rawPayload, KNOWN_BRIDGE_IMPORT_KEYS)
        for (const oldP of oldPaths) {
          if (!frames.includes(oldP)) evictUnusedPictureCache(oldP)
        }
      } catch (e) {
        if (!payload.liveUpdate) notifyError(String(e))
      }
      return
    }

    await addAnimationFrames(frames, {
      ...extraFields,
      name: payload.name,
      colour: payload.colour,
      tiltDeg: payload.tiltDeg,
      exposure: payload.exposure,
      firstAnalysis: analysisPayload,
      sourceKey: payload.sourceKey,
    })
  }
}

function locateItem(id: string): { pos: HoloPosition; idx: number; item: HoloItem } | null {
  for (const pos of scene.value.positions) {
    const idx = pos.items.findIndex((i) => i.id === id)
    if (idx >= 0) return { pos, idx, item: pos.items[idx] }
  }
  return null
}

function moveItemToPosition(loc: { pos: HoloPosition; idx: number; item: HoloItem }, targetPosId?: string, index?: number) {
  const dest = targetPosId ? scene.value.positions.find((q) => q.id === targetPosId) : loc.pos
  if (!dest) return
  if (dest.spin && loc.item.kind === 'model') return
  const [moved] = loc.pos.items.splice(loc.idx, 1)
  const insertAt =
    typeof index === 'number' && Number.isFinite(index)
      ? Math.max(0, Math.min(dest.items.length, Math.round(index)))
      : dest.id === loc.pos.id
        ? Math.max(0, Math.min(dest.items.length, loc.idx))
        : 0
  dest.items.splice(insertAt, 0, moved)
}

const KNOWN_LIGHTING_CMD_KEYS = new Set([
  'op',
  'name',
  'focusWindow',
  'lampMm',
  'distanceMm',
  'chromaWeight',
  'exposure',
  'lampPreset',
  'discSizeCm',
  'description',
  'volumeLabel',
  'deadZoneCarriers',
  'presetId',
  'burnSafety',
  'dataArea',
  'previewTab',
  'previewT',
  'lookTurn',
])

const KNOWN_ITEM_PATCH_KEYS = new Set([
  'name',
  'visible',
  'positionMm',
  'rotationDeg',
  'scaleMm',
  'mode',
  'parallax',
  'tiltDeg',
  'colour',
  'style',
  'motion',
  'x',
  'y',
  'size',
  'stretchX',
  'stretchY',
  'contrast',
  'brightness',
  'repeatDensity',
  'repeatAngle',
  'repeatStagger',
  'invert',
  'pixelated',
  'repeat',
  'ring',
  'ringInner',
  'ringCopies',
  'ringSpanDeg',
  'ringFill',
  'ringMirror',
  'ringInward',
  'ringCcw',
  'frames',
  'exposure',
  'positionId',
  'index',
])

function applyLightingCommand(cmd: Record<string, unknown>) {
  if (Array.isArray(cmd.lampMm) && cmd.lampMm.length === 3 && cmd.lampMm.every((n) => typeof n === 'number' && Number.isFinite(n))) {
    light.global.setLight({ lampMm: [...cmd.lampMm] as Vec3 })
  }
  if (typeof cmd.distanceMm === 'number' && Number.isFinite(cmd.distanceMm)) {
    light.global.setDistance(Math.round(Math.min(1200, Math.max(120, cmd.distanceMm))))
  }
  if (typeof cmd.chromaWeight === 'number' && Number.isFinite(cmd.chromaWeight)) {
    opts.chromaWeight = Math.min(10, Math.max(0, cmd.chromaWeight))
  }
  if (typeof cmd.exposure === 'number' && Number.isFinite(cmd.exposure)) {
    opts.exposure = Math.min(3, Math.max(0.05, cmd.exposure))
  }
  applyExtraPatch(scene.value as unknown as Record<string, unknown>, cmd, KNOWN_LIGHTING_CMD_KEYS)
}

async function handleSceneCommand(cmd: BridgeSceneCommand) {
  if (cmd.op === 'open_design') {
    await openDesignAt(String(cmd.path))
    return
  }

  if (cmd.op === 'new_design') {
    const size: DiscSizeCm = cmd.discSizeCm === 8 ? 8 : 12
    const fresh = emptyScene(size)
    fresh.lampMm = [...LAMP_HELD_MM] as Vec3
    fresh.distanceMm = DEFAULT_DISTANCE_MM
    scene.value = fresh
    selectGroup(fresh.positions[0].id)
    turnedBy.value = 0
    designDir.value = null
    draftName.value = typeof cmd.name === 'string' ? cmd.name : ''
    missingFiles.value = []
    clearHistory()
    markSaved()
    enterDesign()
    return
  }

  if (home.value) ensureOpenSceneForAutomation()

  if (cmd.op === 'save_design') {
    const dir = typeof cmd.dir === 'string' && cmd.dir.trim() ? cmd.dir.trim() : null
    if (dir) {
      await commitSaveDesign(dir)
    } else if (designDir.value) {
      await commitSaveDesign(designDir.value)
    } else {
      await saveDesign(false)
    }
    return
  }

  if (cmd.op === 'set_params') {
    pushHistory()
    if (typeof cmd.lampPreset === 'string' && cmd.lampPreset in LAMP_PRESETS) {
      light.global.setPreset(cmd.lampPreset as LampPresetId)
    }
    applyLightingCommand(cmd)
    if (cmd.discSizeCm === 8 || cmd.discSizeCm === 12) {
      scene.value.discSizeCm = cmd.discSizeCm
    }
    if (typeof cmd.name === 'string') {
      draftName.value = cmd.name
    }
    if (typeof cmd.description === 'string') {
      scene.value.description = cmd.description.trim() || undefined
    }
    if (typeof cmd.volumeLabel === 'string') {
      const v = asVolumeLabel(cmd.volumeLabel)
      if (v) scene.value.volumeLabel = v
      else delete scene.value.volumeLabel
    }
    if (typeof cmd.deadZoneCarriers === 'boolean') {
      if (cmd.deadZoneCarriers) scene.value.deadZoneCarriers = true
      else delete scene.value.deadZoneCarriers
    }
    if (typeof cmd.presetId === 'string' && s.presets.some((p) => p.id === cmd.presetId)) {
      s.presetId = cmd.presetId
    }
    if (cmd.burnSafety && typeof cmd.burnSafety === 'object') {
      const bs = cmd.burnSafety as Record<string, unknown>
      if (typeof bs.servoSafeDither === 'boolean') s.config.servoSafeDither = bs.servoSafeDither
      if (typeof bs.maxDarkDutyCycle === 'number' && Number.isFinite(bs.maxDarkDutyCycle)) {
        s.config.maxDarkDutyCycle = Math.min(0.85, Math.max(0.5, Math.round(bs.maxDarkDutyCycle * 100) / 100))
      }
    }
    if (cmd.dataArea && typeof cmd.dataArea === 'object') {
      const da = cmd.dataArea as Record<string, unknown>
      const sources = Array.isArray(da.sources)
        ? da.sources.filter((x): x is string => typeof x === 'string' && x.trim().length > 0).map((path) => ({ path }))
        : scene.value.data?.sources ?? []
      const outerMm = da.outerMm === null ? undefined : typeof da.outerMm === 'number' && Number.isFinite(da.outerMm) ? da.outerMm : scene.value.data?.outerMm
      scene.value.data = sources.length || outerMm != null ? { sources, ...(outerMm != null ? { outerMm } : {}) } : undefined
    }
    if (cmd.previewTab === 'scene' || cmd.previewTab === 'edit') tab.value = 'edit'
    else if (cmd.previewTab === 'preview') tab.value = 'preview'
    if (typeof cmd.previewT === 'number' && Number.isFinite(cmd.previewT)) {
      previewT.value = Math.min(1, Math.max(0, cmd.previewT))
    }
    if (typeof cmd.lookTurn === 'number' && Number.isFinite(cmd.lookTurn)) {
      lookTurn.value = cmd.lookTurn
    }
    return
  }

  if (cmd.op === 'manage_position') {
    const action = cmd.action
    if (action === 'select') {
      const target = typeof cmd.id === 'string' ? scene.value.positions.find((q) => q.id === cmd.id) : null
      if (target) {
        showGroup(target.id)
        turnedBy.value = 0
      }
      return
    }
    if (action === 'add') {
      if (scene.value.positions.length >= MAX_POSITIONS) return
      pushHistory()
      const phi = typeof cmd.phiDeg === 'number' && Number.isFinite(cmd.phiDeg) ? wrapDeg(cmd.phiDeg) : freePhi(scene.value.positions)
      const q = makePosition(cmd.spin === true ? 0 : phi)
      if (typeof cmd.name === 'string') q.name = cmd.name
      if (typeof cmd.neutral === 'number' && Number.isFinite(cmd.neutral)) q.neutral = Math.max(0, cmd.neutral)
      if (cmd.spin === true) q.spin = true
      if (Array.isArray(cmd.lampMm) && cmd.lampMm.length === 3 && cmd.lampMm.every((n) => typeof n === 'number' && Number.isFinite(n))) {
        q.lampMm = [...cmd.lampMm] as Vec3
      }
      if (typeof cmd.distanceMm === 'number' && Number.isFinite(cmd.distanceMm)) {
        q.distanceMm = Math.round(Math.min(600, Math.max(150, cmd.distanceMm)))
      }
      const idx =
        typeof cmd.index === 'number' && Number.isFinite(cmd.index)
          ? Math.max(0, Math.min(scene.value.positions.length, Math.round(cmd.index)))
          : scene.value.positions.length
      scene.value.positions.splice(idx, 0, q)
      selectGroup(q.id)
      turnedBy.value = 0
      return
    }
    if (action === 'duplicate') {
      if (scene.value.positions.length >= MAX_POSITIONS) return
      const src = (typeof cmd.id === 'string' ? scene.value.positions.find((q) => q.id === cmd.id) : null) ?? position.value
      pushHistory()
      const copy: HoloPosition = JSON.parse(JSON.stringify(src))
      copy.id = makeObjectId()
      copy.name = typeof cmd.name === 'string' ? cmd.name : src.name ? `${src.name} copy` : ''
      if (typeof cmd.phiDeg === 'number' && Number.isFinite(cmd.phiDeg)) {
        copy.phiDeg = copy.spin ? 0 : wrapDeg(cmd.phiDeg)
      } else if (!copy.spin) {
        copy.phiDeg = freePhi(scene.value.positions)
      }
      copy.crops = copy.crops.map((c) => cloneCrop(c, true))
      copy.items = copy.items.map(itemUnderNewIds)
      const at = scene.value.positions.indexOf(src)
      scene.value.positions.splice(at + 1, 0, copy)
      selectGroup(copy.id)
      turnedBy.value = 0
      return
    }
    if (action === 'update') {
      const target = (typeof cmd.id === 'string' ? scene.value.positions.find((q) => q.id === cmd.id) : null) ?? position.value
      pushHistory()
      if (typeof cmd.name === 'string') target.name = cmd.name
      if (typeof cmd.spin === 'boolean') {
        if (cmd.spin) {
          if (!target.items.some((i) => i.kind === 'model')) {
            target.spin = true
            target.phiDeg = 0
          }
        } else {
          delete target.spin
        }
      }
      if (typeof cmd.phiDeg === 'number' && Number.isFinite(cmd.phiDeg) && !target.spin) {
        target.phiDeg = wrapDeg(cmd.phiDeg)
        if (target.id === position.value.id) turnedBy.value = 0
      }
      if (cmd.neutral === null) {
        delete target.neutral
      } else if (typeof cmd.neutral === 'number' && Number.isFinite(cmd.neutral)) {
        target.neutral = Math.max(0, cmd.neutral)
      }
      if (cmd.lampMm === null) {
        delete target.lampMm
        delete target.distanceMm
      } else if (Array.isArray(cmd.lampMm) && cmd.lampMm.length === 3 && cmd.lampMm.every((n) => typeof n === 'number' && Number.isFinite(n))) {
        target.lampMm = [...cmd.lampMm] as Vec3
      }
      if (typeof cmd.distanceMm === 'number' && Number.isFinite(cmd.distanceMm) && target.lampMm) {
        target.distanceMm = Math.round(Math.min(600, Math.max(150, cmd.distanceMm)))
      }
      return
    }
    if (action === 'remove') {
      if (scene.value.positions.length < 2) return
      const target = (typeof cmd.id === 'string' ? scene.value.positions.find((q) => q.id === cmd.id) : null) ?? position.value
      const at = scene.value.positions.indexOf(target)
      pushHistory()
      scene.value.positions = scene.value.positions.filter((q) => q.id !== target.id)
      if (position.value.id === target.id) {
        selectGroup(scene.value.positions[Math.max(0, at - 1)].id)
        turnedBy.value = 0
      }
      return
    }
    if (action === 'reorder') {
      const target = typeof cmd.id === 'string' ? scene.value.positions.find((q) => q.id === cmd.id) : position.value
      if (!target || typeof cmd.index !== 'number' || !Number.isFinite(cmd.index)) return
      const from = scene.value.positions.indexOf(target)
      if (from < 0) return
      pushHistory()
      scene.value.positions.splice(from, 1)
      const to = Math.max(0, Math.min(scene.value.positions.length, Math.round(cmd.index)))
      scene.value.positions.splice(to, 0, target)
      return
    }
    return
  }

  if (cmd.op === 'manage_crop') {
    const targetPos = (typeof cmd.positionId === 'string' ? scene.value.positions.find((q) => q.id === cmd.positionId) : null) ?? position.value
    const action = cmd.action
    const applyCropPatch = (crop: HoloCrop, src: Record<string, unknown>) => {
      if (typeof src.name === 'string') crop.name = src.name
      if (typeof src.visible === 'boolean') crop.visible = src.visible
      if (typeof src.mode === 'string' && (CROP_MODES as readonly string[]).includes(src.mode)) crop.mode = src.mode as HoloCrop['mode']
      if (crop.kind === 'sector') {
        if (typeof src.side === 'string' && (CROP_SIDES as readonly string[]).includes(src.side)) crop.side = src.side as CropSide
        if (typeof src.deg === 'number' && Number.isFinite(src.deg)) {
          crop.deg = Math.min(crop.side === 'both' ? 90 : 180, Math.max(5, src.deg))
        }
        if (typeof src.offsetDeg === 'number' && Number.isFinite(src.offsetDeg)) {
          crop.offsetDeg = Math.min(MAX_CROP_OFFSET_DEG, Math.max(-MAX_CROP_OFFSET_DEG, src.offsetDeg))
        }
      } else {
        for (const k of ['x', 'y', 'size', 'stretchX', 'stretchY', 'rotationDeg'] as const) {
          if (typeof src[k] === 'number' && Number.isFinite(src[k])) crop[k] = src[k] as number
        }
        if (crop.kind === 'polygon' && typeof src.sides === 'number' && Number.isFinite(src.sides)) {
          crop.sides = Math.min(12, Math.max(3, Math.round(src.sides)))
        }
        if (crop.kind === 'mask' && (src.channel === 'luma' || src.channel === 'alpha')) {
          crop.channel = src.channel
        }
      }
    }

    if (action === 'clear') {
      pushHistory()
      targetPos.crops = []
      if (targetPos.id === position.value.id) leaveCrop()
      return
    }
    if (action === 'add') {
      const kind = typeof cmd.kind === 'string' ? cmd.kind : 'sector'
      let created: HoloCrop
      if (kind === 'circle') {
        created = makeCircleCrop()
      } else if (kind === 'polygon') {
        created = makePolygonCrop(typeof cmd.sides === 'number' ? cmd.sides : 6)
      } else if (kind === 'mask' && typeof cmd.path === 'string' && cmd.path.trim()) {
        const a = pictures.value[cmd.path] ?? (await call<ArtworkAnalysis>('analyze_artwork', { imagePath: cmd.path }))
        pictures.value[cmd.path] = a
        created = makeMaskCrop(cmd.path, a)
      } else {
        const side: CropSide = cmd.side === 'up' || cmd.side === 'down' || cmd.side === 'both' ? cmd.side : 'both'
        const deg = typeof cmd.deg === 'number' && Number.isFinite(cmd.deg) ? cmd.deg : DEFAULT_CROP_DEG
        const offsetDeg = typeof cmd.offsetDeg === 'number' && Number.isFinite(cmd.offsetDeg) ? cmd.offsetDeg : 0
        created = makeSectorCrop(deg, side, offsetDeg)
      }
      applyCropPatch(created, cmd as Record<string, unknown>)
      pushHistory()
      const idx =
        typeof cmd.index === 'number' && Number.isFinite(cmd.index)
          ? Math.max(0, Math.min(targetPos.crops.length, Math.round(cmd.index)))
          : targetPos.crops.length
      targetPos.crops.splice(idx, 0, created)
      if (targetPos.id === position.value.id) {
        selectCrop(created.id)
        openPositionPart('crops')
      }
      return
    }
    const cropId = typeof cmd.cropId === 'string' && cmd.cropId ? cmd.cropId : typeof cmd.id === 'string' ? cmd.id : ''
    const idx = targetPos.crops.findIndex((c) => c.id === cropId)
    if (idx < 0) return
    if (action === 'update') {
      pushHistory()
      applyCropPatch(targetPos.crops[idx], cmd as Record<string, unknown>)
      return
    }
    if (action === 'remove') {
      pushHistory()
      targetPos.crops.splice(idx, 1)
      if (selected.value.cropId === cropId) leaveCrop()
      return
    }
    if (action === 'reorder' && typeof cmd.index === 'number' && Number.isFinite(cmd.index)) {
      pushHistory()
      const [moved] = targetPos.crops.splice(idx, 1)
      const to = Math.max(0, Math.min(targetPos.crops.length, Math.round(cmd.index)))
      targetPos.crops.splice(to, 0, moved)
      return
    }
    return
  }

  if (cmd.op === 'reorder_item') {
    const loc = locateItem(String(cmd.id))
    if (!loc) return
    pushHistory()
    moveItemToPosition(loc, typeof cmd.positionId === 'string' ? cmd.positionId : undefined, typeof cmd.index === 'number' ? cmd.index : undefined)
    return
  }

  if (cmd.op === 'update_item') {
    const loc = locateItem(cmd.id)
    if (!loc) return
    const { item: target } = loc
    const patch = cmd.patch
    pushHistory()
    if (typeof patch.name === 'string') target.name = patch.name
    if (isModel(target)) {
      if (typeof patch.visible === 'boolean') target.visible = patch.visible
      if (Array.isArray(patch.positionMm) && patch.positionMm.length === 3) target.positionMm = [...patch.positionMm] as Vec3
      if (Array.isArray(patch.rotationDeg) && patch.rotationDeg.length === 3) target.rotationDeg = [...patch.rotationDeg] as Vec3
      if (Array.isArray(patch.scaleMm) && patch.scaleMm.length === 3) target.scaleMm = [...patch.scaleMm] as Vec3
      if (patch.mode === 'real' || patch.mode === 'transform') target.mode = patch.mode
      if (typeof patch.parallax === 'number' && Number.isFinite(patch.parallax)) target.parallax = Math.min(6, Math.max(1, round1(patch.parallax)))
      if (typeof patch.tiltDeg === 'number' && Number.isFinite(patch.tiltDeg)) target.tiltDeg = Math.min(30, Math.max(0, patch.tiltDeg))
      if (patch.style && typeof patch.style === 'object') {
        const st = patch.style as Record<string, unknown>
        for (const k of ['lines', 'shading', 'texture'] as const) {
          if (typeof st[k] === 'number' && Number.isFinite(st[k])) target.style[k] = Math.min(1, Math.max(0, st[k] as number))
        }
      }
      if (patch.motion && typeof patch.motion === 'object') {
        target.motion = buildMotionPatch(patch.motion as Record<string, unknown>)
      }
    } else {
      const layerNumKeys = ['x', 'y', 'size', 'stretchX', 'stretchY', 'rotationDeg', 'contrast', 'brightness', 'repeatDensity', 'repeatAngle', 'repeatStagger', 'ringInner', 'ringCopies', 'ringSpanDeg'] as const
      const layerBoolKeys = ['invert', 'pixelated', 'repeat', 'ring', 'ringFill', 'ringMirror', 'ringInward', 'ringCcw'] as const
      for (const k of layerNumKeys) {
        if (typeof patch[k] === 'number' && Number.isFinite(patch[k])) target[k] = patch[k] as number
      }
      for (const k of layerBoolKeys) {
        if (typeof patch[k] === 'boolean') target[k] = patch[k] as boolean
      }
      if (typeof patch.colour === 'boolean') target.colour = patch.colour
      if (typeof patch.exposure === 'number' && Number.isFinite(patch.exposure)) {
        target.exposure = Math.min(2, Math.max(0.1, patch.exposure))
      }
      if (isAnimation(target) && typeof patch.tiltDeg === 'number' && Number.isFinite(patch.tiltDeg)) {
        target.tiltDeg = Math.min(30, Math.max(1, patch.tiltDeg))
      }
      if (Array.isArray(patch.frames)) {
        const existing = target.frames ?? []
        const nextFrames: Layer[] = []
        for (const [idx, rawFrame] of patch.frames.entries()) {
          if (!rawFrame || typeof rawFrame !== 'object') continue
          const pf = rawFrame as Record<string, unknown>
          const base =
            (typeof pf.id === 'string' && pf.id ? existing.find((f) => f.id === pf.id) : undefined) ??
            (typeof pf.path === 'string' && pf.path ? existing.find((f) => f.path === pf.path) : undefined) ??
            existing[idx]
          if (base) {
            const merged: Layer = { ...clonePlain(base) }
            if (typeof pf.name === 'string') merged.name = pf.name
            if (typeof pf.path === 'string' && pf.path) merged.path = pf.path
            if (typeof pf.width === 'number' && Number.isFinite(pf.width) && pf.width > 0) merged.width = pf.width
            if (typeof pf.height === 'number' && Number.isFinite(pf.height) && pf.height > 0) merged.height = pf.height
            for (const k of layerNumKeys) {
              if (typeof pf[k] === 'number' && Number.isFinite(pf[k])) merged[k] = pf[k] as number
            }
            for (const k of layerBoolKeys) {
              if (typeof pf[k] === 'boolean') merged[k] = pf[k] as boolean
            }
            nextFrames.push(merged)
          } else if (typeof pf.path === 'string' && pf.path) {
            const parsed = readLayer(pf)
            if (parsed) nextFrames.push(parsed)
          }
        }
        if (nextFrames.length > 0) {
          target.frames = nextFrames
          if (!target.frameId) target.frameId = crypto.randomUUID()
        } else {
          delete target.frames
          delete target.frameId
        }
      }
    }
    applyExtraPatch(target as unknown as Record<string, unknown>, patch, KNOWN_ITEM_PATCH_KEYS)
    if (typeof patch.positionId === 'string' || typeof patch.index === 'number') {
      const updatedLoc = locateItem(cmd.id)
      if (updatedLoc) {
        moveItemToPosition(
          updatedLoc,
          typeof patch.positionId === 'string' ? patch.positionId : undefined,
          typeof patch.index === 'number' ? patch.index : undefined,
        )
      }
    }
    return
  }

  if (cmd.op === 'remove_item') {
    pushHistory()
    removeItem(scene.value, String(cmd.id))
    return
  }

  if (cmd.op === 'set_lighting') {
    pushHistory()
    applyLightingCommand(cmd)
  }
}

let drainingImports = false
async function drainBridgeImports() {
  if (drainingImports) return
  drainingImports = true
  try {
    while (s.pendingBridgeImports.length > 0) {
      const next = s.pendingBridgeImports.shift()!
      try {
        await handleBridgeImport(next)
      } catch (e) {
        console.error(e)
        notifyError(String(e))
      }
    }
    syncLiveSceneNow()
  } finally {
    drainingImports = false
    if (s.pendingBridgeImports.length > 0) void drainBridgeImports()
  }
}

let drainingCommands = false
async function drainSceneCommands() {
  if (drainingCommands) return
  drainingCommands = true
  try {
    while (s.pendingSceneCommands.length > 0) {
      const next = s.pendingSceneCommands.shift()!
      try {
        await handleSceneCommand(next)
      } catch (e) {
        console.error(e)
        notifyError(String(e))
      }
    }
    syncLiveSceneNow()
  } finally {
    drainingCommands = false
    if (s.pendingSceneCommands.length > 0) void drainSceneCommands()
  }
}

watch(() => s.pendingBridgeImports.length, () => void drainBridgeImports(), { immediate: true })
watch(() => s.pendingSceneCommands.length, () => void drainSceneCommands(), { immediate: true })

let liveSyncTimer = 0
function syncLiveSceneNow() {
  window.clearTimeout(liveSyncTimer)
  try {
    const syncedScene = home.value
      ? null
      : {
          ...cloneScene(scene.value),
          lampMm: [...light.global.light.value.lampMm] as Vec3,
          distanceMm: light.global.light.value.distanceMm,
        }
    void call('holo_sync_live_scene', {
      scene: syncedScene,
      designDir: home.value ? null : designDir.value,
      presetId: s.preset?.id ?? null,
      options: home.value
        ? null
        : {
            ...extraSceneOptions(),
            chromaWeight: opts.chromaWeight,
            exposure: opts.exposure,
            servoSafeDither: s.config.servoSafeDither,
            maxDarkDutyCycle: s.config.maxDarkDutyCycle,
            activePositionId: position.value.id,
            tab: tab.value === 'edit' ? 'scene' : 'preview',
            previewT: previewT.value,
            lookTurn: lookTurn.value,
          },
    }).catch(() => {})
  } catch (e) {
    console.error(e)
  }
}

function scheduleLiveSync() {
  window.clearTimeout(liveSyncTimer)
  liveSyncTimer = window.setTimeout(syncLiveSceneNow, 150)
}
watch(
  [
    scene,
    designDir,
    () => s.preset?.id,
    home,
    () => light.global.light.value.lampMm,
    () => light.global.light.value.distanceMm,
    () => opts.chromaWeight,
    () => opts.exposure,
    () => s.config.servoSafeDither,
    () => s.config.maxDarkDutyCycle,
    () => position.value.id,
    tab,
    previewT,
    lookTurn,
  ],
  scheduleLiveSync,
  { deep: true, immediate: true },
)

/** How the burn page shows the disc being looked at: from `guidePos`, or from every position in use once one has a light of its own. */
function viewingOf(guidePos: HoloPosition | null): ViewingSetup[] | undefined {
  const from = (q: HoloPosition): ViewingSetup => ({
    ...lookOf(q),
    ...lightOf(scene.value, q),
    ...(sceneEyeOffset.value ? { eyeOffsetMm: sceneEyeOffset.value } : {}),
    discOuterMm: physicalOuterOfSize(designSize.value),
  })
  const used = scene.value.positions.filter((q) => q.items.some((i) => !isModel(i) || i.visible))
  if (used.some((q) => q.lampMm)) return used.map((q) => ({ ...from(q), group: scene.value.positions.indexOf(q) + 1 }))
  return guidePos ? [from(guidePos)] : undefined
}

/** The design face on, as the editor shows it, for the burn page's disc. */
function designPicture(): DiscPicture | undefined {
  const shot = home.value ? null : viewportRef.value?.portraits(BURN_PICTURE_PX, null)
  return shot ? { image: shot.design, halfMm: portraitHalfMm(physicalOuterOfSize(designSize.value)) } : undefined
}
/** The burn page's design picture, px square: sharp on the stage's disc at any window size. */
const BURN_PICTURE_PX = 1024

/** The design's burn with the calibration selected now; null, having said why, when it cannot be. */
function burnPlan(): BurnPlan | null {
  if (burnReason.value) {
    notifyError(burnReason.value)
    return null
  }
  const { note, build } = discImage()
  const preset = s.preset!
  return {
    title: () => t('holo.burnTitle'),
    note,
    fileName: 'holo.iso',
    prepareLabel: () => t('holo.compose'),
    prepare: build,
    mid: preset.mediaId,
    rateIssue: issueOf(preset.id) ?? undefined,
    shareable: preset.id.startsWith('user-') ? preset : undefined,
    onBurned: () => s.markBurned(preset),
    remake: burnPlan,
  }
}
function burnDesign() {
  const plan = burnPlan()
  if (plan) p.openBurn({ ...plan, viewing: viewingOf(discImage().guidePos), picture: designPicture() })
}

/** The same image as a burn makes, written to a file the user picks; nothing touches a disc. */
async function exportDesignIso() {
  if (burnReason.value) {
    notifyError(burnReason.value)
    return
  }
  const out = await pickSavePath(`${designName.value}.iso`)
  if (out) exportIsoTo(out)
}
function exportIsoTo(out: string) {
  const { build } = discImage()
  p.open({
    title: () => t('carve.exportTitle'),
    note: fileName(out),
    writes: false,
    doneMessage: () => t('carve.exported', { name: fileName(out) }),
    steps: [{ label: () => t('holo.compose'), estimate: () => COMPOSE_SECONDS, timing: () => ({ key: 'prepare', scope: 'holo.iso' }), run: (ctx) => build(out, ctx) }],
  })
}

// ---- An AI assistant's way in (holo/aiTools, mcp.ts) ----
const assistant: AiDesigner = {
  scene, home, dirty, position,
  name: () => designName.value,
  folder: () => designDir.value,
  radii: () => radii.value,
  colourReach: () => colourReach.value,
  readPictures,
  readFiles: async (sc) => {
    const missing = await ensureMeshesLoaded(allModels(sc))
    const unread = [...new Set(filesIn(sc.positions).pictures.map((f) => f.path))].filter((path) => !pictures.value[path])
    await mapLimit(unread, IMAGE_READ_CONCURRENCY, (path) => readPictures([path]).catch(() => missing.push(path)))
    return missing
  },
  replace: (next) => {
    pushHistory()
    scene.value = next
    void ensureMeshesLoaded(sceneModels.value)
  },
  canUndo: () => undoStack.value.length > 0,
  undo,
  canRedo: () => redoStack.value.length > 0,
  redo,
  missingFiles: () => missingFiles.value,
  asking: () => !!saveDialog.value || !!pendingDiscard.value || wizardOpen.value || !!imagesAsk.value,
  open: openDesignAt,
  openTemplate: async (name, title) => {
    await whileOpening(async () => {
      const opened = await call<{ scene: unknown }>('design_template_open', { name })
      await applyLoadedScene(validateScene(opened.scene), null)
    })
    draftName.value = title
    enterDesign()
    await nextTick()
  },
  save: (dir) => commitSaveDesign(dir),
  location: async () => s.designLocation || (await defaultDesignLocation()),
  start: async (name, size) => {
    const fresh = emptyScene(size)
    fresh.lampMm = [...LAMP_HELD_MM] as Vec3
    fresh.distanceMm = DEFAULT_DISTANCE_MM
    await applyLoadedScene(fresh, null)
    if (!designNameError(name)) draftName.value = name
    enterDesign()
    await nextTick()
  },
  goTo: (id) => {
    showGroup(id)
    turnedBy.value = 0
  },
  show: () => {
    // Not over a burn page or a running job: what is going on there matters more.
    if (s.view !== 'process' && !s.job) s.view = 'holo'
  },
  notBurnable: () => burnReason.value || (canBurn.value ? '' : 'There is nothing visible to burn yet, or it is still being loaded'),
  openBurnPage: burnDesign,
  exportIso: exportIsoTo,
  hasDepthModel: readDepthModel,
  makeRelief,
  tiltDeg: (q) => lookOf(q).tiltDeg,
  renders,
}
designerTools.value = { ...createAiTools(assistant), ...createDiscTools(assistant) }
onBeforeUnmount(() => (designerTools.value = null))

const STAGE_ACTIONS: Record<StageAction, () => void> = {
  undo, redo,
  open: () => guardUnsaved(openDesign),
  save: () => void saveDesign(),
  template: () => void saveAsTemplate(),
  render: () => (renderOpen.value = true),
  submit: () => void submitTemplate(),
  close: () => guardUnsaved(closeDesign),
  duplicate: duplicateSelected,
  delete: deleteSelected,
  focus: () => viewportRef.value?.focusSelected(),
  resetCamera: () => viewportRef.value?.resetCamera(),
}

// ---- Keyboard shortcuts ----
function isTypingTarget(el: EventTarget | null): boolean {
  if (!(el instanceof HTMLElement)) return false
  const tag = el.tagName
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || el.isContentEditable
}

function onKeyDown(e: KeyboardEvent) {
  if (s.view !== 'holo' || home.value || opening.value || isTypingTarget(e.target)) return
  const mod = e.metaKey || e.ctrlKey
  const key = e.key.toLowerCase()

  if (mod && key === 'z') {
    e.preventDefault()
    if (e.shiftKey) redo()
    else undo()
    return
  }
  if (mod && key === 'y') {
    e.preventDefault()
    redo()
    return
  }
  if (mod && key === 'd') {
    e.preventDefault()
    duplicateSelected()
    return
  }
  if (mod && key === 's') {
    e.preventDefault()
    void saveDesign(e.shiftKey)
    return
  }
  if (mod && key === 'o') {
    e.preventDefault()
    guardUnsaved(openDesign)
    return
  }
  if (mod || e.altKey) return

  // Like Blender's Tab: back and forth between editing and the preview.
  if (e.key === 'Tab' && !e.shiftKey && !document.querySelector('[role="dialog"]')) {
    e.preventDefault()
    tab.value = tab.value === 'edit' ? 'preview' : 'edit'
    return
  }

  if (tab.value === 'edit') {
    const tool = GIZMOS.find((g) => g.key === key)
    if (tool) { gizmoMode.value = tool.mode; e.preventDefault() }
    else if (key === 'h') { isolate.value = !isolate.value; e.preventDefault() }
    else if (key === 'f' && handleId.value) { viewportRef.value?.focusSelected(); e.preventDefault() }
    else if ((e.key === 'Delete' || e.key === 'Backspace') && hasSelection.value) {
      deleteSelected()
      e.preventDefault()
    }
  }
}

// ---- Reactive persistence & preview watchers ----
watch(scene, sceneChanged, { deep: true })

watch(() => s.preset, sceneChanged, { deep: true })
// Flat pictures are previewed with the burn safety they will be burned with.
watch(() => [s.config.servoSafeDither, s.config.maxDarkDutyCycle], () => {
  if (scenePictures.value.length) sceneChanged()
})

watch(tab, async (to) => {
  const turn = lookTurn.value - position.value.phiDeg
  const view = viewportRef.value
  if (to === 'preview') {
    if (!showingViewportEditor.value) {
      await view?.faceOn(turn, SWING_MS)
    }
    if (tab.value === 'preview') shownTab.value = 'preview'
  } else {
    if (!showingViewportEditor.value) {
      await view?.faceOn(turn, 0)
    }
    shownTab.value = 'edit'
    if (!showingViewportEditor.value) {
      // Once the preview has faded out.
      window.setTimeout(() => {
        if (tab.value === 'edit' && !showingViewportEditor.value) void viewportRef.value?.faceOff(SWING_MS)
      }, 200)
    }
  }
})

// What the guided tour asks for, done by the user or, moving on without doing it, for them.
watch(
  () => [position.value.id, position.value.items.length] as const,
  ([id, n], [was, had]) => {
    if (id === was && n > had) completeTutorialStep('design', 'add')
  },
)
watch(tutorialSession, (now) => {
  if (now?.id === 'design' && now.step.id === 'preview') tab.value = 'preview'
})

watch(tab, () => {
  if (tab.value !== 'preview') return
  completeTutorialStep('design', 'previewTab')
  previewVisited.value = true
  clearTimeout(previewTimer)
  void solveScene()
})

onMounted(async () => {
  s.holo = {
    newDesign: () => guardUnsaved(() => (wizardOpen.value = true)),
    openDesign: () => guardUnsaved(openDesign),
    save: () => void saveDesign(false),
    saveAs: () => void saveDesign(true),
    close: () => guardUnsaved(closeDesign),
    exportIso: () => void exportDesignIso(),
    burn: burnDesign,
    editing: () => !home.value,
    showForTour: () => {
      tab.value = 'edit'
      openPositionPart('contents')
    },
    discSize: () => designSize.value,
    canBurn: () => canBurn.value,
    undo,
    redo,
    canUndo: () => !home.value && undoStack.value.length > 0,
    canRedo: () => !home.value && redoStack.value.length > 0,
    duplicate: duplicateSelected,
    remove: deleteSelected,
    burnLook: () => ({ viewing: viewingOf(discImage().guidePos), picture: designPicture() }),
    hasSelection: () => !home.value && hasSelection.value,
  }
  window.addEventListener('keydown', onKeyDown)
  void setupTauriFileDrop()
  void refreshPluginImporters()

  void loadRecents()
})

watch(() => s.pluginCapabilities.join(), () => void refreshPluginImporters())

onBeforeUnmount(() => {
  s.holo = null
  window.removeEventListener('keydown', onKeyDown)
  unlistenQuit?.()
  clearTimeout(previewTimer)
  window.clearTimeout(liveSyncTimer)
  unlistenTauriDrop?.()
})
</script>

<style scoped>
.holo { position: relative; --side: calc(var(--oc-page-gutter) + 348px + var(--oc-space-lg)); }
/* The stage runs to the panel's edge, so the panel keeps its own gap from it. */
.side { width: var(--side); flex: none; min-height: 0; display: flex; flex-direction: column; gap: var(--oc-space-md); padding: 64px var(--oc-space-lg) var(--oc-space-lg) var(--oc-page-gutter); }
/* A scroller clips sideways too: room for the 2px focus ring of full-width fields, the content stays put. */
.fields { width: auto; max-width: none; min-height: 0; overflow-y: auto; scrollbar-gutter: stable; margin-inline: -4px; padding-inline: 4px; }
/* The height of the bar over it, for what sits below: a length, so that it can glide. */
@property --bar { syntax: '<length>'; inherits: true; initial-value: 32px; }
.stage { position: relative; flex: 1; min-width: 0; min-height: 0; overflow: hidden; transition: --bar var(--oc-duration-fold) var(--oc-ease); }
.over { position: absolute; z-index: 1; top: var(--oc-space-md); left: var(--oc-space-lg); right: var(--oc-space-md); }
/* Going, they stay where they were and leave the page to the start list. */
.side.fade-leave-active, .stage.fade-leave-active { position: absolute; inset: 0 auto 0 0; }
.stage.fade-leave-active { inset: 0 0 0 var(--side); }
.stage-body { position: absolute; inset: 0; display: grid; place-items: center; }
/* Edit and preview cross-fade, the one arriving settling in from a touch larger. */
.stage-enter-active, .stage-leave-active { transition: opacity 280ms var(--oc-ease), transform 280ms var(--oc-ease); }
.stage-enter-from { opacity: 0; transform: scale(1.02); }
.stage-leave-to { opacity: 0; transform: scale(0.98); }
@media (prefers-reduced-motion: reduce) { .stage-enter-active, .stage-leave-active { transition: none; } }
.drop-scrim { position: absolute; inset: 0; display: grid; place-content: center; justify-items: center; gap: var(--oc-space-sm); background: var(--oc-bg-glass); pointer-events: none; }
.hint { position: absolute; padding: var(--oc-space-2xs) var(--oc-space-md); border-radius: var(--oc-radius-pill); background: var(--oc-bg-glass); box-shadow: var(--oc-glass-edge); backdrop-filter: blur(18px); pointer-events: none; }
/* Over the start page, edit and preview alike; while a design opens, nothing under it is to be reached. */
.waiting { position: absolute; inset: 0; z-index: 2; display: grid; place-items: center; }
.waiting.through { pointer-events: none; }
.waiting-leave-active { pointer-events: none; transition: opacity 120ms var(--oc-ease); }
.waiting-leave-to { opacity: 0; }
.float { position: absolute; right: var(--oc-space-md); bottom: var(--oc-space-sm); pointer-events: none; }
.float.left { right: auto; left: var(--oc-space-lg); }
.gestures { display: flex; gap: var(--oc-space-md); }
/* Beside the axes in the corner. */
.float.left.edit-gestures { left: 96px; flex-wrap: wrap; max-width: calc(100% - 96px - 260px); }
.gesture { display: inline-flex; align-items: center; gap: var(--oc-space-2xs); }
.viewport-return { position: absolute; left: 50%; bottom: calc(var(--oc-space-lg) + 28px); transform: translateX(-50%); z-index: 2; pointer-events: auto; }
</style>
