<template>
  <div
    class="page holo"
    @dragover.prevent="onDragOver"
    @dragleave="onDragLeave"
    @drop.prevent="onDrop"
  >
    <div v-if="home" class="start page-flow">
      <div class="flow">
        <h1>{{ t('holo.title') }}</h1>
        <section class="group">
          <div class="small muted">{{ t('holo.newDesign') }}</div>
          <div class="row">
            <UiButton variant="solid" :icon="mdiPlus" @click="wizardOpen = true">{{ t('holo.newDesign') }}</UiButton>
            <UiButton variant="soft" :icon="mdiFolderOpenOutline" @click="openDesign">{{ t('holo.openFolder') }}</UiButton>
          </div>
        </section>
        <section class="group">
          <div class="small muted">{{ t('holo.recent') }}</div>
          <div v-if="recentDesigns.length" class="stage-list">
            <div
              v-for="(r, i) in recentDesigns"
              :key="r.dir"
              class="stage-row"
              :role="r.found ? 'button' : undefined"
              :tabindex="r.found ? 0 : undefined"
              @click="r.found && openRecent(r)"
              @keydown.enter.self="r.found && openRecent(r)"
            >
              <span class="lead" :class="{ missing: !r.found, pictured: r.found && r.thumb }">
                <!-- As designed, and turning over to its solved look, row after row down the list. -->
                <span v-if="r.found && r.thumb" class="card" :class="{ turns: r.thumbSeen }" :style="{ '--row': i }">
                  <img class="face" :src="r.thumb" alt="" />
                  <img v-if="r.thumbSeen" class="face back" :src="r.thumbSeen" alt="" />
                </span>
                <UiIcon v-else :path="r.found ? mdiFolderOutline : mdiFolderAlertOutline" />
              </span>
              <div class="lines">
                <div class="ellipsis">{{ fileName(r.dir) }}</div>
                <div class="meta">
                  <span v-if="!r.found" class="said missing">{{ t('holo.notFound') }}</span>
                  <span class="selectable" :data-tooltip="r.dir" data-tooltip-overflow>{{ r.dir }}</span>
                </div>
              </div>
              <UiMenuButton :icon="mdiDotsHorizontal" :label="t('models.more')" :actions="recentMenu(r)" />
              <UiButton v-if="!r.found" icon-only variant="solid" :icon="mdiFolderSearchOutline" :aria-label="t('holo.relocate')" @click.stop="relocateRecent(r)" />
            </div>
          </div>
          <p v-else class="small muted">{{ t('holo.noRecent') }}</p>
        </section>
        <p class="small muted cd-hint">
          {{ t('holo.cdHint') }}
          <a class="cd-link" role="button" tabindex="0" @click="s.view = 'carve'" @keydown.enter.prevent="s.view = 'carve'" @keydown.space.prevent="s.view = 'carve'">{{ t('holo.cdLink') }}</a>
        </p>
      </div>
    </div>
    <aside v-show="!home" class="side">
      <div class="flow fields">
        <div class="design-title">
          <h1>{{ t('holo.title') }}</h1>
          <div class="design-name small muted">
            <input v-if="editing === 'name'" ref="editInput" v-model="draft" class="text-input edit-input" :aria-label="t('holo.renameDesign')" autocomplete="off" @keydown.enter.prevent="commitEdit" @keydown.escape.prevent="cancelEdit" @blur="blurEdit" />
            <template v-else>
              <span class="ellipsis" :data-tooltip="designDir ?? undefined">{{ designName }}</span>
              <span v-if="dirty" class="unsaved">{{ t('carve.unsaved') }}</span>
              <UiButton icon-only variant="ghost" :icon="mdiPencilOutline" :aria-label="t('holo.renameDesign')" @click="startEdit('name')" />
            </template>
          </div>
          <div v-if="editing === 'name' && editError" class="small field-error">{{ editError }}</div>
          <div class="design-name small muted">
            <input v-if="editing === 'description'" ref="editInput" v-model="draft" class="text-input edit-input" maxlength="200" :aria-label="t('holo.editDescription')" :placeholder="t('holo.addDescription')" autocomplete="off" @keydown.enter.prevent="commitEdit" @keydown.escape.prevent="cancelEdit" @blur="blurEdit" />
            <template v-else>
              <span class="ellipsis" :class="{ placeholder: !scene.description }" :data-tooltip="scene.description" data-tooltip-overflow>{{ scene.description || t('holo.addDescription') }}</span>
              <UiButton icon-only variant="ghost" :icon="mdiPencilOutline" :aria-label="t('holo.editDescription')" @click="startEdit('description')" />
            </template>
          </div>
          <div class="row small disc-size-row">
            <span class="grow muted">{{ t('holo.discSize') }}</span>
            <UiSegmented :model-value="String(designSize)" :options="discSizeOptions" :aria-label="t('holo.discSize')" @update:model-value="setDiscSize" />
          </div>
        </div>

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
            <div ref="positionsRow" class="positions" role="tablist" :aria-label="t('holo.positions')">
              <UiButton
                v-for="(q, i) in scene.positions"
                :key="q.id"
                role="tab"
                class="pos"
                :data-pos="q.id"
                :aria-selected="pickedIds.includes(q.id)"
                :variant="pickedIds.includes(q.id) ? 'soft' : 'ghost'"
                :class="{ lead: manyPicked && q.id === positionId, dragging: positionDragIds.includes(q.id) }"
                :data-tooltip="scene.positions.length > 1 ? t('holo.positionTabHint') : t('holo.pickMore')"
                @pointerdown="positionDragStart($event, q.id)"
                @pointermove="positionDragMove"
                @pointerup="positionDragEnd"
                @pointercancel="positionDragEnd"
                @keydown="positionKey($event, q.id)"
                @click="pickPosition($event, q.id)"
              >{{ i + 1 }}</UiButton>
              <UiButton icon-only variant="ghost" :icon="mdiPlus" :disabled="scene.positions.length >= MAX_POSITIONS" :aria-label="t('holo.addPosition')" :data-tooltip="t('holo.addPosition')" @click="addPosition" />
              <UiButton icon-only variant="ghost" :icon="mdiContentCopy" :disabled="manyPicked || scene.positions.length >= MAX_POSITIONS" :aria-label="t('holo.duplicatePosition')" :data-tooltip="t('holo.duplicatePosition')" @click="duplicatePosition" />
              <UiButton icon-only variant="ghost" :icon="mdiTrashCanOutline" :disabled="manyPicked || scene.positions.length < 2" :aria-label="t('holo.removePosition')" :data-tooltip="t('holo.removePosition')" @click="removePosition" />
            </div>
            <div v-if="manyPicked" class="small muted">{{ t('holo.pickedMany', { n: pickedIds.length }) }}</div>
            <UiSwitch :model-value="!!position.spin" :disabled="manyPicked" @update:model-value="setPositionSpin">{{ t('holo.positionSpin') }}</UiSwitch>
            <UiSlider v-if="scene.positions.length > 1 && !position.spin" :model-value="position.phiDeg" :label="t('holo.phi')" :min="0" :max="359" :step="1" :format="degInt" :disabled="manyPicked" @pointerdown="beginControlEdit" @update:model-value="setPhi" />

            <UiAccordion v-model="positionPart">
            <!-- Shapes restricting what part of the disc belongs to this position. -->
            <UiSection name="crops" :icon="mdiContentCut" :title="t('holo.crops')">
            <div v-if="position.crops.length" ref="cropList" class="obj-list" role="listbox" :aria-label="t('holo.crops')">
              <div
                v-for="crop in position.crops"
                :key="crop.id"
                class="obj-row"
                role="option"
                tabindex="0"
                :data-drag-id="crop.id"
                :aria-selected="selectedCropId === crop.id"
                :class="{ on: selectedCropId === crop.id, hidden: !crop.visible, dragging: cropDrag.dragging.value.includes(crop.id) }"
                @pointerdown="cropDrag.start($event, crop.id)"
                @pointermove="cropDrag.move"
                @pointerup="cropDrag.end"
                @pointercancel="cropDrag.end"
                @keydown="cropDrag.key($event, crop.id)"
                @click="!cropDrag.swallowClick() && chooseCrop(crop.id)"
                @keydown.enter.prevent="chooseCrop(crop.id)"
                @keydown.space.prevent="chooseCrop(crop.id)"
              >
                <img v-if="crop.kind === 'mask' && pictures[crop.path]" class="thumb" :src="pictures[crop.path].thumbnail" alt="" />
                <span v-else class="thumb"><UiIcon :path="cropIcon(crop.kind)" :size="16" class="muted" /></span>
                <span class="grow ellipsis" :data-tooltip="cropLabel(crop)" data-tooltip-overflow>{{ cropLabel(crop) }}</span>
                <span v-if="crop.mode === 'subtract'" class="crop-mode small muted">{{ t('holo.cropMode.subtract') }}</span>
                <span class="obj-tools">
                  <UiButton
                    icon-only
                    variant="ghost"
                    :icon="crop.visible ? mdiEyeOutline : mdiEyeOffOutline"
                    :aria-label="crop.visible ? t('holo.hide') : t('holo.show')"
                    :data-tooltip="crop.visible ? t('holo.hide') : t('holo.show')"
                    @click.stop="toggleCropVisibility(crop.id)"
                  />
                  <UiButton
                    icon-only
                    variant="ghost"
                    :icon="mdiContentCopy"
                    :aria-label="t('carve.duplicate')"
                    :data-tooltip="t('carve.duplicate')"
                    @click.stop="duplicateCrop(crop.id)"
                  />
                  <UiButton
                    icon-only
                    variant="ghost"
                    :icon="mdiTrashCanOutline"
                    :aria-label="t('holo.delete')"
                    :data-tooltip="t('holo.delete')"
                    @click.stop="removeCrop(crop.id)"
                  />
                </span>
              </div>
            </div>
            <div v-if="position.crops.length > 1" class="small muted">{{ t('holo.cropOrderHint') }}</div>
            <div class="crop-add-grid">
              <UiButton variant="ghost" :icon="mdiCircleSlice2" @click="addSectorCrop">{{ t('holo.cropKind.sector') }}</UiButton>
              <UiButton variant="ghost" :icon="mdiPentagonOutline" @click="addPolygonCrop">{{ t('holo.cropKind.polygon') }}</UiButton>
              <UiButton variant="ghost" :icon="mdiCircleOutline" @click="addCircleCrop">{{ t('holo.cropKind.circle') }}</UiButton>
              <UiButton variant="ghost" :icon="mdiImageFilterBlackWhite" @click="addMaskCrop">{{ t('holo.cropKind.mask') }}</UiButton>
            </div>

            <section v-if="selectedCrop" class="section">
              <div class="title row">
                <span class="grow ellipsis">{{ cropLabel(selectedCrop) }}</span>
                <a class="action-link" role="button" tabindex="0" @click="resetSelectedCrop" @keydown.enter="resetSelectedCrop">{{ t('holo.reset') }}</a>
              </div>
              <UiSegmented :model-value="selectedCrop.mode" :options="cropModeOptions" @update:model-value="setCropMode($event as CropMode)" />
              <template v-if="selectedCrop.kind === 'sector'">
                <UiSegmented :model-value="selectedCrop.side" :options="cropSideOptions" @update:model-value="setSectorSide($event as CropSide)" />
                <UiSlider
                  :model-value="selectedCrop.deg"
                  :label="t('holo.crop')"
                  :min="5"
                  :max="selectedCrop.side === 'both' ? 90 : 180"
                  :step="1"
                  :format="sectorDegWords"
                  @pointerdown="beginControlEdit"
                  @update:model-value="setSectorDeg"
                />
                <UiSlider
                  :model-value="selectedCrop.offsetDeg"
                  :label="t('holo.cropOffset')"
                  :min="-MAX_CROP_OFFSET_DEG"
                  :max="MAX_CROP_OFFSET_DEG"
                  :step="1"
                  :format="degInt"
                  @pointerdown="beginControlEdit"
                  @update:model-value="setSectorOffset"
                />
              </template>
              <template v-else-if="selectedCrop.kind === 'polygon'">
                <UiSlider
                  :model-value="selectedCrop.sides"
                  :label="t('holo.cropSides')"
                  :min="3"
                  :max="12"
                  :step="1"
                  :format="(v) => String(Math.round(v))"
                  @pointerdown="beginControlEdit"
                  @update:model-value="setPolygonSides"
                />
                <UiSlider
                  :model-value="selectedCrop.x * 100"
                  :label="t('carve.x')"
                  :min="-50"
                  :max="50"
                  :step="0.5"
                  :format="pctOffset"
                  @pointerdown="beginControlEdit"
                  @update:model-value="(v) => setShapeField('x', Math.round((v / 100) * 1000) / 1000)"
                />
                <UiSlider
                  :model-value="selectedCrop.y * 100"
                  :label="t('carve.y')"
                  :min="-50"
                  :max="50"
                  :step="0.5"
                  :format="pctOffset"
                  @pointerdown="beginControlEdit"
                  @update:model-value="(v) => setShapeField('y', Math.round((v / 100) * 1000) / 1000)"
                />
                <UiSlider
                  :model-value="selectedCrop.size * 100"
                  :label="t('carve.size')"
                  :min="5"
                  :max="150"
                  :step="1"
                  :format="pctInt"
                  @pointerdown="beginControlEdit"
                  @update:model-value="(v) => setShapeField('size', Math.round((v / 100) * 1000) / 1000)"
                />
                <UiSlider
                  :model-value="selectedCrop.rotationDeg"
                  :label="t('carve.rotate')"
                  :min="-180"
                  :max="180"
                  :step="0.5"
                  :format="deg"
                  @pointerdown="beginControlEdit"
                  @update:model-value="(v) => setShapeField('rotationDeg', round1(v))"
                />
                <UiAdvanced :label="t('holo.cropStretch')">
                  <UiSlider
                    :model-value="selectedCrop.stretchX * 100"
                    :label="t('carve.stretchX')"
                    :min="10"
                    :max="400"
                    :step="1"
                    :format="pctInt"
                    @pointerdown="beginControlEdit"
                    @update:model-value="(v) => setShapeField('stretchX', Math.round((v / 100) * 1000) / 1000)"
                  />
                  <UiSlider
                    :model-value="selectedCrop.stretchY * 100"
                    :label="t('carve.stretchY')"
                    :min="10"
                    :max="400"
                    :step="1"
                    :format="pctInt"
                    @pointerdown="beginControlEdit"
                    @update:model-value="(v) => setShapeField('stretchY', Math.round((v / 100) * 1000) / 1000)"
                  />
                </UiAdvanced>
              </template>
              <template v-else-if="selectedCrop.kind === 'circle'">
                <UiSlider
                  :model-value="selectedCrop.x * 100"
                  :label="t('carve.x')"
                  :min="-50"
                  :max="50"
                  :step="0.5"
                  :format="pctOffset"
                  @pointerdown="beginControlEdit"
                  @update:model-value="(v) => setShapeField('x', Math.round((v / 100) * 1000) / 1000)"
                />
                <UiSlider
                  :model-value="selectedCrop.y * 100"
                  :label="t('carve.y')"
                  :min="-50"
                  :max="50"
                  :step="0.5"
                  :format="pctOffset"
                  @pointerdown="beginControlEdit"
                  @update:model-value="(v) => setShapeField('y', Math.round((v / 100) * 1000) / 1000)"
                />
                <UiSlider
                  :model-value="selectedCrop.size * 100"
                  :label="t('carve.size')"
                  :min="5"
                  :max="150"
                  :step="1"
                  :format="pctInt"
                  @pointerdown="beginControlEdit"
                  @update:model-value="(v) => setShapeField('size', Math.round((v / 100) * 1000) / 1000)"
                />
                <UiAdvanced :label="t('holo.cropStretch')">
                  <UiSlider
                    :model-value="selectedCrop.stretchX * 100"
                    :label="t('carve.stretchX')"
                    :min="10"
                    :max="400"
                    :step="1"
                    :format="pctInt"
                    @pointerdown="beginControlEdit"
                    @update:model-value="(v) => setShapeField('stretchX', Math.round((v / 100) * 1000) / 1000)"
                  />
                  <UiSlider
                    :model-value="selectedCrop.stretchY * 100"
                    :label="t('carve.stretchY')"
                    :min="10"
                    :max="400"
                    :step="1"
                    :format="pctInt"
                    @pointerdown="beginControlEdit"
                    @update:model-value="(v) => setShapeField('stretchY', Math.round((v / 100) * 1000) / 1000)"
                  />
                  <UiSlider
                    :model-value="selectedCrop.rotationDeg"
                    :label="t('carve.rotate')"
                    :min="-180"
                    :max="180"
                    :step="0.5"
                    :format="deg"
                    @pointerdown="beginControlEdit"
                    @update:model-value="(v) => setShapeField('rotationDeg', round1(v))"
                  />
                </UiAdvanced>
              </template>
              <template v-else-if="selectedCrop.kind === 'mask'">
                <UiButton variant="soft" :icon="mdiImageOutline" @click="replaceSelectedMaskImage">{{ t('carve.choose') }}</UiButton>
                <UiSegmented
                  :model-value="selectedCrop.channel"
                  :options="maskChannelOptions"
                  @update:model-value="setMaskChannel($event as MaskChannel)"
                />
                <UiSlider
                  :model-value="selectedCrop.x * 100"
                  :label="t('carve.x')"
                  :min="-50"
                  :max="50"
                  :step="0.5"
                  :format="pctOffset"
                  @pointerdown="beginControlEdit"
                  @update:model-value="(v) => setShapeField('x', Math.round((v / 100) * 1000) / 1000)"
                />
                <UiSlider
                  :model-value="selectedCrop.y * 100"
                  :label="t('carve.y')"
                  :min="-50"
                  :max="50"
                  :step="0.5"
                  :format="pctOffset"
                  @pointerdown="beginControlEdit"
                  @update:model-value="(v) => setShapeField('y', Math.round((v / 100) * 1000) / 1000)"
                />
                <UiSlider
                  :model-value="selectedCrop.size * 100"
                  :label="t('carve.size')"
                  :min="5"
                  :max="300"
                  :step="1"
                  :format="pctInt"
                  @pointerdown="beginControlEdit"
                  @update:model-value="(v) => setShapeField('size', Math.round((v / 100) * 1000) / 1000)"
                />
                <UiSlider
                  :model-value="selectedCrop.rotationDeg"
                  :label="t('carve.rotate')"
                  :min="-180"
                  :max="180"
                  :step="0.5"
                  :format="deg"
                  @pointerdown="beginControlEdit"
                  @update:model-value="(v) => setShapeField('rotationDeg', round1(v))"
                />
                <UiAdvanced :label="t('holo.cropStretch')">
                  <UiSlider
                    :model-value="selectedCrop.stretchX * 100"
                    :label="t('carve.stretchX')"
                    :min="10"
                    :max="400"
                    :step="1"
                    :format="pctInt"
                    @pointerdown="beginControlEdit"
                    @update:model-value="(v) => setShapeField('stretchX', Math.round((v / 100) * 1000) / 1000)"
                  />
                  <UiSlider
                    :model-value="selectedCrop.stretchY * 100"
                    :label="t('carve.stretchY')"
                    :min="10"
                    :max="400"
                    :step="1"
                    :format="pctInt"
                    @pointerdown="beginControlEdit"
                    @update:model-value="(v) => setShapeField('stretchY', Math.round((v / 100) * 1000) / 1000)"
                  />
                </UiAdvanced>
              </template>
            </section>
            </UiSection>

            <!-- What the position shows, top first: where two want the same disc, the higher wins. -->
            <UiSection name="contents" :icon="mdiLayersOutline" :title="t('holo.contents')">
            <div ref="itemList" class="obj-list" role="listbox" :aria-label="t('holo.contents')">
              <div
                v-for="entry in items"
                :key="entry.item.id"
                class="obj-row"
                role="option"
                tabindex="0"
                :data-drag-id="entry.item.id"
                :aria-selected="isPicked(entry)"
                :class="{ on: isPicked(entry), hidden: entry.kind === 'model' && !entry.item.visible, dragging: itemDrag.dragging.value.includes(entry.item.id) }"
                @pointerdown="itemDrag.start($event, entry.item.id)"
                @pointermove="itemDrag.move"
                @pointerup="itemDrag.end"
                @pointercancel="itemDrag.end"
                @keydown="itemDrag.key($event, entry.item.id)"
                @click="!itemDrag.swallowClick() && pickItem(entry, $event)"
                @keydown.enter.prevent="pickItem(entry, $event)"
                @keydown.space.prevent="pickItem(entry, $event)"
              >
                <img v-if="entry.kind === 'picture' && pictures[entry.item.path]" class="thumb" :src="pictures[entry.item.path].thumbnail" alt="" />
                <img v-else-if="entry.kind === 'sequence' && currentSeqFrameThumb(entry.item)" class="thumb" :src="currentSeqFrameThumb(entry.item)" alt="" />
                <span v-else class="thumb"><UiIcon :path="entry.kind === 'model' ? mdiCubeOutline : entry.kind === 'sequence' ? mdiFilmstrip : mdiImageOutline" :size="16" class="muted" /></span>
                <span class="grow ellipsis" :data-tooltip="entry.item.name" data-tooltip-overflow>{{ entry.item.name }}</span>
                <span v-if="entry.item.sourceKey" class="live-badge" :data-tooltip="entry.item.sourceKey.startsWith('koikatsu:') ? t('holo.liveLinkedKoikatsu') : t('holo.liveLinked')" :aria-label="entry.item.sourceKey.startsWith('koikatsu:') ? t('holo.liveLinkedKoikatsu') : t('holo.liveLinked')"><UiIcon :path="mdiLinkVariant" :size="13" /></span>
                <span v-if="entry.kind === 'sequence'" class="seq-badge small muted mono">{{ entry.item.frames.length }}f</span>
                <span class="obj-tools">
                  <UiButton
                    v-if="entry.kind === 'model' || entry.kind === 'sequence'"
                    icon-only
                    variant="ghost"
                    :icon="entry.item.visible ? mdiEyeOutline : mdiEyeOffOutline"
                    :aria-label="entry.item.visible ? t('holo.hide') : t('holo.show')"
                    :data-tooltip="entry.item.visible ? t('holo.hide') : t('holo.show')"
                    @click.stop="toggleVisibility(entry.item.id, rowGroup(entry.item.id))"
                  />
                  <UiButton icon-only variant="ghost" :icon="mdiContentCopy" :aria-label="t('carve.duplicate')" :data-tooltip="t('carve.duplicate')" :disabled="entry.kind === 'picture' && imagesFull" @click.stop="duplicateItems(rowGroup(entry.item.id))" />
                  <UiButton
                    icon-only
                    variant="ghost"
                    :icon="mdiTrashCanOutline"
                    :aria-label="t('holo.delete')"
                    :data-tooltip="t('holo.delete')"
                    @click.stop="deleteItems(rowGroup(entry.item.id))"
                  />
                </span>
              </div>
            </div>
            <!-- Split by a slash through the middle: a model on the left, a picture on the right. Full
                 height while the position is empty, a strip once it holds something. -->
            <div class="drop" :class="{ over: dropHover, single: position.spin, compact: position.items.length > 0 }">
              <button v-if="!position.spin" type="button" class="half model" :disabled="loadingMesh || !!s.job" @click="addModelFromPicker">
                <UiIcon :path="mdiCubeOutline" :size="24" />
                <span class="title">{{ t('holo.addModel') }}</span>
                <span class="formats small muted">OBJ / GLB / glTF / .blend</span>
              </button>
              <button type="button" class="half picture" :disabled="imagesFull || !!s.job" :data-tooltip-disabled="imagesFull ? t('carve.full') : undefined" @click="addImage">
                <UiIcon :path="mdiImagePlusOutline" :size="24" />
                <span class="title">{{ t('holo.addImage') }}</span>
                <span class="formats small muted">PNG / JPG / WebP</span>
              </button>
              <svg v-if="!position.spin" class="slash" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true"><line x1="55" y1="0" x2="45" y2="100" /></svg>
            </div>
            <div class="seq-add-row">
              <UiButton class="grow" variant="soft" :icon="mdiFilmstrip" :disabled="!!s.job" @click="addSequenceFromFiles">{{ t('holo.addSequence') }}</UiButton>
              <UiButton
                icon-only
                variant="ghost"
                :icon="mdiFolderPlusOutline"
                :disabled="!!s.job"
                :aria-label="t('holo.addSequenceFolder')"
                :data-tooltip="t('holo.addSequenceFolder')"
                @click="addSequenceFromFolder"
              />
            </div>

            <template v-if="selectedImage">
              <div v-if="pickedPictures.length > 1" class="small muted">{{ t('holo.pickedPictures', { n: pickedPictures.length }) }}</div>
              <UiSegmented
                :model-value="selectedImage.colour ? 'colour' : 'mono'"
                :options="pictureColourOptions"
                @update:model-value="setSelectedImageColour($event === 'colour')"
              />
              <div v-if="selectedImage.colour" class="field">
                <div class="row">
                  <span class="grow small muted">{{ t('holo.pictureSolver') }}</span>
                  <span
                    class="muted info-tip"
                    tabindex="0"
                    :aria-label="t(pictureSolverHints[selectedImage.colourSolver ?? 'enhanced'])"
                    :data-tooltip="t(pictureSolverHints[selectedImage.colourSolver ?? 'enhanced'])"
                  >
                    <UiIcon :path="mdiInformationOutline" :size="15" />
                  </span>
                </div>
                <UiSelect
                  :model-value="selectedImage.colourSolver ?? 'enhanced'"
                  :label="t('holo.pictureSolver')"
                  :options="pictureSolverOptions"
                  @update:model-value="setSelectedImageSolver($event as PictureColourSolver)"
                />
              </div>
              <div v-if="selectedImage.colour && (selectedImage.colourSolver ?? 'enhanced') === 'enhanced' && !position.spin" class="field">
                <div class="row">
                  <span class="grow small muted">{{ t('holo.seqDeadZoneFill') }}</span>
                  <span
                    class="muted info-tip"
                    tabindex="0"
                    :aria-label="t('holo.seqDeadZoneFillHint')"
                    :data-tooltip="t('holo.seqDeadZoneFillHint')"
                  >
                    <UiIcon :path="mdiInformationOutline" :size="15" />
                  </span>
                </div>
                <UiSegmented
                  :model-value="selectedImage.deadZoneFill ?? 'background'"
                  :options="deadZoneFillOptions"
                  @update:model-value="setSelectedImageDeadZoneFill($event as DeadZoneFill)"
                />
              </div>
              <UiSlider
                v-if="selectedImage.colour"
                :model-value="selectedImage.exposure ?? DEFAULT_PICTURE_EXPOSURE"
                :label="t('holo.pictureExposure')"
                :min="0.3"
                :max="1.5"
                :step="0.05"
                :ends="[t('holo.pictureExposureLow'), t('holo.pictureExposureHigh')]"
                @pointerdown="beginControlEdit"
                @update:model-value="setSelectedImageExposure"
              />
              <div v-if="!selectedImage.colour && pictures[selectedImage.path]?.suggestInvert && !selectedImage.invert" class="notice warn">
                <UiIcon :path="mdiAlertOutline" />
                <div class="grow">
                  {{ t('carve.darkWarn') }}
                  <a role="button" tabindex="0" @click="invertSelectedImage" @keydown.enter="invertSelectedImage">{{ t('carve.invertWhite') }}</a>
                </div>
              </div>
              <div class="image-controls" @pointerdown.capture="beginControlEdit">
                <LayerPlace :layer="selectedImage" @reset="resetImage" />
                <UiAdvanced :label="t('holo.toneEffects')">
                  <LayerLook :layer="selectedImage" />
                </UiAdvanced>
              </div>
            </template>

            <section v-if="selectedSequence" class="section">
              <div class="title row">
                <span class="grow ellipsis">{{ selectedSequence.name }}</span>
                <a class="action-link" role="button" tabindex="0" @click="resetSequence" @keydown.enter="resetSequence">{{ t('holo.reset') }}</a>
              </div>
              <div class="row seq-scrubber-row">
                <UiButton
                  icon-only
                  variant="soft"
                  :icon="seqPlaying ? mdiPause : mdiPlay"
                  :aria-label="t(seqPlaying ? 'holo.seqPause' : 'holo.seqPlay')"
                  :data-tooltip="t(seqPlaying ? 'holo.seqPause' : 'holo.seqPlay')"
                  @click="toggleSeqPlay"
                />
                <UiSlider
                  class="grow"
                  :model-value="previewT"
                  :label="t('holo.seqFrame')"
                  :min="0"
                  :max="1"
                  :step="selectedSequence.frames.length > 1 ? 1 / (selectedSequence.frames.length - 1) : 1"
                  :format="() => `${sequenceFrameIndex(selectedSequence!) + 1} / ${selectedSequence!.frames.length}`"
                  @update:model-value="scrubSeqFrame"
                />
              </div>
              <UiSegmented
                :model-value="selectedSequence.colour ? 'colour' : 'mono'"
                :options="pictureColourOptions"
                @update:model-value="setSelectedSequenceColour($event === 'colour')"
              />
              <div class="field">
                <div class="row">
                  <span class="grow small muted">{{ t('holo.seqMultiplex') }}</span>
                  <span
                    class="muted info-tip"
                    tabindex="0"
                    :aria-label="t(sequenceMultiplexHints[selectedSequence.multiplex ?? 'angle'])"
                    :data-tooltip="t(sequenceMultiplexHints[selectedSequence.multiplex ?? 'angle'])"
                  >
                    <UiIcon :path="mdiInformationOutline" :size="15" />
                  </span>
                </div>
                <UiSelect
                  :model-value="selectedSequence.multiplex ?? 'angle'"
                  :label="t('holo.seqMultiplex')"
                  :options="sequenceMultiplexOptions"
                  @update:model-value="setSelectedSequenceMultiplex($event as SequenceMultiplex)"
                />
                <p
                  v-if="selectedSequence.colour && selectedSequence.frames.length > 3 && (selectedSequence.multiplex ?? 'angle') === 'angle'"
                  class="small muted"
                >
                  {{ t('holo.seqColourFrameBudget') }}
                </p>
              </div>
              <template v-if="(selectedSequence.multiplex ?? 'angle') !== 'sectors'">
                <div class="row">
                  <UiSwitch
                    class="grow"
                    :model-value="!!position.spin || !!selectedSequence.spin"
                    :disabled="!!position.spin"
                    @update:model-value="setSelectedSequenceSpin"
                  >
                    {{ t('holo.seqSpin') }}
                  </UiSwitch>
                  <span
                    class="muted info-tip"
                    tabindex="0"
                    :aria-label="t('holo.seqSpinHint')"
                    :data-tooltip="t('holo.seqSpinHint')"
                  >
                    <UiIcon :path="mdiInformationOutline" :size="15" />
                  </span>
                </div>
                <div v-if="!position.spin && !selectedSequence.spin" class="field">
                  <div class="row">
                    <span class="grow small muted">{{ t('holo.seqDeadZoneFill') }}</span>
                    <span
                      class="muted info-tip"
                      tabindex="0"
                      :aria-label="t('holo.seqDeadZoneFillHint')"
                      :data-tooltip="t('holo.seqDeadZoneFillHint')"
                    >
                      <UiIcon :path="mdiInformationOutline" :size="15" />
                    </span>
                  </div>
                  <UiSegmented
                    :model-value="selectedSequence.deadZoneFill ?? 'background'"
                    :options="deadZoneFillOptions"
                    @update:model-value="setSelectedSequenceDeadZoneFill($event as DeadZoneFill)"
                  />
                </div>
              </template>
              <UiSlider
                v-if="(selectedSequence.multiplex ?? 'angle') !== 'sectors'"
                :model-value="selectedSequence.tiltDeg"
                :label="t('holo.tiltRange')"
                :min="1"
                :max="MAX_TRANSFORM_TILT_DEG"
                :step="0.5"
                :format="(x) => t('holo.tiltRangeWords', { n: x })"
                :ends="[t('holo.tiltLow'), t('holo.tiltHigh')]"
                @pointerdown="beginControlEdit"
                @update:model-value="setSelectedSequenceTilt"
              />
              <UiSlider
                v-if="selectedSequence.multiplex === 'radialStrips' || selectedSequence.multiplex === 'hogelGrid'"
                :model-value="selectedSequence.stripWidthMm ?? DEFAULT_SEQUENCE_STRIP_MM"
                :label="t('holo.seqStripWidth')"
                :min="0.2"
                :max="4"
                :step="0.05"
                :format="(x) => `${x.toFixed(2)} mm`"
                :ends="[t('holo.seqStripFine'), t('holo.seqStripWide')]"
                @pointerdown="beginControlEdit"
                @update:model-value="setSelectedSequenceStripWidth"
              />
              <UiSlider
                :model-value="selectedSequence.suppression ?? DEFAULT_SEQUENCE_SUPPRESSION"
                :label="t('holo.seqSuppression')"
                :min="0"
                :max="2"
                :step="0.05"
                :format="(x) => x.toFixed(2)"
                :ends="[t('holo.seqSuppressionLow'), t('holo.seqSuppressionHigh')]"
                @pointerdown="beginControlEdit"
                @update:model-value="setSelectedSequenceSuppression"
              />
              <UiSlider
                :model-value="selectedSequence.exposure ?? DEFAULT_PICTURE_EXPOSURE"
                :label="t('holo.seqExposure')"
                :min="0.3"
                :max="1.5"
                :step="0.05"
                :ends="[t('holo.pictureExposureLow'), t('holo.pictureExposureHigh')]"
                @pointerdown="beginControlEdit"
                @update:model-value="setSelectedSequenceExposure"
              />
              <div class="image-controls" @pointerdown.capture="beginControlEdit">
                <LayerPlace :layer="selectedSequence" @reset="resetSequence" />
                <UiAdvanced :label="t('holo.toneEffects')">
                  <LayerLook :layer="selectedSequence" />
                </UiAdvanced>
              </div>
            </section>

          <section v-if="selectedObj" class="section">
            <div class="title row">
              <span class="grow ellipsis">{{ selectedObj.name }}</span>
              <a class="action-link" role="button" tabindex="0" @click="resetSelected" @keydown.enter="resetSelected">{{ t('holo.reset') }}</a>
            </div>
            <div v-if="pickedModels.length > 1" class="small muted">{{ t('holo.pickedModels', { n: pickedModels.length }) }}</div>
            <UiSegmented :model-value="selectedObj.mode" :options="calcModeOptions" @update:model-value="setSelectedMode($event as HoloMode)" />
            <UiSwitch :model-value="!!selectedObj.colour" @update:model-value="setSelectedModelColour">{{ t('holo.modelColour') }}</UiSwitch>
            <!-- Kept per position: its models are solved together. -->
            <UiSlider
              :model-value="neutralNow"
              :label="t('holo.chroma')"
              :min="0"
              :max="3"
              :step="0.05"
              :ends="[t('holo.chromaLow'), t('holo.chromaHigh')]"
              @pointerdown="beginControlEdit"
              @update:model-value="setNeutral"
            />
            <UiSlider
              v-if="selectedObj.mode === 'real'"
              :model-value="selectedObj.parallax"
              :label="t('holo.parallax')"
              :min="1"
              :max="6"
              :step="0.1"
              :format="(x) => t('holo.times', { n: x.toFixed(1) })"
              :ends="[t('holo.parallaxLow'), t('holo.parallaxHigh')]"
              @pointerdown="beginControlEdit"
              @update:model-value="setSelectedParallax"
            />
            <UiSlider
              v-else
              :model-value="selectedTilt"
              :label="t('holo.tiltRange')"
              :min="1"
              :max="MAX_TRANSFORM_TILT_DEG"
              :step="0.5"
              :format="(x) => t('holo.tiltRangeWords', { n: x })"
              :ends="[t('holo.tiltLow'), t('holo.tiltHigh')]"
              @pointerdown="beginControlEdit"
              @update:model-value="setSelectedTilt"
            />
            <UiSwitch v-model="modelExact">{{ t('holo.exactEdit') }}</UiSwitch>
            <template v-if="!modelExact">
              <UiSlider
                :model-value="selectedObj.positionMm[2]"
                :label="t('holo.depth')"
                :min="-30"
                :max="30"
                :step="0.5"
                :format="(v) => formatDepthWords(v, t)"
                @pointerdown="beginControlEdit"
                @update:model-value="setSelectedDepth"
              />
              <UiSlider
                v-for="(axis, idx) in SIZE_AXES"
                :key="axis"
                :model-value="selectedObj.scaleMm[idx]"
                :label="t(axis)"
                :min="2"
                :max="60"
                :step="1"
                :format="mm"
                @pointerdown="beginControlEdit"
                @update:model-value="(v) => setSelectedScale(idx, v)"
              />
            </template>
            <template v-else>
              <div class="field">
                <span class="small muted">{{ t('holo.pos') }}</span>
                <div class="num-grid">
                  <label v-for="(axis, idx) in ['X', 'Y', 'Z']" :key="axis" class="num-field">
                    <span class="small muted">{{ axis }}</span>
                    <input
                      type="number"
                      class="num-input mono"
                      :value="selectedObj.positionMm[idx]"
                      step="0.5"
                      @focus="beginControlEdit"
                      @change="setSelectedPosAxis(idx, $event)"
                    />
                  </label>
                </div>
              </div>
              <div class="field">
                <span class="small muted">{{ t('holo.rot') }}</span>
                <div class="num-grid">
                  <label v-for="(axis, idx) in ['X', 'Y', 'Z']" :key="axis" class="num-field">
                    <span class="small muted">{{ axis }}</span>
                    <input
                      type="number"
                      class="num-input mono"
                      :value="selectedObj.rotationDeg[idx]"
                      step="5"
                      @focus="beginControlEdit"
                      @change="setSelectedRotAxis(idx, $event)"
                    />
                  </label>
                </div>
              </div>
              <div class="field">
                <span class="small muted">{{ t('holo.size') }} (mm)</span>
                <div class="num-grid">
                  <label v-for="(axis, idx) in ['X', 'Y', 'Z']" :key="axis" class="num-field">
                    <span class="small muted">{{ axis }}</span>
                    <input
                      type="number"
                      class="num-input mono"
                      :value="selectedObj.scaleMm[idx]"
                      min="2"
                      max="120"
                      step="1"
                      @focus="beginControlEdit"
                      @change="setSelectedScaleInput(idx, $event)"
                    />
                  </label>
                </div>
              </div>
            </template>
            <template v-if="selectedObj.mode === 'transform'">
              <div class="field">
                <span class="small muted">{{ t('holo.motionPreset') }}</span>
                <UiSelect
                  :model-value="selectedObj.motion.preset"
                  :label="t('holo.motionPreset')"
                  :options="motionPresetOptions"
                  @update:model-value="setMotionPreset($event as MotionPresetId)"
                />
              </div>
              <div v-if="selectedObj.motion.vars.length || selectedObj.motion.preset === 'custom'" class="field">
                <div class="title row">
                  <span class="grow small muted">{{ t('holo.motionVars') }}</span>
                  <a v-if="selectedObj.motion.preset === 'custom'" class="action-link" role="button" tabindex="0" @click="addMotionVar" @keydown.enter="addMotionVar">{{ t('holo.motionAddVar') }}</a>
                </div>
                <div v-for="(mv, i) in selectedObj.motion.vars" :key="i" class="var-row">
                  <input
                    v-if="selectedObj.motion.preset === 'custom'"
                    type="text"
                    class="num-input mono"
                    spellcheck="false"
                    autocomplete="off"
                    :value="mv.name"
                    :aria-label="t('holo.motionVarName')"
                    @change="setMotionVarName(i, $event)"
                  />
                  <span v-else class="var-name mono small">{{ mv.name }}</span>
                  <input
                    type="number"
                    class="num-input mono"
                    step="any"
                    :value="mv.value"
                    :aria-label="mv.name"
                    @focus="beginControlEdit"
                    @change="setMotionVarValue(i, $event)"
                  />
                  <UiButton v-if="selectedObj.motion.preset === 'custom'" icon-only variant="ghost" :icon="mdiTrashCanOutline" :aria-label="t('holo.delete')" :data-tooltip="t('holo.delete')" @click="removeMotionVar(i)" />
                </div>
              </div>
              <div v-if="motionError" class="notice warn">
                <UiIcon :path="mdiAlertOutline" />
                <div class="grow">{{ motionError }}</div>
              </div>
            </template>
            <UiAdvanced v-if="selectedObj.mode === 'transform'" :label="t('holo.motionMatrix')" :open="selectedObj.motion.preset === 'custom' || matrixOpen" @update:open="matrixOpen = $event">
              <div class="field">
                <div class="mat-grid">
                  <input
                    v-for="(expr, idx) in motionDraft"
                    :key="idx"
                    type="text"
                    class="mat-input mono"
                    spellcheck="false"
                    autocomplete="off"
                    :value="expr"
                    :readonly="selectedObj.motion.preset !== 'custom'"
                    :aria-label="`${t('holo.motionMatrix')} ${Math.floor(idx / 4) + 1},${(idx % 4) + 1}`"
                    :data-tooltip="expr"
                    data-tooltip-overflow
                    @input="onMotionCellInput(idx, $event)"
                    @blur="commitMotionMatrix"
                    @change="commitMotionMatrix"
                    @keydown.enter.prevent="commitMotionMatrix"
                  />
                </div>
              </div>
            </UiAdvanced>
            <UiAdvanced :label="t('holo.drawing')">
              <UiSlider
                :model-value="selectedObj.style.lines"
                :label="t('holo.lines')"
                :min="0"
                :max="1"
                :step="0.05"
                :ends="[t('holo.linesLow'), t('holo.linesHigh')]"
                @pointerdown="beginControlEdit"
                @update:model-value="(v) => setSelectedStyle('lines', v)"
              />
              <UiSlider
                :model-value="selectedObj.style.shading"
                :label="t('holo.shading')"
                :min="0"
                :max="1"
                :step="0.05"
                :ends="[t('holo.shadingLow'), t('holo.shadingHigh')]"
                @pointerdown="beginControlEdit"
                @update:model-value="(v) => setSelectedStyle('shading', v)"
              />
              <UiSlider
                :model-value="selectedObj.style.texture"
                :label="t('holo.texture')"
                :min="0"
                :max="1"
                :step="0.05"
                :ends="[t('holo.textureLow'), t('holo.textureHigh')]"
                @pointerdown="beginControlEdit"
                @update:model-value="(v) => setSelectedStyle('texture', v)"
              />
            </UiAdvanced>
          </section>
            </UiSection>
            </UiAccordion>
          </UiSection>

          <!-- Files in the inner ring: the disc also works as a data disc. -->
          <UiSection name="data" :icon="mdiHarddisk" :title="t('holo.data')">
            <template #actions>
              <UiButton icon-only variant="ghost" :icon="mdiFilePlusOutline" :aria-label="t('holo.dataAddFiles')" :data-tooltip="t('holo.dataAddFiles')" @click="addDataFiles" />
              <UiButton icon-only variant="ghost" :icon="mdiFolderPlusOutline" :aria-label="t('holo.dataAddFolder')" :data-tooltip="t('holo.dataAddFolder')" @click="addDataFolder" />
            </template>
            <div v-if="dataSources.length" class="obj-list">
              <div v-for="src in dataSources" :key="src.path" class="obj-row">
                <span class="thumb"><UiIcon :path="mdiFileOutline" :size="16" class="muted" /></span>
                <span class="grow ellipsis" :data-tooltip="src.path">{{ fileBaseName(src.path) }}</span>
                <span class="obj-tools">
                  <UiButton icon-only variant="ghost" :icon="mdiTrashCanOutline" :aria-label="t('holo.delete')" :data-tooltip="t('holo.delete')" @click="removeDataSource(src.path)" />
                </span>
              </div>
            </div>
            <!-- Read like the sliders: a name on the left, its value in even-width digits on the right. -->
            <div v-if="dataSummary" class="data-facts">
              <div class="fact-row">
                <span>{{ t('holo.dataUsed') }}</span>
                <span class="mono muted">{{ scene.data?.outerMm == null ? bytesText(dataSummary.bytes) : `${bytesText(dataSummary.bytes)} / ${bytesText(dataSummary.capacityBytes)}` }}</span>
              </div>
              <div v-if="scene.data?.outerMm != null" class="meter"><i :style="{ width: `${Math.min(100, (100 * dataSummary.bytes) / Math.max(1, dataSummary.capacityBytes))}%` }" /></div>
              <div v-else class="fact-row">
                <span>{{ t('holo.dataOuter') }}</span>
                <span class="mono muted">{{ mm1(dataSummary.outerMm) }}</span>
              </div>
            </div>
            <div v-if="dataError" class="notice danger">
              <UiIcon :path="mdiAlertOutline" />
              <div class="grow">{{ dataError }}</div>
            </div>
            <UiAdvanced v-model:open="dataAdvanced">
              <UiSwitch :model-value="scene.data?.outerMm == null" @update:model-value="setDataAuto">{{ t('holo.dataAuto') }}</UiSwitch>
              <UiSlider
                v-if="scene.data?.outerMm != null"
                :model-value="scene.data.outerMm"
                :label="t('holo.dataOuter')"
                :min="dataMinMm"
                :max="dataMaxMm"
                :step="0.1"
                :format="mm1"
                @pointerdown="beginControlEdit"
                @update:model-value="setDataOuter"
              />
            </UiAdvanced>
          </UiSection>

          <!-- The lamp and where you look from, shared by every position. -->
          <UiSection name="lighting" :icon="mdiLightbulbOutline" :title="t('holo.lighting')">
            <div class="location-row">
              <UiSelect class="grow" :model-value="opts.lampPreset" :label="t('holo.lampPosition')" :options="lampPresetOptions" @update:model-value="setLampPreset" />
              <UiButton v-if="opts.lampPreset === 'custom'" icon-only variant="ghost" :icon="mdiContentSaveOutline" :aria-label="t('holo.saveLamp')" :data-tooltip="t('holo.saveLamp')" @click="openSaveLamp" />
              <UiButton v-else-if="opts.lampPreset.startsWith('user:')" icon-only variant="ghost" :icon="mdiTrashCanOutline" :aria-label="t('holo.deleteLamp')" :data-tooltip="t('holo.deleteLamp')" @click="removeUserLamp" />
            </div>
            <UiSlider :model-value="opts.lampAzimuthDeg" :label="t('holo.azimuth')" :min="0" :max="359" :step="1" :format="degInt" @pointerdown="beginControlEdit" @update:model-value="setLampAzimuth" />
            <UiSlider :model-value="opts.lampRadiusMm" :label="t('holo.lampRadius')" :min="0" :max="LAMP_REACH_MM" :step="5" :format="cm" @pointerdown="beginControlEdit" @update:model-value="setLampRadius" />
            <UiSlider :model-value="opts.lampMm[2]" :label="t('holo.lampUp')" :min="LAMP_MIN_UP_MM" :max="LAMP_MAX_UP_MM" :step="5" :format="cm" @pointerdown="beginControlEdit" @update:model-value="setLampUp" />
            <UiSlider
              :model-value="opts.distanceMm"
              :label="t('holo.distance')"
              :min="150"
              :max="600"
              :step="10"
              :format="mm"
              @pointerdown="beginControlEdit"
              @update:model-value="setDistance"
            />
            <UiSwitch v-model="showEye">{{ t('holo.showEye') }}</UiSwitch>
            <UiSwitch :model-value="opts.fiducial" @update:model-value="setFiducial">{{ t('holo.fiducial') }}</UiSwitch>
          </UiSection>

          <!-- External bridges: Blender and Koikatsu Sunshine live sync & quick actions. -->
          <UiSection name="bridge" :icon="mdiConnection" :title="t('holo.bridgeTitle')">
            <template #actions>
              <UiButton
                icon-only
                variant="ghost"
                :icon="mdiRefresh"
                :disabled="bridgeBusy"
                :aria-label="t('settings.bridgeRefresh')"
                :data-tooltip="t('settings.bridgeRefresh')"
                @click="refreshBridgeStatus"
              />
              <UiButton
                icon-only
                variant="ghost"
                :icon="mdiCogOutline"
                :aria-label="t('holo.bridgeOpenSettings')"
                :data-tooltip="t('holo.bridgeOpenSettings')"
                @click="s.view = 'settings'"
              />
            </template>
            <div class="fact-row">
              <span>{{ t('settings.bridgeStatus') }}</span>
              <span class="mono muted small">
                {{
                  bridgeBlender?.bridgeRunning
                    ? `127.0.0.1:${bridgeBlender.port ?? 47821}`
                    : bridgeBlender?.lastError || t('settings.bridgeStopped')
                }}
              </span>
            </div>
            <div class="bridge-group">
              <div class="bridge-head">
                <span class="grow">{{ t('holo.bridgeBlenderTitle') }}</span>
                <span class="small bridge-state" :class="{ ok: bridgeBlender?.addonInstalled, muted: !bridgeBlender?.addonInstalled }">
                  {{
                    !bridgeBlender?.blenderDetected
                      ? t('holo.bridgeNotDetected')
                      : bridgeBlender.addonInstalled
                        ? t('holo.bridgeReady')
                        : t('holo.bridgeNeedInstall')
                  }}
                </span>
                <span
                  class="muted info-tip"
                  tabindex="0"
                  :aria-label="t('holo.bridgeBlenderHint')"
                  :data-tooltip="t('holo.bridgeBlenderHint')"
                >
                  <UiIcon :path="mdiInformationOutline" :size="15" />
                </span>
              </div>
              <div class="bridge-actions">
                <UiButton variant="soft" :icon="mdiPlay" :disabled="bridgeBusy || !bridgeBlender?.blenderDetected" @click="launchBlenderApp">
                  {{ t('holo.bridgeBlenderLaunch') }}
                </UiButton>
                <UiButton variant="soft" :icon="mdiCubeOutline" :disabled="loadingMesh || !!s.job" @click="importBlendFromPicker">
                  {{ t('holo.bridgeBlenderImport') }}
                </UiButton>
                <UiButton
                  v-if="bridgeBlender?.blenderDetected && !bridgeBlender?.addonInstalled"
                  variant="solid"
                  :icon="mdiPuzzleOutline"
                  :disabled="bridgeBusy"
                  @click="installBlenderFromPanel"
                >
                  {{ t('holo.bridgeBlenderInstall') }}
                </UiButton>
              </div>
            </div>
            <div class="bridge-group">
              <div class="bridge-head">
                <span class="grow">{{ t('holo.bridgeKoikatsuTitle') }}</span>
                <span class="small bridge-state" :class="{ ok: bridgeKoikatsu?.pluginInstalled, muted: !bridgeKoikatsu?.pluginInstalled }">
                  {{
                    !bridgeKoikatsu?.gameDetected
                      ? t('holo.bridgeNotDetected')
                      : bridgeKoikatsu.pluginInstalled
                        ? t('holo.bridgeReady')
                        : t('holo.bridgeNeedInstall')
                  }}
                </span>
                <span
                  class="muted info-tip"
                  tabindex="0"
                  :aria-label="t('holo.bridgeKoikatsuHint')"
                  :data-tooltip="t('holo.bridgeKoikatsuHint')"
                >
                  <UiIcon :path="mdiInformationOutline" :size="15" />
                </span>
              </div>
              <div class="bridge-actions">
                <UiButton variant="soft" :icon="mdiPlay" :disabled="bridgeBusy || !bridgeKoikatsu?.studioExe" @click="launchKoikatsuApp('studio')">
                  {{ t('settings.koikatsuLaunchStudio') }}
                </UiButton>
                <UiButton variant="soft" :icon="mdiPlay" :disabled="bridgeBusy || !bridgeKoikatsu?.gameExe" @click="launchKoikatsuApp('game')">
                  {{ t('settings.koikatsuLaunchGame') }}
                </UiButton>
                <UiButton
                  v-if="bridgeKoikatsu?.gameDetected && bridgeKoikatsu?.bepinexInstalled && !bridgeKoikatsu?.pluginInstalled"
                  variant="solid"
                  :icon="mdiPuzzleOutline"
                  :disabled="bridgeBusy"
                  @click="installKoikatsuFromPanel"
                >
                  {{ t('holo.bridgeKoikatsuInstall') }}
                </UiButton>
              </div>
            </div>
          </UiSection>

        </UiAccordion>
      </div>

      <div v-if="!isDvd" class="notice warn">
        <UiIcon :path="mdiAlertOutline" />
        <div class="grow">{{ t('holo.needDvd') }}</div>
      </div>
      <div v-else-if="sizeMismatch" class="notice warn">
        <UiIcon :path="mdiAlertOutline" />
        <div class="grow">{{ t('holo.sizeMismatch', { design: designSize, preset: presetSize ?? 12 }) }}</div>
      </div>

      <div class="actions">
        <UiButton
          variant="solid"
          size="lg"
          :icon="mdiFire"
          :disabled="!canBurn"
          @click="burnDesign"
        >
          {{ t('holo.burn') }}
        </UiButton>
        <UiButton variant="ghost" size="lg" :disabled="!canBurn" @click="exportDesignIso">{{ t('carve.export') }}</UiButton>
      </div>

      <p class="small muted cd-hint">
        {{ t('holo.cdHint') }}
        <a class="cd-link" role="button" tabindex="0" @click="s.view = 'carve'" @keydown.enter.prevent="s.view = 'carve'" @keydown.space.prevent="s.view = 'carve'">{{ t('holo.cdLink') }}</a>
      </p>
    </aside>

    <!-- Centre stage: Edit | Preview -->
    <div v-show="!home" class="stage">
      <header class="stage-bar">
        <UiSegmented v-model="tab" class="mode-seg" :options="tabOptions" :data-tooltip="t('holo.toggleViewKey')" />
        <span class="grow" />
        <div class="toolbar">
          <UiButton icon-only variant="ghost" :icon="mdiCloseBoxOutline" :aria-label="t('holo.closeDesign')" :data-tooltip="t('holo.closeDesign')" @click="guardUnsaved(closeDesign)" />
          <UiButton icon-only variant="ghost" :icon="mdiFolderOpenOutline" :aria-label="t('holo.openDesign')" :data-tooltip="`${t('holo.openDesign')} (${modKey}O)`" @click="guardUnsaved(openDesign)" />
          <UiButton icon-only variant="ghost" :icon="mdiContentSaveOutline" :aria-label="t('holo.saveDesign')" :data-tooltip="`${t('holo.saveDesign')} (${modKey}S)`" @click="saveDesign()" />
          <UiButton icon-only variant="ghost" :icon="mdiShapePlusOutline" :aria-label="t('holo.saveAsTemplate')" :data-tooltip="t('holo.saveAsTemplate')" @click="saveAsTemplate()" />
          <UiButton icon-only variant="ghost" :icon="mdiEarthArrowUp" :aria-label="t('holo.submitTemplate')" :data-tooltip="t('holo.submitTemplate')" @click="submitTemplate" />
        </div>

        <Transition name="bar" mode="out-in">
        <div v-if="shownTab === 'edit'" class="toolbar" role="toolbar" :aria-label="t('holo.modeEdit')">
          <UiButton
            icon-only
            :variant="gizmoMode === 'all' ? 'soft' : 'ghost'"
            :icon="mdiAxisArrow"
            :aria-label="t('holo.transformAll')"
            :aria-pressed="gizmoMode === 'all'"
            :data-tooltip="t('holo.transformAll')"
            @click="gizmoMode = 'all'"
          />
          <UiButton
            icon-only
            :variant="gizmoMode === 'translate' ? 'soft' : 'ghost'"
            :icon="mdiCursorMove"
            :aria-label="t('holo.move')"
            :aria-pressed="gizmoMode === 'translate'"
            :data-tooltip="t('holo.move')"
            @click="gizmoMode = 'translate'"
          />
          <UiButton
            icon-only
            :variant="gizmoMode === 'rotate' ? 'soft' : 'ghost'"
            :icon="mdiRotateOrbit"
            :aria-label="t('holo.rotate')"
            :aria-pressed="gizmoMode === 'rotate'"
            :data-tooltip="t('holo.rotate')"
            @click="gizmoMode = 'rotate'"
          />
          <UiButton
            icon-only
            :variant="gizmoMode === 'scale' ? 'soft' : 'ghost'"
            :icon="mdiResize"
            :aria-label="t('holo.scaleTool')"
            :aria-pressed="gizmoMode === 'scale'"
            :data-tooltip="t('holo.scaleTool')"
            @click="gizmoMode = 'scale'"
          />
          <span class="sep" aria-hidden="true" />
          <UiButton
            icon-only
            :variant="snap ? 'soft' : 'ghost'"
            :icon="mdiGrid"
            :aria-label="t('holo.snap')"
            :aria-pressed="snap"
            :data-tooltip="t('holo.snap')"
            @click="snap = !snap"
          />
          <UiButton
            icon-only
            :variant="isolate ? 'soft' : 'ghost'"
            :icon="mdiImageFilterCenterFocus"
            :aria-label="t('holo.isolate')"
            :aria-pressed="isolate"
            :data-tooltip="`${t('holo.isolate')} (H)`"
            @click="isolate = !isolate"
          />
          <span class="sep" aria-hidden="true" />
          <UiButton
            icon-only
            variant="ghost"
            :icon="mdiUndo"
            :disabled="!undoStack.length"
            :aria-label="t('holo.undo')"
            :data-tooltip="`${t('holo.undo')} (${modKey}Z)`"
            @click="undo"
          />
          <UiButton
            icon-only
            variant="ghost"
            :icon="mdiRedo"
            :disabled="!redoStack.length"
            :aria-label="t('holo.redo')"
            :data-tooltip="`${t('holo.redo')} (⇧${modKey}Z)`"
            @click="redo"
          />
          <span class="sep" aria-hidden="true" />
          <UiButton
            icon-only
            variant="ghost"
            :icon="mdiContentCopy"
            :disabled="!selectedObj && !selectedImage && !selectedSequence && !selectedCrop"
            :aria-label="t('holo.duplicate')"
            :data-tooltip="`${t('holo.duplicate')} (${modKey}D)`"
            @click="duplicateSelected"
          />
          <UiButton
            icon-only
            variant="ghost"
            :icon="mdiTrashCanOutline"
            :disabled="!selectedObj && !selectedImage && !selectedSequence && !selectedCrop"
            :aria-label="t('holo.delete')"
            :data-tooltip="t('holo.delete')"
            @click="deleteSelected"
          />
          <span class="sep" aria-hidden="true" />
          <UiButton
            icon-only
            variant="ghost"
            :icon="mdiCrosshairsGps"
            :disabled="!selectedId"
            :aria-label="t('holo.focus')"
            :data-tooltip="t('holo.focus')"
            @click="viewportRef?.focusSelected()"
          />
          <UiButton
            icon-only
            variant="ghost"
            :icon="mdiRestore"
            :aria-label="t('holo.resetCamera')"
            :data-tooltip="t('holo.resetCamera')"
            @click="viewportRef?.resetCamera()"
          />
          <template v-if="isDev">
            <span class="sep" aria-hidden="true" />
            <UiButton icon-only variant="ghost" :icon="mdiImageOutline" aria-label="Thumbnail (dev)" data-tooltip="Thumbnail (dev)" @click="devThumb" />
          </template>
        </div>

        <div v-else class="toolbar">
          <span class="mono muted small">{{ previewReadout }}</span>
        </div>
        </Transition>
      </header>

      <!-- Edit viewport -->
      <Transition name="stage">
      <div v-show="shownTab === 'edit'" class="stage-body">
        <HoloViewport3D
          ref="viewportRef"
          :objects="drawnModels"
          :positions="scene.positions"
          :position-id="positionId"
          :meshes="meshCache"
          :selected-id="selectedId"
          :group-ids="itemPicks"
          :mode="gizmoMode"
          :snap="snap"
          :inner-radius-mm="radii.inner"
          :data-outer-mm="dataSummary?.outerMm"
          :outer-radius-mm="radii.outer"
          :lamp-mm="opts.lampMm"
          :show-light="openGroup === 'lighting' || selectedId === LAMP_ID"
          :show-eye="showEye"
          :distance-mm="opts.distanceMm"
          :eye-offset-mm="opts.eyeOffsetMm"
          :preview-t="previewT"
          :images="drawnPictures"
          :sequences="drawnSequences"
          :thumbnails="thumbnails"
          :selected-image-id="selectedImageId"
          :selected-crop-id="selectedCropId"
          :isolate="isolate"
          :zones="zones"
          :zones-spin="zonesSpin"
          @select="selectObject"
          @select-image="choosePicture"
          @image-transform="onImageTransform"
          @crop-transform="onCropTransform"
          @position="goToPosition"
          @transform-start="onTransformStart"
          @transform-change="onTransformChange"
        />
        <div v-if="dropHover" class="drop-scrim">
          <UiIcon :path="mdiCubeOutline" :size="28" />
          <span>{{ t('holo.dropHint') }}</span>
        </div>
        <div v-if="!hasItems && !loadingMesh" class="hint">{{ t('holo.dropHint') }}</div>
        <div v-if="loadingMesh" class="hint">{{ t('holo.loadingModel') }}</div>
        <div class="float left small muted gestures edit-gestures">
          <span v-for="g in editGestures" :key="g.text" class="gesture"><UiIcon :path="g.icon" :size="16" />{{ g.text }}</span>
        </div>
        <div v-if="zones !== 'crop' || isCropped" class="float legend small muted" aria-hidden="true">
          <Transition name="zone-name" mode="out-in">
            <span v-if="zones === 'depth' || zones === 'colour'" :key="zones" class="legend-name">{{ t(zones === 'colour' ? 'holo.legendColour' : 'holo.legendDepth') }}</span>
          </Transition>
          <span class="scale" :class="{ 'one-col': zones === 'crop' }">
            <template v-if="zones === 'depth' || zones === 'colour'">
              <i class="ramp" />
              <i class="unusable" />
              <i class="cropped" />
              <span>{{ t('holo.legendGood') }}</span>
              <span>{{ t('holo.legendFair') }}</span>
              <span>{{ t('holo.legendPoor') }}</span>
              <span>{{ t('holo.legendNone') }}</span>
              <span>{{ t('holo.crop') }}</span>
            </template>
            <template v-else>
              <i class="cropped" />
              <span>{{ t('holo.crop') }}</span>
            </template>
          </span>
        </div>
      </div>
      </Transition>

      <!-- Preview: drag round the disc to turn it, move across it to tilt it -->
      <Transition name="stage">
      <div v-show="shownTab === 'preview'" class="stage-body">
        <HoloPreview v-if="previewVisited" v-model:turn="lookTurn" v-model:preview-t="previewT" :mode="previewMode.mode" :active="tab === 'preview' && hasPreviewSource" :weights="weights" :tables="tables" :inner-radius-mm="radii.inner" :outer-radius-mm="radii.outer" :lamp-mm="opts.lampMm" :distance-mm="opts.distanceMm" :eye-offset-mm="opts.eyeOffsetMm" :tilt-deg="previewMode.tiltDeg" />
        <div v-if="!hasPreviewSource" class="hint">{{ t('holo.previewEmpty') }}</div>
        <div v-if="previewBusy" class="float small muted">{{ t('holo.previewSolve') }}</div>
        <div v-if="hasPreviewSource" class="float left small muted gestures">
          <span v-for="g in previewGestures" :key="g.text" class="gesture"><UiIcon :path="g.icon" :size="16" />{{ g.text }}</span>
        </div>
      </div>
      </Transition>
    </div>
    <NewDesignDialog v-if="wizardOpen" :create="startDesign" :pick="wizardPick" :name-error="designNameError" :join-path="joinFolderPath" @close="wizardOpen = false; wizardPick = undefined" />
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
    <UiDialog v-if="lampNaming" :title="t('holo.saveLamp')" @close="lampNaming = false">
      <label class="field">
        <span class="small muted">{{ t('holo.lampName') }}</span>
        <input ref="lampNameInput" v-model="lampName" class="text-input" maxlength="40" autocomplete="off" @keydown.enter.prevent="submitSaveLamp" @keydown.escape="lampNaming = false" />
      </label>
      <template #actions>
        <UiButton variant="ghost" @click="lampNaming = false">{{ t('common.cancel') }}</UiButton>
        <UiButton variant="solid" :disabled="!lampName.trim()" @click="submitSaveLamp">{{ t('common.save') }}</UiButton>
      </template>
    </UiDialog>
    <UiDialog v-if="saveDesignDialog && !pendingOverwrite" :title="saveDesignAsNew ? t('holo.saveDesignAs') : t('holo.saveDesign')" @close="closeSaveDesignDialog">
      <label class="field">
        <span class="small muted">{{ t('holo.designName') }}</span>
        <input
          ref="saveNameInput"
          v-model="saveDesignName"
          class="text-input"
          autocomplete="off"
          @keydown.enter.prevent="submitSaveDesign"
          @keydown.escape="closeSaveDesignDialog"
        />
        <span v-if="saveDesignNameError" class="small field-error">{{ saveDesignNameError }}</span>
      </label>
      <div class="field">
        <span class="small muted">{{ t('holo.designLocation') }}</span>
        <div class="location-row">
          <span class="grow small muted ellipsis" :data-tooltip="saveDesignLocation || undefined">{{ saveDesignLocation }}</span>
          <UiButton variant="ghost" :disabled="saveDesignBusy" @click="chooseSaveLocation">{{ t('holo.chooseLocation') }}</UiButton>
        </div>
      </div>
      <div v-if="saveDesignTargetPath" class="small muted ellipsis" :data-tooltip="saveDesignTargetPath" data-tooltip-overflow>
        {{ t('holo.willCreate', { path: saveDesignTargetPath }) }}
      </div>
      <div v-if="saveDesignError" class="notice danger">
        <UiIcon :path="mdiAlertOctagonOutline" />
        <div class="grow">{{ saveDesignError }}</div>
      </div>
      <template #actions>
        <UiButton variant="ghost" :disabled="saveDesignBusy" @click="closeSaveDesignDialog">{{ t('common.cancel') }}</UiButton>
        <UiButton variant="solid" :disabled="!canSubmitSaveDesign" @click="submitSaveDesign">{{ t('holo.save') }}</UiButton>
      </template>
    </UiDialog>
    <UiDialog v-if="pendingOverwrite" :title="t('holo.overwriteTitle')" @close="pendingOverwrite = null">
      <p>{{ t('holo.overwriteBody', { name: pendingOverwrite.name }) }}</p>
      <template #actions>
        <UiButton variant="ghost" :disabled="saveDesignBusy" @click="pendingOverwrite = null">{{ t('common.cancel') }}</UiButton>
        <UiButton variant="danger" :disabled="saveDesignBusy" @click="confirmOverwriteDesign">{{ t('holo.overwrite') }}</UiButton>
      </template>
    </UiDialog>
  </div>
</template>

<script setup lang="ts">
import { composeThumb, THUMB_DISC } from '../holo/designThumb'
import { thanksScene } from '../holo/thanksDisc'
import { mdiAlertOctagonOutline, mdiAlertOutline, mdiAxisArrow, mdiCircleOutline, mdiCircleSlice2, mdiClose, mdiCloseBoxOutline, mdiCogOutline, mdiConnection, mdiContentCopy, mdiContentCut, mdiContentSaveOutline, mdiCrosshairsGps, mdiCubeOutline, mdiCursorDefaultOutline, mdiCursorMove, mdiDotsHorizontal, mdiEarthArrowUp, mdiEyeOffOutline, mdiEyeOutline, mdiFileOutline, mdiFilePlusOutline, mdiFilmstrip, mdiFire, mdiFolderAlertOutline, mdiFolderOpenOutline, mdiFolderOutline, mdiFolderPlusOutline, mdiFolderSearchOutline, mdiGrid, mdiHarddisk, mdiImageFilterBlackWhite, mdiImageFilterCenterFocus, mdiImageOutline, mdiImagePlusOutline, mdiInformationOutline, mdiLayersOutline, mdiLightbulbOutline, mdiLinkVariant, mdiMouse, mdiMouseLeftClickOutline, mdiMouseRightClickOutline, mdiMouseScrollWheel, mdiPause, mdiPencilOutline, mdiPentagonOutline, mdiPlay, mdiPlus, mdiPuzzleOutline, mdiRedo, mdiRefresh, mdiResize, mdiRestore, mdiRotateOrbit, mdiShapePlusOutline, mdiTrashCanOutline, mdiUndo } from '@mdi/js'
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, shallowReactive, shallowRef, watch } from 'vue'
import { call, on, defaultDesignLocation, pickBlendFile, pickDataSources, pickDesign, pickFolder, pickImage, pickModel, pickSavePath, pickSequenceFiles, revealPath, openInBrowser, type RecentDesign } from '../api'
import { discSectorsFor } from '../disc'
import type { LocalTemplate } from '../holo/templates'
import type { ZoneKind } from '../holo/usability'
import HoloPreview from '../components/HoloPreview.vue'
import HoloViewport3D, { type GizmoMode } from '../components/HoloViewport3D.vue'
import UiAdvanced from '../components/UiAdvanced.vue'
import UiButton from '../components/UiButton.vue'
import UiMenuButton, { type MenuItem } from '../components/UiMenuButton.vue'
import UiIcon from '../components/UiIcon.vue'
import UiAccordion from '../components/UiAccordion.vue'
import UiSection from '../components/UiSection.vue'
import LayerLook from '../components/LayerLook.vue'
import LayerPlace from '../components/LayerPlace.vue'
import UiSegmented from '../components/UiSegmented.vue'
import UiSelect, { type UiSelectOption } from '../components/UiSelect.vue'
import UiSlider from '../components/UiSlider.vue'
import UiSwitch from '../components/UiSwitch.vue'
import {
  cylindricalToLampMm,
  DEFAULT_DATA_INNER_MM,
  DEFAULT_DATA_OUTER_MM,
  DEFAULT_DISTANCE_MM,
  DEFAULT_PICTURE_EXPOSURE,
  EYE_OFFSET_FLASH_MM,
  FLASH_DISTANCE_MM,
  REFERENCE_DVD_BIT_NM,
  LAMP_HELD_MM,
  LAMP_PRESETS,
  LAMP_ID,
  LAMP_MAX_UP_MM,
  LAMP_MIN_UP_MM,
  LAMP_REACH_MM,
  LAMP_RIGHT_MM,
  lampMmToCylindrical,
  transformTiltDeg,
  DEFAULT_TRANSFORM_TILT_DEG,
  MAX_TRANSFORM_TILT_DEG,
  MINI_DATA_OUTER_MM,
  physicalOuterOfSize,
  portraitHalfMm,
  type DiscSizeCm,
  type LampPresetId,
  type Vec3,
} from '../holo/constants'
import {
  cloneMotion,
  defaultMotion,
  evaluateMatrixSamples,
  makeMotion,
  makePresetMotion,
  MOTION_PRESET_IDS,
  VAR_NAME,
  evaluateMatrixSamples as evalMotion,
  type HoloMotion,
  type MotionVar,
  type MotionPresetId,
} from '../holo/motion'
import { decodeDisplayMesh, type DisplayMeshData } from '../holo/sampleMesh'
import {
  asMotion,
  cloneCrop,
  cloneScene,
  defaultInkStyle,
  defaultObjectPlacement,
  discRadiiMm,
  emptyScene,
  fileBaseName,
  formatDepthWords,
  freePhi,
  makeCircleCrop,
  makeCropId,
  makeMaskCrop,
  makeObjectId,
  makePolygonCrop,
  makePosition,
  makeSectorCrop,
  makeSequenceId,
  wrapDeg,
  round1,
  sceneDiscSize,
  SCENE_VERSION,
  validateScene,
  type CropKind,
  type CropSide,
  type CropMode,
  type HoloCrop,
  type HoloImage,
  type HoloInkStyle,
  DEFAULT_PARALLAX,
  DEFAULT_CROP_DEG,
  DEFAULT_SEQUENCE_STRIP_MM,
  DEFAULT_SEQUENCE_SUPPRESSION,
  type DeadZoneFill,
  type PictureColourSolver,
  type SequenceMultiplex,
  type HoloItem,
  type HoloMaskCrop,
  type HoloMode,
  type HoloPosition,
  type HoloSequence,
  type HoloShapeCrop,
  allModels,
  allPictures,
  allSequences,
  findModel,
  findPicture,
  isModel,
  isPicture,
  isSequence,
  placedModels,
  placedPictures,
  placedSequences,
  positionOf,
  removeItem,
  type HoloScene,
  type HoloSceneObject,
  type MaskChannel,
  CROP_SIDES,
  CROP_MODES,
  MAX_CROP_OFFSET_DEG,
} from '../holo/scene'
import { hasActiveCrop } from '../holo/cropGlsl'
import { issueOf, sizeCm } from '../catalog'
import { t } from '../i18n'
import { notifyError, notifySuccess } from '../notices'
import { useProcess, type DiscPicture, type StepContext, type ViewingSetup } from '../stores/process'
import { COMPOSE_SECONDS } from '../etaModel'
import { useStudio, type BlenderImportPayload, type BlenderSceneCommand } from '../stores/studio'
import type { ArtworkAnalysis, DiscGeometryPreset } from '../types'
import { copyLayer, makeLayer, resetPlacement } from '../layers'
import { placedGroup, useListDrag } from '../holo/listDrag'
import { MAX_LAYERS } from '../discRenderer'
import { deleteUserLamp, saveUserLamp, userLamps } from '../holo/userLamps'
import { lampPresetOf } from '../holo/lampMatch'
import { submissionUrl } from '../holo/community'
import NewDesignDialog, { type DesignStart, type DesignTarget } from '../components/NewDesignDialog.vue'
import UiDialog from '../components/UiDialog.vue'


const MAX_HISTORY = 60
const mac = navigator.userAgent.includes('Mac')
const modKey = mac ? '⌘' : 'Ctrl+'

/** Reference DVD preset used only for preview when no user DVD calibration is selected yet. */
const FALLBACK_DVD_PRESET: DiscGeometryPreset = {
  id: 'preview-reference',
  driveModel: '',
  mediaId: '',
  stamperCode: '',
  totalSectors: 2295104,
  channelBitLengthNm: REFERENCE_DVD_BIT_NM,
  innerRadiusMm: DEFAULT_DATA_INNER_MM,
  outerRadiusMm: DEFAULT_DATA_OUTER_MM,
  pitchLinear: 0,
  pitchQuadratic: 0,
  pitchCubic: 0,
  basePitchUm: 0.74,
  rmsResidualDeg: 0,
  measuredSpanMm: [25.3, 56.9],
  createdAt: '',
  media: 'dvd',
}

/** Reference 8 cm mini DVD preset used only for preview when no matching 8 cm DVD calibration is selected. */
const FALLBACK_MINI_DVD_PRESET: DiscGeometryPreset = {
  ...FALLBACK_DVD_PRESET,
  id: 'preview-reference-8cm',
  totalSectors: 713936,
  outerRadiusMm: MINI_DATA_OUTER_MM,
  measuredSpanMm: [25.3, 37.5],
}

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
const selectedId = ref<string | null>(null)
/** Whether the edit view draws the eye colour pictures are solved for: a view setting, not saved. */
const showEye = ref(false)
/** The settings group open in the side panel. */
const openGroup = ref('positions')
/** Which part of the position group is open: its crops or its contents. */
const positionPart = ref('contents')
/** Opens the position group at `part`, where the picked crop, model or picture is set. */
function openPositionPart(part: 'crops' | 'contents') {
  openGroup.value = 'positions'
  positionPart.value = part
}
watch(selectedId, (id) => { if (id) openPositionPart('contents') })

const MAX_POSITIONS = 24
const positionId = ref(scene.value.positions[0].id)
const position = computed(() => scene.value.positions.find((q) => q.id === positionId.value) ?? scene.value.positions[0])
/** Every model, picture and sequence in the design, whichever position holds it. */
const sceneModels = computed(() => allModels(scene.value))
const scenePictures = computed(() => allPictures(scene.value))
const sceneSequences = computed(() => allSequences(scene.value))
const hasItems = computed(() => scene.value.positions.some((q) => q.items.length > 0))
/** What the viewport draws, each with the position holding it. */
const drawnModels = computed(() => placedModels(scene.value))
const drawnPictures = computed(() => placedPictures(scene.value))
const drawnSequences = computed(() => placedSequences(scene.value))
const positionObjects = computed(() => position.value.items.filter(isModel))
/** Positions that want some of the same disc. */
/** The angle at the top in the preview. */
const lookTurn = ref(0)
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

// Undo / Redo history stacks
const undoStack = ref<HoloScene[]>([])
const redoStack = ref<HoloScene[]>([])

// Shared hologram optical parameters
const opts = reactive<{
  lampPreset: string
  lampMm: Vec3
  lampAzimuthDeg: number
  lampRadiusMm: number
  distanceMm: number
  eyeOffsetMm: [number, number]
  fiducial: boolean
  chromaWeight: number
  exposure: number
}>({
  lampPreset: 'held',
  lampMm: [...LAMP_HELD_MM],
  lampAzimuthDeg: 90,
  lampRadiusMm: LAMP_RIGHT_MM,
  distanceMm: DEFAULT_DISTANCE_MM,
  eyeOffsetMm: [0, 0],
  fiducial: false,
  chromaWeight: 1,
  exposure: 0.6,
})

// Editor-only preview parameter for transform mode (not saved, not sent to solver).
const previewT = ref(0.5)
/** The selected model's exact position, turn and size replace its depth and size sliders. */
const modelExact = ref(false)
/** The transform matrix shown for a preset; a custom one always is. */
const matrixOpen = ref(false)
/** A model's tilt either way in transform mode (`turntable::tilt_of`). */
const tiltOf = (o: HoloSceneObject) => (o.tiltDeg > 0 ? o.tiltDeg : DEFAULT_TRANSFORM_TILT_DEG)
/**
 * How the preview and the viewing guide treat a position: as the selected model there is made,
 * else animated if any of its models is (the top one's tilt), else real parallax.
 */
function lookOf(q: HoloPosition): { mode: HoloMode; tiltDeg: number } {
  const mineModels = q.items.filter((o): o is HoloSceneObject => isModel(o) && o.visible)
  const mineSeqs = q.items.filter((seq): seq is HoloSequence => isSequence(seq) && seq.visible && seq.frames.length > 0)
  const selSeq = mineSeqs.find((seq) => seq.id === selectedImageId.value)
  if (selSeq) return selSeq.multiplex === 'sectors'
    ? { mode: 'real', tiltDeg: DEFAULT_TRANSFORM_TILT_DEG }
    : { mode: 'transform', tiltDeg: selSeq.tiltDeg || 8 }
  const selModel = mineModels.find((o) => o.id === selectedId.value)
  if (selModel) return { mode: selModel.mode, tiltDeg: tiltOf(selModel) }
  const firstSeq = mineSeqs[0]
  if (firstSeq) return firstSeq.multiplex === 'sectors'
    ? { mode: 'real', tiltDeg: DEFAULT_TRANSFORM_TILT_DEG }
    : { mode: 'transform', tiltDeg: firstSeq.tiltDeg || 8 }
  const chosen = mineModels.find((o) => o.mode === 'transform')
  return chosen ? { mode: chosen.mode, tiltDeg: tiltOf(chosen) } : { mode: 'real', tiltDeg: DEFAULT_TRANSFORM_TILT_DEG }
}
const previewMode = computed(() => lookOf(position.value))
const motionDraft = ref<string[]>([])
const motionError = ref('')

// ---- Preview state ----
const previewBusy = ref(false)
/** What the pointer does in the preview, as an icon and a few words each. */
/** What the mouse does in the edit view, as the preview lists its own. */
const editGestures = computed(() => [
  { icon: mdiMouseLeftClickOutline, text: t('holo.gesturePick') },
  { icon: mdiMouse, text: t('holo.gestureOrbit') },
  { icon: mdiMouseRightClickOutline, text: t('holo.gesturePan') },
  { icon: mdiMouseScrollWheel, text: t('holo.gestureZoom') },
])
const previewGestures = computed(() => [
  { icon: mdiMouseLeftClickOutline, text: t('holo.gestureDrag') },
  { icon: mdiMouseScrollWheel, text: t('holo.gestureWheel') },
  { icon: mdiCursorDefaultOutline, text: t('holo.gestureTilt') },
])
let previewTimer = 0

// ---- Derived values ----
const designSize = computed<DiscSizeCm>(() => sceneDiscSize(scene.value))
const presetSize = computed<DiscSizeCm | null>(() => (s.preset && s.preset.media !== 'cd' ? sizeCm(s.preset) : null))
const sizeMismatch = computed(() => presetSize.value != null && presetSize.value !== designSize.value)
const isDvd = computed(() => !!s.preset && s.preset.media !== 'cd')
const ready = computed(() => isDvd.value && !sizeMismatch.value && !s.job)
const visibleObjects = computed(() => sceneModels.value.filter((o) => o.visible))
const visibleSequences = computed(() => sceneSequences.value.filter((seq) => seq.visible && seq.frames.length > 0))
const hasPreviewSource = computed(() => visibleObjects.value.length > 0 || scenePictures.value.length > 0 || visibleSequences.value.length > 0)
const canBurn = computed(() => ready.value && hasPreviewSource.value)
const radii = computed(() => discRadiiMm(s.preset, designSize.value))
const selectedObj = computed(() => findModel(scene.value, selectedId.value) ?? null)

const discSizeOptions = [
  { value: '12', label: '12 cm' },
  { value: '8', label: '8 cm' },
]
function setDiscSize(val: string) {
  const next: DiscSizeCm = val === '8' ? 8 : 12
  if (next === designSize.value) return
  pushHistory()
  scene.value.discSizeCm = next
  sceneChanged()
}

const tabOptions = computed(() => [
  { value: 'edit', label: t('holo.modeEdit') },
  { value: 'preview', label: t('holo.modePreview') },
])
const lampPresetOptions = computed<UiSelectOption[]>(() => [
  { value: 'far', label: t('holo.lampFar') },
  { value: 'flash', label: t('holo.lampFlash') },
  { value: 'held', label: t('holo.lampHeld') },
  { value: 'farRight', label: t('holo.lampFarRight') },
  ...userLamps.value.map((l) => ({ value: l.id, label: l.name })),
  ...(opts.lampPreset === 'custom' ? [{ value: 'custom', label: t('holo.lampCustom') }] : []),
])
const pictureColourOptions = computed(() => [
  { value: 'colour', label: t('holo.pictureColour') },
  { value: 'mono', label: t('holo.pictureMono') },
])
const pictureSolverOptions = computed<UiSelectOption[]>(() => [
  { value: 'enhanced', label: t('holo.pictureSolverEnhanced') },
  { value: 'original', label: t('holo.pictureSolverOriginal') },
])
const pictureSolverHints: Record<PictureColourSolver, string> = {
  enhanced: 'holo.pictureSolverHintEnhanced',
  original: 'holo.pictureSolverHintOriginal',
}
const deadZoneFillOptions = computed(() => [
  { value: 'background', label: t('holo.seqDeadZoneBackground') },
  { value: 'spinFill', label: t('holo.seqDeadZoneSpinFill') },
])
const calcModeOptions = computed<UiSelectOption[]>(() => [
  { value: 'real', label: t('holo.calcModeReal') },
  { value: 'transform', label: t('holo.calcModeTransform') },
])
const sequenceMultiplexOptions = computed<UiSelectOption[]>(() => [
  { value: 'angle', label: t('holo.seqMultiplexAngle') },
  { value: 'sectors', label: t('holo.seqMultiplexSectors') },
  { value: 'hogelGrid', label: t('holo.seqMultiplexHogelGrid') },
  { value: 'radialStrips', label: t('holo.seqMultiplexRadialStrips') },
])
const sequenceMultiplexHints: Record<SequenceMultiplex, string> = {
  angle: 'holo.seqMultiplexHintAngle',
  radialStrips: 'holo.seqMultiplexHintRadialStrips',
  hogelGrid: 'holo.seqMultiplexHintHogelGrid',
  sectors: 'holo.seqMultiplexHintSectors',
}
const motionPresetLabels: Record<MotionPresetId, string> = {
  none: 'holo.motionNone',
  spinY: 'holo.motionSpinY',
  tiltX: 'holo.motionTiltX',
  slideX: 'holo.motionSlideX',
  grow: 'holo.motionGrow',
  custom: 'holo.motionCustom',
}
const motionPresetOptions = computed<UiSelectOption[]>(() =>
  MOTION_PRESET_IDS.map((id) => ({ value: id, label: t(motionPresetLabels[id]) })),
)

const deg = (x: number) => `${x.toFixed(1)}°`
const degInt = (x: number) => `${Math.round(x)}°`
const mm = (x: number) => t('holo.distanceUnit', { n: Math.round(x) })
const fileName = (path: string) => path.split(/[\\/]/).pop() ?? path
const previewReadout = computed(() =>
  previewMode.value.mode === 'transform'
    ? `${degInt(lookTurn.value)}  ${deg(transformTiltDeg(previewMode.value.tiltDeg, previewT.value))}`
    : degInt(lookTurn.value),
)

// ---- Data in the inner ring ----
/** What `data_area::plan` says about the area (`DataSummary`). */
interface DataSummary { files: number; bytes: number; neededMm: number; outerMm: number; pictureLost: number; capacityBytes: number }
const dataSources = computed(() => scene.value.data?.sources ?? [])
const dataSummary = ref<DataSummary | null>(null)
const dataError = ref('')
/** Open whenever the ring is set by hand, so the setting in force is never hidden. */
const dataAdvanced = ref(false)
watch(() => scene.value.data?.outerMm != null, (byHand) => byHand && (dataAdvanced.value = true), { immediate: true })
const mm1 = (x: number) => `${x.toFixed(1)} mm`
/** The ring may not be narrower than the files need, nor reach the rim. */
const dataMinMm = computed(() => Math.ceil((dataSummary.value?.neededMm ?? radii.value.inner) * 10) / 10)
const dataMaxMm = computed(() => Math.floor(radii.value.outer - 2))

function bytesText(n: number): string {
  const units = ['B', 'KB', 'MB', 'GB']
  let i = 0
  while (n >= 1024 && i < units.length - 1) { n /= 1024; i++ }
  return `${n.toFixed(i ? 1 : 0)} ${units[i]}`
}

function setData(sources: { path: string }[], outerMm: number | undefined) {
  pushHistory()
  scene.value.data = sources.length || outerMm != null ? { sources, ...(outerMm != null ? { outerMm } : {}) } : undefined
}

function addDataPaths(paths: string[]) {
  const have = new Set(dataSources.value.map((s) => s.path))
  const fresh = paths.filter((p) => !have.has(p))
  if (fresh.length) setData([...dataSources.value, ...fresh.map((path) => ({ path }))], scene.value.data?.outerMm)
}
async function addDataFiles() {
  addDataPaths(await pickDataSources())
}
async function addDataFolder() {
  const dir = await pickFolder()
  if (dir) addDataPaths([dir])
}
function removeDataSource(path: string) {
  setData(dataSources.value.filter((s) => s.path !== path), scene.value.data?.outerMm)
}
/** Automatic: the ring fits the files. Off: it starts where it is now, to be dragged wider. */
function setDataAuto(auto: boolean) {
  const start = Math.max(dataMinMm.value, Math.round((dataSummary.value?.outerMm ?? radii.value.inner + 3) * 10) / 10)
  setData([...dataSources.value], auto ? undefined : Math.min(start, dataMaxMm.value))
}
function setDataOuter(r: number) {
  if (scene.value.data) scene.value.data.outerMm = r
}

let dataAsk = 0
watch(
  [() => JSON.stringify(scene.value.data ?? null), () => activePresetForPreview()],
  async () => {
    const data = scene.value.data
    const ask = ++dataAsk
    if (!data) {
      dataSummary.value = null
      dataError.value = ''
      return
    }
    const preset = activePresetForPreview()
    try {
      const now = await call<DataSummary | null>('holo_data_area', { data, preset })
      if (ask !== dataAsk) return
      dataSummary.value = now
      dataError.value = ''
    } catch (e) {
      if (ask !== dataAsk) return
      dataError.value = String(e)
      // A ring set by hand that the files outgrew: what they need still sets the slider's minimum.
      if (data.outerMm != null) {
        const fit = await call<DataSummary | null>('holo_data_area', { data: { sources: data.sources }, preset }).catch(() => null)
        if (ask === dataAsk) dataSummary.value = fit
      }
    }
  },
  { immediate: true },
)

// ---- History helpers ----
function pushHistory() {
  undoStack.value.push(cloneScene(scene.value))
  if (undoStack.value.length > MAX_HISTORY) undoStack.value.shift()
  redoStack.value = []
}

function undo() {
  const prev = undoStack.value.pop()
  if (!prev) return
  redoStack.value.push(cloneScene(scene.value))
  scene.value = prev
  if (selectedId.value && selectedId.value !== LAMP_ID && !sceneModels.value.some((o) => o.id === selectedId.value)) {
    selectedId.value = sceneModels.value[0]?.id ?? null
  }
  if (
    selectedImageId.value &&
    !scenePictures.value.some((i) => i.id === selectedImageId.value) &&
    !sceneSequences.value.some((seq) => seq.id === selectedImageId.value)
  ) {
    selectedImageId.value = null
  }
  if (selectedCropId.value && !position.value.crops.some((c) => c.id === selectedCropId.value)) {
    selectedCropId.value = null
  }
  void ensureMeshesLoaded(sceneModels.value)
}

function redo() {
  const next = redoStack.value.pop()
  if (!next) return
  undoStack.value.push(cloneScene(scene.value))
  scene.value = next
  if (selectedId.value && selectedId.value !== LAMP_ID && !sceneModels.value.some((o) => o.id === selectedId.value)) {
    selectedId.value = sceneModels.value[0]?.id ?? null
  }
  if (
    selectedImageId.value &&
    !scenePictures.value.some((i) => i.id === selectedImageId.value) &&
    !sceneSequences.value.some((seq) => seq.id === selectedImageId.value)
  ) {
    selectedImageId.value = null
  }
  if (selectedCropId.value && !position.value.crops.some((c) => c.id === selectedCropId.value)) {
    selectedCropId.value = null
  }
  void ensureMeshesLoaded(sceneModels.value)
}

// ---- Mesh loading & scene mutations ----
async function loadMeshForPath(path: string): Promise<DisplayMeshData> {
  const existing = meshCache.get(path)
  if (existing) return existing
  const buf = await call<ArrayBuffer>('holo_load_mesh', { path })
  const decoded = decodeDisplayMesh(buf)
  meshCache.set(path, decoded)
  return decoded
}

async function ensureMeshesLoaded(objects: HoloSceneObject[]): Promise<string[]> {
  const missing: string[] = []
  const uniquePaths = Array.from(new Set(objects.map((o) => o.path)))
  for (const path of uniquePaths) {
    if (meshCache.has(path)) continue
    try {
      await loadMeshForPath(path)
    } catch {
      missing.push(path)
    }
  }
  return missing
}

async function addModelPath(path: string, displayName?: string) {
  if (position.value.spin) {
    notifyError(t('holo.spinNoModels'))
    return
  }
  loadingMesh.value = true
  loadError.value = ''
  try {
    await loadMeshForPath(path)
    pushHistory()
      const place = defaultObjectPlacement(s.preset, positionObjects.value.length, designSize.value)
    const obj: HoloSceneObject = {
      kind: 'model',
      id: makeObjectId(),
      path,
      name: displayName ?? fileBaseName(path),
      visible: true,
      style: defaultInkStyle(),
      motion: defaultMotion(),
      mode: 'real',
      parallax: DEFAULT_PARALLAX,
      tiltDeg: 0,
      ...place,
    }
    position.value.items.unshift(obj)
    chooseModel(obj.id)
    tab.value = 'edit'
  } catch (e) {
    loadError.value = String(e)
  } finally {
    loadingMesh.value = false
  }
}

async function addModelFromPicker() {
  const path = await pickModel()
  if (!path) return
  if (BLEND_EXT_RE.test(path)) await importBlendFile(path)
  else await addModelPath(path)
}

interface HoloBridgeBlenderStatus {
  bridgeRunning: boolean
  port: number | null
  lastError: string | null
  blenderPath: string | null
  blenderDetected: boolean
  addonInstalled: boolean
}

interface HoloBridgeKoikatsuStatus {
  gameDetected: boolean
  studioExe: string | null
  gameExe: string | null
  bepinexInstalled: boolean
  pluginInstalled: boolean
}

const bridgeBlender = ref<HoloBridgeBlenderStatus | null>(null)
const bridgeKoikatsu = ref<HoloBridgeKoikatsuStatus | null>(null)
const bridgeBusy = ref(false)

async function refreshBridgeStatus() {
  bridgeBusy.value = true
  try {
    const [b, k] = await Promise.allSettled([
      call<HoloBridgeBlenderStatus>('blender_status'),
      call<HoloBridgeKoikatsuStatus>('koikatsu_status'),
    ])
    if (b.status === 'fulfilled') bridgeBlender.value = b.value
    if (k.status === 'fulfilled') bridgeKoikatsu.value = k.value
  } finally {
    bridgeBusy.value = false
  }
}

async function launchBlenderApp() {
  try {
    await call('blender_launch')
  } catch (e) {
    notifyError(String(e))
  }
}

async function importBlendFromPicker() {
  const path = await pickBlendFile()
  if (!path) return
  await importBlendFile(path)
}

async function installBlenderFromPanel() {
  bridgeBusy.value = true
  try {
    bridgeBlender.value = await call<HoloBridgeBlenderStatus>('blender_install_addon')
    notifySuccess(t('holo.bridgeReady'))
  } catch (e) {
    notifyError(String(e))
  } finally {
    bridgeBusy.value = false
  }
}

async function launchKoikatsuApp(target: 'studio' | 'game') {
  try {
    await call('koikatsu_launch', { target })
  } catch (e) {
    notifyError(String(e))
  }
}

async function installKoikatsuFromPanel() {
  bridgeBusy.value = true
  try {
    bridgeKoikatsu.value = await call<HoloBridgeKoikatsuStatus>('koikatsu_install_plugin')
    notifySuccess(t('settings.koikatsuPluginReady'))
  } catch (e) {
    notifyError(String(e))
  } finally {
    bridgeBusy.value = false
  }
}

watch(openGroup, (group) => {
  if (group === 'bridge') void refreshBridgeStatus()
})


function selectObject(id: string | null) {
  chooseModel(id)
  if (!id) {
    selectedImageId.value = null
    selectedCropId.value = null
  }
  const at = id ? positionOf(scene.value, id) : undefined
  if (at && at.id !== positionId.value) goToPosition(at.id)
}

// ---- The position's list: models, pictures and sequences, top first ----
/** A row of the list: what it is, and the thing itself. */
type Entry =
  | { kind: 'model'; item: HoloSceneObject }
  | { kind: 'picture'; item: HoloImage }
  | { kind: 'sequence'; item: HoloSequence }
const items = computed<Entry[]>(() =>
  position.value.items.map((item) =>
    isModel(item) ? { kind: 'model', item } : isSequence(item) ? { kind: 'sequence', item } : { kind: 'picture', item },
  ),
)
/**
 * One thing is selected at a time, a model, a picture or a crop shape, and its settings are shown.
 * In the list, Shift and Ctrl/Cmd pick more rows with it (`itemPicks`), for copying and deleting together.
 */
const itemPicks = ref<string[]>([])
watch(positionId, () => (itemPicks.value = []))
function chooseModel(id: string | null) {
  itemPicks.value = []
  selectedId.value = id
  if (id) {
    selectedImageId.value = null
    selectedCropId.value = null
  }
}
function choosePicture(id: string | null) {
  itemPicks.value = []
  selectedImageId.value = id
  if (id) {
    selectedId.value = null
    selectedCropId.value = null
  }
}
function chooseCrop(id: string | null) {
  itemPicks.value = []
  selectedCropId.value = id
  if (id) {
    selectedId.value = null
    selectedImageId.value = null
  }
}
/** The row selected for its settings. */
const leadItemId = computed(() => selectedId.value ?? selectedImageId.value)
const isPicked = (x: Entry) => leadItemId.value === x.item.id || itemPicks.value.includes(x.item.id)
function choose(x: Entry | undefined) {
  if (x?.kind === 'model') chooseModel(x.item.id)
  else if (x) choosePicture(x.item.id)
}
/** A click on a row: alone, with Shift a run from the selected one, with Ctrl/Cmd one more or less. */
function pickItem(x: Entry, e?: MouseEvent | KeyboardEvent) {
  const ids = items.value.map((i) => i.item.id)
  const lead = leadItemId.value && ids.includes(leadItemId.value) ? leadItemId.value : null
  const picked = itemPicks.value.length ? itemPicks.value : lead ? [lead] : []
  if (e?.shiftKey && lead) {
    const [a, b] = [ids.indexOf(lead), ids.indexOf(x.item.id)].sort((m, n) => m - n)
    const run = ids.slice(a, b + 1)
    itemPicks.value = run.length > 1 ? run : []
  } else if ((e?.metaKey || e?.ctrlKey) && lead) {
    const next = picked.includes(x.item.id) ? picked.filter((id) => id !== x.item.id) : [...picked, x.item.id]
    if (!next.length) return
    // The settings follow the last one added, or stay where they were.
    if (!picked.includes(x.item.id)) choose(x)
    else if (x.item.id === lead) choose(items.value.find((i) => i.item.id === next[next.length - 1]))
    itemPicks.value = next.length > 1 ? next : []
  } else {
    choose(x)
  }
}
/** The selected model, and every other model picked with it in the list: what its settings change. Where they go and how big they are stay each one's own. */
const pickedModels = computed<HoloSceneObject[]>(() => {
  const lead = selectedObj.value
  if (!lead) return []
  return [lead, ...position.value.items.filter((i): i is HoloSceneObject => isModel(i) && i.id !== lead.id && itemPicks.value.includes(i.id))]
})
/** The selected picture, and every other picture picked with it. */
const pickedPictures = computed<HoloImage[]>(() => {
  const lead = selectedImage.value
  if (!lead) return []
  return [lead, ...position.value.items.filter((i): i is HoloImage => isPicture(i) && i.id !== lead.id && itemPicks.value.includes(i.id))]
})
/** What a row's own buttons act on: every picked row when it is one of them, else itself. */
const rowGroup = (id: string) => (itemPicks.value.includes(id) ? [...itemPicks.value] : [id])
/** What the toolbar and the keys act on in the list: the picked rows, or the selected one. */
const selectedItems = () => (itemPicks.value.length ? [...itemPicks.value] : leadItemId.value ? [leadItemId.value] : [])
/** A drag of rows, or Alt with an arrow key, is one step of history, and only when the order did change. */
let listDragBefore: HoloScene | null = null
const listDragHistory = {
  begin: () => (listDragBefore = cloneScene(scene.value)),
  finish: (changed: boolean) => {
    if (changed && listDragBefore) {
      undoStack.value.push(listDragBefore)
      if (undoStack.value.length > MAX_HISTORY) undoStack.value.shift()
      redoStack.value = []
    }
    listDragBefore = null
  },
}
/** `list` with `id` moved to index `to`. */
/** Contents, top first: where two want the same disc, the higher wins. */
const itemList = ref<HTMLElement | null>(null)
const itemDrag = useListDrag({
  list: itemList,
  ids: () => position.value.items.map((x) => x.id),
  // Picked rows go together, in list order.
  group: (id) => (itemPicks.value.includes(id) ? position.value.items.map((x) => x.id).filter((x) => itemPicks.value.includes(x)) : [id]),
  place: (group, id, to) => (position.value.items = placedGroup(position.value.items, group, id, to)),
  ...listDragHistory,
})
/** Crops, worked in list order: a later one has the last word. */
const cropList = ref<HTMLElement | null>(null)
const cropDrag = useListDrag({
  list: cropList,
  ids: () => position.value.crops.map((x) => x.id),
  place: (group, id, to) => {
    position.value.crops = placedGroup(position.value.crops, group, id, to)
    syncPickedCrops()
  },
  ...listDragHistory,
})

/**
 * Positions picked together with Shift or Ctrl/Cmd: their kept range and neutral colour change as
 * one. The shown position (`positionId`) is always among them.
 */
const pickedRaw = ref<string[]>([])
const pickedIds = computed(() => {
  const ids = pickedRaw.value.filter((id) => id !== positionId.value && scene.value.positions.some((q) => q.id === id))
  return [positionId.value, ...ids]
})
const manyPicked = computed(() => pickedIds.value.length > 1)
const pickedPositions = computed(() => scene.value.positions.filter((q) => pickedIds.value.includes(q.id)))

/**
 * Positions claim the disc in their order: where two want the same cells, the later one keeps
 * them (`turntable::solve`). Dragging a tab, or Alt with an arrow key, changes that order. One
 * drag is one step of history, and only when the order did change.
 */
const positionsRow = ref<HTMLElement | null>(null)
const positionDragIds = ref<string[]>([])
let positionDrag: { id: string; group: string[]; pointer: number; x: number; y: number; grabX: number; grabY: number; before: HoloScene; moved: boolean } | null = null
let positionDragged = false
const positionOrder = (sc: HoloScene) => sc.positions.map((q) => q.id).join()

/** The tabs that move with `id`: the picked ones when it is among them, in their order. */
const movingWith = (id: string) => (manyPicked.value && pickedIds.value.includes(id) ? scene.value.positions.filter((q) => pickedIds.value.includes(q.id)).map((q) => q.id) : [id])

/** Put `group` together, in its order, so that `id` (one of it) lands at index `to` or as near as fits. */
function placeGroup(group: string[], id: string, to: number) {
  const rest = scene.value.positions.filter((q) => !group.includes(q.id))
  const moving = group.map((g) => scene.value.positions.find((q) => q.id === g)!)
  const at = Math.max(0, Math.min(rest.length, to - group.indexOf(id)))
  const list = [...rest.slice(0, at), ...moving, ...rest.slice(at)]
  if (list.map((q) => q.id).join() !== positionOrder(scene.value)) scene.value.positions = list
}

// The held tabs follow the pointer; the others glide to their new places as the order changes,
// and on release the held ones settle into theirs. Places come from layout (offsetLeft/Top),
// which animations do not move, so the target never jitters. Glides are added on top of the
// drag's own offset (`composite: 'add'`), so a tab can glide and follow at once.
const motionMs = () => (matchMedia('(prefers-reduced-motion: reduce)').matches ? 0 : Number.parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--oc-duration-layout')) || 0)
const motionEase = () => getComputedStyle(document.documentElement).getPropertyValue('--oc-ease').trim() || 'ease'
const positionTab = (id: string) => positionsRow.value?.querySelector<HTMLElement>(`[data-pos="${id}"]`) ?? null

/** Run `change` to the order, then glide every tab from where it was seen to where it now is. */
async function glidePositions(change: () => void, after?: () => void) {
  const tabs = [...(positionsRow.value?.querySelectorAll<HTMLElement>('[data-pos]') ?? [])]
  const seen = new Map(tabs.map((el) => [el, el.getBoundingClientRect()]))
  change()
  await nextTick()
  after?.()
  const ms = motionMs()
  if (!ms) return
  for (const el of tabs) {
    const was = seen.get(el)!
    const now = el.getBoundingClientRect()
    const dx = was.left - now.left
    const dy = was.top - now.top
    if (Math.abs(dx) < 0.5 && Math.abs(dy) < 0.5) continue
    el.animate([{ transform: `translate(${dx}px, ${dy}px)` }, { transform: 'translate(0px, 0px)' }], { duration: ms, easing: motionEase(), composite: 'add' })
  }
}

function positionDragStart(e: PointerEvent, id: string) {
  positionDragged = false
  if (e.button !== 0 || scene.value.positions.length < 2 || e.shiftKey || e.metaKey || e.ctrlKey) return
  const r = (e.currentTarget as HTMLElement).getBoundingClientRect()
  positionDrag = { id, group: [id], pointer: e.pointerId, x: e.clientX, y: e.clientY, grabX: e.clientX - r.left, grabY: e.clientY - r.top, before: cloneScene(scene.value), moved: false }
}

/** Move the held tabs, all by the held one's offset from its slot, so the group keeps together. */
function followPointer(d: NonNullable<typeof positionDrag>, x: number, y: number) {
  const el = positionTab(d.id)
  const row = positionsRow.value
  if (!el || !row) return
  const box = row.getBoundingClientRect()
  const t = `translate(${x - d.grabX - box.left - el.offsetLeft}px, ${y - d.grabY - box.top - el.offsetTop}px)`
  for (const g of d.group) {
    const tab = positionTab(g)
    if (tab) tab.style.transform = t
  }
}

async function positionDragMove(e: PointerEvent) {
  const d = positionDrag
  if (!d || e.pointerId !== d.pointer) return
  if (!d.moved) {
    if (Math.hypot(e.clientX - d.x, e.clientY - d.y) < 4) return
    d.moved = true
    d.group = movingWith(d.id)
    positionDragIds.value = d.group
    try {
      ;(e.currentTarget as HTMLElement).setPointerCapture(e.pointerId)
    } catch {
      // A pointer that is already gone cannot be held; the drag still follows its moves.
    }
    // A picked group closes up around the held tab before it goes anywhere.
    if (d.group.length > 1) {
      const at = scene.value.positions.findIndex((q) => q.id === d.id)
      await glidePositions(() => placeGroup(d.group, d.id, at), () => followPointer(d, e.clientX, e.clientY))
      return
    }
  }
  followPointer(d, e.clientX, e.clientY)
  // The slot whose centre is nearest the held tab's centre is where it goes; the row may wrap.
  const row = positionsRow.value
  const held = positionTab(d.id)
  if (!row || !held) return
  const box = row.getBoundingClientRect()
  const cx = e.clientX - d.grabX + held.offsetWidth / 2
  const cy = e.clientY - d.grabY + held.offsetHeight / 2
  let to = -1
  let best = Infinity
  for (const el of row.querySelectorAll<HTMLElement>('[data-pos]')) {
    const dist = Math.hypot(cx - (box.left + el.offsetLeft + el.offsetWidth / 2), cy - (box.top + el.offsetTop + el.offsetHeight / 2))
    if (dist < best) {
      best = dist
      to = scene.value.positions.findIndex((q) => q.id === el.dataset.pos)
    }
  }
  if (to < 0 || to === scene.value.positions.findIndex((q) => q.id === d.id)) return
  await glidePositions(() => placeGroup(d.group, d.id, to), () => positionDrag === d && followPointer(d, e.clientX, e.clientY))
}

function positionDragEnd(e: PointerEvent) {
  const d = positionDrag
  if (!d || e.pointerId !== d.pointer) return
  positionDrag = null
  positionDragIds.value = []
  positionDragged = d.moved
  const ms = motionMs()
  for (const g of d.group) {
    const el = positionTab(g)
    if (!el || !el.style.transform) continue
    const held = el.style.transform
    el.style.transform = ''
    if (ms) el.animate([{ transform: held }, { transform: 'translate(0px, 0px)' }], { duration: ms, easing: motionEase(), composite: 'add' })
  }
  if (d.moved && positionOrder(d.before) !== positionOrder(scene.value)) {
    undoStack.value.push(d.before)
    if (undoStack.value.length > MAX_HISTORY) undoStack.value.shift()
    redoStack.value = []
  }
}

/** Alt with Left or Right moves the tab, or the picked group it is in, one place. */
function positionKey(e: KeyboardEvent, id: string) {
  if (!e.altKey || (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight')) return
  e.preventDefault()
  const group = movingWith(id)
  const ids = scene.value.positions.map((q) => q.id)
  const first = ids.indexOf(group[0])
  const last = ids.indexOf(group[group.length - 1])
  const step = e.key === 'ArrowLeft' ? -1 : 1
  // A scattered group first closes up; a gathered one moves past its neighbour.
  const gathered = last - first === group.length - 1
  const to = ids.indexOf(id) + (gathered ? step : 0)
  if (gathered && (step < 0 ? first === 0 : last === ids.length - 1)) return
  pushHistory()
  glidePositions(() => placeGroup(group, id, to), () => positionTab(id)?.focus())
}

/** A click on a position's tab: alone, with Shift a run from the shown one, with Ctrl/Cmd one more or less. */
function pickPosition(e: MouseEvent, id: string) {
  // The click that ends a drag picks nothing.
  if (positionDragged) {
    positionDragged = false
    return
  }
  if (e.shiftKey) {
    const ids = scene.value.positions.map((q) => q.id)
    const [a, b] = [ids.indexOf(positionId.value), ids.indexOf(id)].sort((x, y) => x - y)
    pickedRaw.value = ids.slice(a, b + 1)
  } else if (e.metaKey || e.ctrlKey) {
    if (!pickedIds.value.includes(id)) {
      pickedRaw.value = [...pickedIds.value, id]
      showPosition(id)
    } else if (manyPicked.value) {
      const rest = pickedIds.value.filter((x) => x !== id)
      pickedRaw.value = rest
      if (id === positionId.value) showPosition(rest[rest.length - 1])
    }
  } else {
    goToPosition(id)
  }
}

/** Turn to a position, on its own. A model selected elsewhere is let go; nothing is picked for you. */
function goToPosition(id: string) {
  pickedRaw.value = []
  showPosition(id)
}

/** Turn to a position, keeping any picked with it. */
function showPosition(id: string) {
  positionId.value = id
  const here = (picked: string | null) => !picked || position.value.items.some((i) => i.id === picked)
  if (selectedId.value !== LAMP_ID && !here(selectedId.value)) selectedId.value = null
  if (!here(selectedImageId.value)) selectedImageId.value = null
  if (selectedCropId.value && !position.value.crops.some((c) => c.id === selectedCropId.value)) {
    selectedCropId.value = null
  }
  lookTurn.value = position.value.phiDeg
}

function addPosition() {
  pushHistory()
  const q = makePosition(freePhi(scene.value.positions))
  scene.value.positions.push(q)
  goToPosition(q.id)
}

/** A copy of the current view group, with all it holds, just after it and at the widest free turn. */
function duplicatePosition() {
  if (scene.value.positions.length >= MAX_POSITIONS) return
  const src = position.value
  pushHistory()
  const copy: HoloPosition = JSON.parse(JSON.stringify(src))
  copy.id = makeObjectId()
  if (!copy.spin) copy.phiDeg = freePhi(scene.value.positions)
  copy.crops = copy.crops.map((c) => cloneCrop(c, true))
  copy.items = copy.items.map((i) => ({
    ...i,
    id: i.kind === 'model' ? makeObjectId() : i.kind === 'sequence' ? makeSequenceId() : crypto.randomUUID(),
  }))
  scene.value.positions.splice(scene.value.positions.indexOf(src) + 1, 0, copy)
  goToPosition(copy.id)
}

function removePosition() {
  if (scene.value.positions.length < 2) return
  pushHistory()
  const id = position.value.id
  const at = scene.value.positions.findIndex((q) => q.id === id)
  // Its models and pictures go with it.
  scene.value.positions = scene.value.positions.filter((q) => q.id !== id)
  if (
    selectedImageId.value &&
    !scenePictures.value.some((i) => i.id === selectedImageId.value) &&
    !sceneSequences.value.some((seq) => seq.id === selectedImageId.value)
  ) {
    selectedImageId.value = null
  }
  // The one before it, or the one that was after the first.
  goToPosition(scene.value.positions[Math.max(0, at - 1)].id)
}

/** A spinning position is solved whatever the turn, so it holds pictures only and stays unturned. */
function setPositionSpin(spin: boolean) {
  const q = position.value
  if (!!q.spin === spin) return
  if (spin && positionObjects.value.length) {
    notifyError(t('holo.spinNoModels'))
    return
  }
  pushHistory()
  if (spin) {
    q.spin = true
    q.phiDeg = 0
    lookTurn.value = 0
  } else {
    delete q.spin
  }
}

function setPhi(deg: number) {
  position.value.phiDeg = wrapDeg(deg)
  lookTurn.value = position.value.phiDeg
}

// ---- Multi-shape crops ----
const selectedCropId = ref<string | null>(null)
const selectedCrop = computed(() => position.value.crops.find((c) => c.id === selectedCropId.value) ?? null)
watch(selectedCropId, (id) => { if (id) openPositionPart('crops') })

const cropSideOptions = computed(() => CROP_SIDES.map((v) => ({ value: v, label: t(`holo.cropSide.${v}`) })))
const cropModeOptions = computed(() => CROP_MODES.map((v) => ({ value: v, label: t(`holo.cropMode.${v}`) })))
const maskChannelOptions = computed(() => [
  { value: 'alpha', label: t('holo.maskAlpha') },
  { value: 'luma', label: t('holo.maskLuma') },
])

function cropIcon(kind: CropKind): string {
  if (kind === 'sector') return mdiCircleSlice2
  if (kind === 'polygon') return mdiPentagonOutline
  if (kind === 'circle') return mdiCircleOutline
  return mdiImageFilterBlackWhite
}

const pctOffset = (v: number) => (v > 0 ? `+${v.toFixed(1)}%` : `${v.toFixed(1)}%`)
const pctInt = (v: number) => `${Math.round(v)}%`
const sectorDegWords = (deg: number) => (deg >= 90 && selectedCrop.value?.kind === 'sector' && selectedCrop.value.side === 'both' ? t('holo.cropNone') : t('holo.cropRange', { n: Math.round(deg) }))

function cropLabel(crop: HoloCrop): string {
  if (crop.kind === 'sector') {
    const side = t(`holo.cropSide.${crop.side}`)
    const span = crop.side === 'both' && crop.deg >= 90 ? t('holo.cropNone') : t('holo.cropRange', { n: Math.round(crop.deg) })
    return `${t('holo.cropKind.sector')} ${side} ${span}`
  }
  if (crop.kind === 'polygon') {
    return `${t('holo.cropKind.polygon')} (${crop.sides})`
  }
  if (crop.kind === 'circle') {
    return t('holo.cropKind.circle')
  }
  return crop.name || t('holo.cropKind.mask')
}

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
  chooseCrop(crop.id)
  openPositionPart('crops')
}

function addSectorCrop() {
  addCrop(makeSectorCrop())
}

function addPolygonCrop() {
  addCrop(makePolygonCrop())
}

function addCircleCrop() {
  addCrop(makeCircleCrop())
}

async function addMaskCrop() {
  const file = await pickImage()
  if (!file) return
  try {
    const a = await call<ArtworkAnalysis>('analyze_artwork', { imagePath: file })
    pictures.value[file] = a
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
    const a = await call<ArtworkAnalysis>('analyze_artwork', { imagePath: file })
    pictures.value[file] = a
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
  chooseCrop(copy.id)
}

function removeCrop(id: string) {
  const at = position.value.crops.findIndex((c) => c.id === id)
  if (at < 0) return
  pushHistory()
  position.value.crops.splice(at, 1)
  syncPickedCrops()
  if (selectedCropId.value === id) {
    selectedCropId.value = position.value.crops[Math.min(at, position.value.crops.length - 1)]?.id ?? null
  }
}

function resetSelectedCrop() {
  const c = selectedCrop.value
  if (!c) return
  pushHistory()
  if (c.kind === 'sector') {
    c.deg = 30
    c.side = 'both'
    c.offsetDeg = 0
  } else if (c.kind === 'circle') {
    Object.assign(c, { x: 0, y: -0.35, size: 0.34, stretchX: 1, stretchY: 1, rotationDeg: 0 })
  } else if (c.kind === 'polygon') {
    Object.assign(c, { sides: 6, x: 0, y: -0.35, size: 0.36, stretchX: 1, stretchY: 1, rotationDeg: 0 })
  } else {
    Object.assign(c, { x: 0, y: 0, size: 1, stretchX: 1, stretchY: 1, rotationDeg: 0 })
  }
  syncPickedCrops()
}

function setSectorSide(side: CropSide) {
  const c = selectedCrop.value
  if (!c || c.kind !== 'sector' || c.side === side) return
  pushHistory()
  c.side = side
  if (side === 'both' && c.deg > 90) c.deg = 90
  syncPickedCrops()
}

function setSectorDeg(deg: number) {
  const c = selectedCrop.value
  if (!c || c.kind !== 'sector') return
  const max = c.side === 'both' ? 90 : 180
  c.deg = Math.min(max, Math.max(5, Math.round(deg)))
  syncPickedCrops()
}

function setSectorOffset(deg: number) {
  const c = selectedCrop.value
  if (!c || c.kind !== 'sector') return
  c.offsetDeg = Math.min(MAX_CROP_OFFSET_DEG, Math.max(-MAX_CROP_OFFSET_DEG, Math.round(deg)))
  syncPickedCrops()
}

function setPolygonSides(sides: number) {
  const c = selectedCrop.value
  if (!c || c.kind !== 'polygon') return
  c.sides = Math.min(12, Math.max(3, Math.round(sides)))
  syncPickedCrops()
}

function setMaskChannel(channel: MaskChannel) {
  const c = selectedCrop.value
  if (!c || c.kind !== 'mask' || c.channel === channel) return
  pushHistory()
  c.channel = channel
  syncPickedCrops()
}

/** Whether the selected crop adds its shape to what the crops before it keep, or cuts it out. */
function setCropMode(mode: CropMode) {
  const c = selectedCrop.value
  if (!c || c.mode === mode) return
  pushHistory()
  c.mode = mode
  syncPickedCrops()
}

function setShapeField<K extends 'x' | 'y' | 'size' | 'stretchX' | 'stretchY' | 'rotationDeg'>(key: K, value: HoloShapeCrop[K]) {
  const c = selectedCrop.value
  if (!c || c.kind === 'sector') return
  c[key] = value
  syncPickedCrops()
}

function onCropTransform(p: { id: string; x: number; y: number; size: number; stretchX: number; stretchY: number; rotationDeg: number }) {
  const c = position.value.crops.find((x) => x.id === p.id && x.kind !== 'sector')
  if (!c || c.kind === 'sector') return
  Object.assign(c, { x: p.x, y: p.y, size: p.size, stretchX: p.stretchX, stretchY: p.stretchY, rotationDeg: p.rotationDeg })
  syncPickedCrops()
}

/** How flat pictures are dithered: the carve page's burn safety settings. */
function carveTone() {
  return { servoSafeDither: s.config.servoSafeDither, maxDarkDutyCycle: s.config.maxDarkDutyCycle }
}

// ---- Pictures & Sequences ----
const positionImages = computed(() => position.value.items.filter(isPicture))
const positionSequences = computed(() => position.value.items.filter(isSequence))
const imagesFull = computed(() => positionImages.value.length >= MAX_LAYERS)
const selectedImageId = ref<string | null>(null)
const selectedImage = computed(() => positionImages.value.find((i) => i.id === selectedImageId.value) ?? null)
const selectedSequence = computed(() => positionSequences.value.find((seq) => seq.id === selectedImageId.value) ?? null)
watch(selectedImageId, (id) => { if (id) openPositionPart('contents') })

function sequenceFrameIndex(seq: HoloSequence, tVal = previewT.value): number {
  if (seq.frames.length <= 1) return 0
  return Math.min(seq.frames.length - 1, Math.max(0, Math.round(tVal * (seq.frames.length - 1))))
}

function currentSeqFrameThumb(seq: HoloSequence): string {
  const path = seq.frames[sequenceFrameIndex(seq)] ?? seq.frames[0]
  return path ? pictures.value[path]?.thumbnail ?? '' : ''
}

const seqPlaying = ref(false)
let seqPlayTimer = 0
function stopSeqPlay() {
  seqPlaying.value = false
  window.clearInterval(seqPlayTimer)
  seqPlayTimer = 0
}
function toggleSeqPlay() {
  if (seqPlaying.value) {
    stopSeqPlay()
    return
  }
  const seq = selectedSequence.value
  if (!seq || seq.frames.length < 2) return
  seqPlaying.value = true
  seqPlayTimer = window.setInterval(() => {
    const active = selectedSequence.value
    if (!active || active.frames.length < 2 || tab.value !== 'edit') {
      stopSeqPlay()
      return
    }
    const step = 1 / Math.max(1, active.frames.length - 1)
    const next = previewT.value + step
    previewT.value = next > 1 + step * 0.25 ? 0 : Math.min(1, next)
  }, 90)
}
function scrubSeqFrame(v: number) {
  stopSeqPlay()
  previewT.value = v
  const seq = selectedSequence.value
  if (seq?.multiplex === 'sectors' && tab.value === 'preview' && seq.frames.length > 0) {
    const idx = sequenceFrameIndex(seq)
    lookTurn.value = wrapDeg(position.value.phiDeg + idx * (360 / seq.frames.length))
  }
}
watch(selectedSequence, (seq) => {
  if (!seq) stopSeqPlay()
})
watch(tab, (v) => {
  if (v !== 'edit') stopSeqPlay()
})
onBeforeUnmount(stopSeqPlay)

/** With no model, picture or sequence picked, the zones for models and for colour pictures take turns. */
const takingTurns = computed(() => !selectedImage.value && !selectedSequence.value && !selectedObj.value)
const ZONE_TURN_MS = 3000
const turnShowsColour = ref(false)
let zoneTurnTimer = 0
watch(takingTurns, (on) => {
  window.clearInterval(zoneTurnTimer)
  turnShowsColour.value = false
  if (on) zoneTurnTimer = window.setInterval(() => (turnShowsColour.value = !turnShowsColour.value), ZONE_TURN_MS)
}, { immediate: true })
onBeforeUnmount(() => window.clearInterval(zoneTurnTimer))
/** The disc's zones follow the selection: colour or crop-only for a picture/sequence, depth for a model,
 * and depth and colour in turn when neither is picked. */
const zones = computed<ZoneKind>(() => {
  if (selectedImage.value) return selectedImage.value.colour ? 'colour' : 'crop'
  if (selectedSequence.value) return selectedSequence.value.colour ? 'colour' : 'crop'
  if (selectedObj.value) return 'depth'
  return turnShowsColour.value ? 'colour' : 'depth'
})
const zonesSpin = computed(() => !!position.value.spin || !!selectedSequence.value?.spin)
const isCropped = computed(() => hasActiveCrop(position.value))
/** Thumbnails and tone hints, by path. */
const pictures = ref<Record<string, ArtworkAnalysis>>({})
const thumbnails = computed(() => Object.fromEntries(Object.entries(pictures.value).map(([p, a]) => [p, a.thumbnail])))
const allImagePaths = computed(() => {
  const paths = scenePictures.value.map((i) => i.path)
  for (const seq of sceneSequences.value) {
    for (const f of seq.frames) paths.push(f)
  }
  for (const q of scene.value.positions) {
    for (const c of q.crops) {
      if (c.kind === 'mask') paths.push(c.path)
    }
  }
  return [...new Set(paths)]
})
watch(() => allImagePaths.value.join('\n'), async (joined) => {
  for (const path of joined ? joined.split('\n') : []) {
    if (pictures.value[path]) continue
    try {
      pictures.value[path] = await call<ArtworkAnalysis>('analyze_artwork', { imagePath: path })
    } catch {
      // Shown as missing when the scene is opened; a picture gone since keeps a blank thumbnail.
    }
  }
}, { immediate: true })

async function addImage() {
  if (imagesFull.value) return
  const file = await pickImage()
  if (!file) return
  try {
    const a = await call<ArtworkAnalysis>('analyze_artwork', { imagePath: file })
    pictures.value[file] = a
    pushHistory()
    const l = makeLayer(file, a, positionImages.value.length === 0)
    position.value.items.unshift({ ...l, invert: false, kind: 'picture', colour: true })
    choosePicture(l.id)
    openPositionPart('contents')
    tab.value = 'edit'
  } catch (e) {
    notifyError(String(e))
  }
}

function removeImage(id: string) {
  pushHistory()
  removeItem(scene.value, id)
  if (selectedImageId.value === id) selectedImageId.value = null
}

async function addSequenceFrames(
  rawFrames: string[],
  optsArg?: {
    name?: string
    colour?: boolean
    tiltDeg?: number
    exposure?: number
    multiplex?: SequenceMultiplex
    stripWidthMm?: number
    suppression?: number
    spin?: boolean
    deadZoneFill?: DeadZoneFill
    firstAnalysis?: ArtworkAnalysis
    sourceKey?: string
  },
) {
  const frames = rawFrames.filter((f) => typeof f === 'string' && f.trim().length > 0)
  if (!frames.length) return
  try {
    const first = frames[0]
    const a0 = optsArg?.firstAnalysis ?? pictures.value[first] ?? (await call<ArtworkAnalysis>('analyze_artwork', { imagePath: first }))
    pictures.value[first] = a0
    void Promise.allSettled(
      frames.slice(1).map(async (f) => {
        if (!pictures.value[f]) {
          pictures.value[f] = await call<ArtworkAnalysis>('analyze_artwork', { imagePath: f })
        }
      }),
    )
    pushHistory()
    const l = makeLayer(first, a0, positionImages.value.length === 0 && positionSequences.value.length === 0)
    const seq: HoloSequence = {
      ...l,
      id: makeSequenceId(),
      name: optsArg?.name || `${fileBaseName(first)} (${frames.length}f)`,
      invert: false,
      kind: 'sequence',
      visible: true,
      frames: [...frames],
      tiltDeg: typeof optsArg?.tiltDeg === 'number' && Number.isFinite(optsArg.tiltDeg) ? Math.min(30, Math.max(1, optsArg.tiltDeg)) : 5,
      colour: optsArg?.colour ?? true,
      ...(typeof optsArg?.exposure === 'number' && Number.isFinite(optsArg.exposure)
        ? { exposure: Math.min(1.5, Math.max(0.3, optsArg.exposure)) }
        : {}),
      ...(optsArg?.multiplex && optsArg.multiplex !== 'angle' ? { multiplex: optsArg.multiplex } : {}),
      ...(typeof optsArg?.stripWidthMm === 'number' && Number.isFinite(optsArg.stripWidthMm)
        ? { stripWidthMm: Math.min(4, Math.max(0.2, optsArg.stripWidthMm)) }
        : {}),
      ...(typeof optsArg?.suppression === 'number' && Number.isFinite(optsArg.suppression)
        ? { suppression: Math.min(3, Math.max(0, optsArg.suppression)) }
        : {}),
      ...(optsArg?.spin === true ? { spin: true } : {}),
      ...(optsArg?.deadZoneFill === 'spinFill' ? { deadZoneFill: 'spinFill' as const } : {}),
      ...(optsArg?.sourceKey ? { sourceKey: optsArg.sourceKey } : {}),
    }
    position.value.items.unshift(seq)
    previewT.value = 0
    choosePicture(seq.id)
    openPositionPart('contents')
    tab.value = 'edit'
  } catch (e) {
    notifyError(String(e))
  }
}

async function addSequenceFromFiles() {
  const files = await pickSequenceFiles()
  if (!files.length) return
  await addSequenceFrames(files)
}

async function addSequenceFromFolder() {
  const dir = await pickFolder()
  if (!dir) return
  try {
    const files = await call<string[]>('list_sequence_dir', { dir })
    if (!files.length) return
    await addSequenceFrames(files, { name: fileBaseName(dir) })
  } catch (e) {
    notifyError(String(e))
  }
}

function resetSequence() {
  const seq = selectedSequence.value
  if (!seq) return
  pushHistory()
  resetPlacement(seq, positionSequences.value[0] === seq && positionImages.value.length === 0)
}

function setSelectedSequenceColour(colour: boolean) {
  const seq = selectedSequence.value
  if (!seq || seq.colour === colour) return
  pushHistory()
  seq.colour = colour
}

function setSelectedSequenceTilt(deg: number) {
  const seq = selectedSequence.value
  if (!seq) return
  seq.tiltDeg = Math.min(MAX_TRANSFORM_TILT_DEG, Math.max(1, Math.round(deg * 2) / 2))
}

function setSelectedSequenceExposure(v: number) {
  const seq = selectedSequence.value
  if (!seq) return
  const next = Math.round(v * 20) / 20
  if (next === DEFAULT_PICTURE_EXPOSURE) delete seq.exposure
  else seq.exposure = next
}

function setSelectedSequenceMultiplex(mode: SequenceMultiplex) {
  const seq = selectedSequence.value
  if (!seq || (seq.multiplex ?? 'angle') === mode) return
  pushHistory()
  if (mode === 'angle') delete seq.multiplex
  else seq.multiplex = mode
}

function setSelectedSequenceStripWidth(v: number) {
  const seq = selectedSequence.value
  if (!seq) return
  const next = Math.round(Math.min(4, Math.max(0.2, v)) * 20) / 20
  if (next === DEFAULT_SEQUENCE_STRIP_MM) delete seq.stripWidthMm
  else seq.stripWidthMm = next
}

function setSelectedSequenceSuppression(v: number) {
  const seq = selectedSequence.value
  if (!seq) return
  const next = Math.round(Math.min(3, Math.max(0, v)) * 20) / 20
  if (next === DEFAULT_SEQUENCE_SUPPRESSION) delete seq.suppression
  else seq.suppression = next
}

function setSelectedSequenceSpin(spin: boolean) {
  const seq = selectedSequence.value
  if (!seq || !!seq.spin === spin) return
  pushHistory()
  if (spin) seq.spin = true
  else delete seq.spin
}

function setSelectedSequenceDeadZoneFill(fill: DeadZoneFill) {
  const seq = selectedSequence.value
  if (!seq || (seq.deadZoneFill ?? 'background') === fill) return
  pushHistory()
  if (fill === 'background') delete seq.deadZoneFill
  else seq.deadZoneFill = fill
}

/** A copy of a model, picture, or sequence, nudged aside so it can be told apart. */
function copyOfItem(item: HoloItem): HoloItem {
  if (isPicture(item)) return copyLayer(item)
  if (isSequence(item)) {
    return {
      ...copyLayer(item),
      id: makeSequenceId(),
      frames: [...item.frames],
    }
  }
  return {
    ...item,
    id: makeObjectId(),
    positionMm: [round1(item.positionMm[0] + 6), round1(item.positionMm[1]), round1(item.positionMm[2])],
    rotationDeg: [...item.rotationDeg] as Vec3,
    scaleMm: [...item.scaleMm] as Vec3,
    style: { ...item.style },
    motion: cloneMotion(item.motion),
  }
}

/** Copy these models and pictures, each just above its own, as one step; the copies are then the ones picked. Pictures stop at the view group's limit. */
function duplicateItems(ids: string[]) {
  const originals = ids.flatMap((id) => {
    const q = positionOf(scene.value, id)
    const item = q?.items.find((i) => i.id === id)
    return q && item ? [{ q, item }] : []
  })
  const room = new Map<HoloPosition, number>()
  const fits = (q: HoloPosition) => {
    const left = room.get(q) ?? MAX_LAYERS - q.items.filter(isPicture).length
    room.set(q, left - 1)
    return left > 0
  }
  const doable = originals.filter(({ q, item }) => !isPicture(item) || fits(q))
  if (!doable.length) return
  pushHistory()
  const copies = doable.map(({ q, item }) => {
    const copy = copyOfItem(item)
    q.items.splice(q.items.indexOf(item), 0, copy)
    return copy
  })
  choose(items.value.find((i) => i.item.id === copies[0].id))
  if (copies.length > 1) itemPicks.value = copies.map((c) => c.id)
}

/** Delete these models and pictures as one step. */
function deleteItems(ids: string[]) {
  if (!ids.length) return
  pushHistory()
  for (const id of ids) removeItem(scene.value, id)
  itemPicks.value = []
  if (selectedId.value && ids.includes(selectedId.value)) selectedId.value = null
  if (selectedImageId.value && ids.includes(selectedImageId.value)) selectedImageId.value = null
}

function resetImage() {
  const l = selectedImage.value
  if (!l) return
  pushHistory()
  resetPlacement(l, positionImages.value[0] === l)
}

function invertSelectedImage() {
  if (!selectedImage.value) return
  pushHistory()
  selectedImage.value.invert = true
}

function setSelectedImageColour(colour: boolean) {
  const imgs = pickedPictures.value
  if (imgs.every((i) => i.colour === colour)) return
  pushHistory()
  for (const i of imgs) i.colour = colour
}

/** Target brightness scale for the selected colour picture; the default is left unsaved. */
function setSelectedImageExposure(v: number) {
  const next = Math.round(v * 20) / 20
  for (const img of pickedPictures.value) {
    if (next === DEFAULT_PICTURE_EXPOSURE) delete img.exposure
    else img.exposure = next
  }
}

function setSelectedImageSolver(solver: PictureColourSolver) {
  const imgs = pickedPictures.value
  if (imgs.every((i) => (i.colourSolver ?? 'enhanced') === solver)) return
  pushHistory()
  for (const img of imgs) {
    if (solver === 'enhanced') delete img.colourSolver
    else img.colourSolver = solver
  }
}

function setSelectedImageDeadZoneFill(fill: DeadZoneFill) {
  const imgs = pickedPictures.value
  if (imgs.every((i) => (i.deadZoneFill ?? 'background') === fill)) return
  pushHistory()
  for (const img of imgs) {
    if (fill === 'background') delete img.deadZoneFill
    else img.deadZoneFill = fill
  }
}


/** The position's neutral colour, or the default for its models: real parallax's when it has any. */
const neutralNow = computed(() => position.value.neutral ?? (positionObjects.value.some((o) => o.mode === 'real') || !positionObjects.value.length ? opts.chromaWeight : 0))

function setNeutral(v: number) {
  for (const q of pickedPositions.value) q.neutral = Math.round(v * 100) / 100
}

// ---- The selected model's way of making its views ----
const selectedTilt = computed(() => (selectedObj.value ? tiltOf(selectedObj.value) : DEFAULT_TRANSFORM_TILT_DEG))

function setSelectedMode(mode: HoloMode) {
  const objs = pickedModels.value
  if (objs.every((o) => o.mode === mode)) return
  pushHistory()
  for (const o of objs) o.mode = mode
}

function setSelectedModelColour(colour: boolean) {
  const objs = pickedModels.value
  if (objs.every((o) => !!o.colour === colour)) return
  pushHistory()
  for (const o of objs) {
    if (colour) o.colour = true
    else delete o.colour
  }
}

function setSelectedTilt(deg: number) {
  for (const o of pickedModels.value) o.tiltDeg = Math.min(MAX_TRANSFORM_TILT_DEG, Math.max(1, Math.round(deg * 2) / 2))
}

function setSelectedParallax(v: number) {
  for (const o of pickedModels.value) o.parallax = Math.min(6, Math.max(1, round1(v)))
}

/** A motion preset for every picked model; a custom matrix and its variables stay the selected one's own. */
function setMotionPreset(preset: MotionPresetId) {
  const objs = pickedModels.value
  if (objs.every((o) => o.motion.preset === preset)) return
  pushHistory()
  motionError.value = ''
  for (const o of objs) {
    if (preset === 'custom') o.motion.preset = 'custom'
    else o.motion = makePresetMotion(preset)
  }
}

/** Re-sample the selected motion from a matrix and variables; on a bad one keep what was there and say why. */
function applyMotion(matrix: string[], vars: MotionVar[], keepAnyway = false) {
  const obj = selectedObj.value
  if (!obj) return
  const res = evalMotion(matrix, vars)
  if (!res.ok) {
    motionError.value = t('holo.motionError', { row: Math.floor(res.cell / 4) + 1, col: (res.cell % 4) + 1, error: res.error })
    if (keepAnyway) obj.motion = { ...obj.motion, matrix, vars }
    return
  }
  motionError.value = ''
  obj.motion = { preset: obj.motion.preset, matrix, vars, samples: res.samples }
}

function setMotionVarValue(i: number, e: Event) {
  const obj = selectedObj.value
  const value = Number((e.target as HTMLInputElement).value)
  if (!obj || !Number.isFinite(value)) return
  applyMotion(obj.motion.matrix, obj.motion.vars.map((x, j) => (j === i ? { ...x, value } : x)))
}

function setMotionVarName(i: number, e: Event) {
  const obj = selectedObj.value
  const el = e.target as HTMLInputElement
  const name = el.value.trim()
  if (!obj || obj.motion.preset !== 'custom') return
  const old = obj.motion.vars[i].name
  if (name === old) return
  if (!VAR_NAME.test(name) || obj.motion.vars.some((x) => x.name === name)) {
    el.value = old
    return
  }
  pushHistory()
  const rename = (s: string) => s.replace(new RegExp(`\\{\\{\\s*${old}\\s*\\}\\}`, 'g'), `{{${name}}}`)
  applyMotion(obj.motion.matrix.map(rename), obj.motion.vars.map((x, j) => (j === i ? { ...x, name } : x)), true)
}

function addMotionVar() {
  const obj = selectedObj.value
  if (!obj || obj.motion.preset !== 'custom') return
  let n = obj.motion.vars.length + 1
  while (obj.motion.vars.some((x) => x.name === `v${n}`)) n++
  pushHistory()
  obj.motion = { ...obj.motion, vars: [...obj.motion.vars, { name: `v${n}`, value: 0 }] }
}

function removeMotionVar(i: number) {
  const obj = selectedObj.value
  if (!obj || obj.motion.preset !== 'custom') return
  pushHistory()
  applyMotion(obj.motion.matrix, obj.motion.vars.filter((_, j) => j !== i), true)
}

function onMotionCellInput(idx: number, e: Event) {
  motionDraft.value[idx] = (e.target as HTMLInputElement).value
}

function commitMotionMatrix() {
  const obj = selectedObj.value
  if (!obj || obj.motion.preset !== 'custom') return
  const next = motionDraft.value.map((s) => s.trim())
  const res = evaluateMatrixSamples(next, obj.motion.vars)
  if (!res.ok) {
    const row = Math.floor(res.cell / 4) + 1
    const col = (res.cell % 4) + 1
    motionError.value = t('holo.motionError', { row, col, error: res.error })
    return
  }
  motionError.value = ''
  motionDraft.value = next
  if (next.every((v, i) => v === obj.motion.matrix[i])) return
  pushHistory()
  obj.motion = { preset: 'custom', matrix: next, vars: obj.motion.vars, samples: res.samples }
}

watch(
  () => (selectedObj.value ? `${selectedObj.value.id}|${selectedObj.value.motion.preset}|${selectedObj.value.motion.matrix.join('\0')}` : ''),
  () => {
    motionDraft.value = selectedObj.value ? [...selectedObj.value.motion.matrix] : []
    motionError.value = ''
  },
  { immediate: true },
)

// Keep Undo/Redo stack, `crop` wording, and delete/duplicate helpers aligned with `selectedCrop`.
watch(() => scene.value.positions.map((q) => q.id).join(), () => {
  if (!scene.value.positions.some((q) => q.id === positionId.value)) goToPosition(scene.value.positions[0].id)
})

/** Show or hide a model or sequence, and the others picked with it, as the clicked one turns. */
function toggleVisibility(id: string, group: string[] = [id]) {
  const toggleables = [...sceneModels.value, ...sceneSequences.value]
  const target = toggleables.find((o) => o.id === id)
  if (!target) return
  pushHistory()
  const visible = !target.visible
  for (const o of toggleables) if (group.includes(o.id)) o.visible = visible
}

function deleteObject(id: string) {
  const q = positionOf(scene.value, id)
  if (!q) return
  pushHistory()
  const idx = q.items.filter(isModel).findIndex((o) => o.id === id)
  removeItem(scene.value, id)
  if (selectedId.value === id) {
    // The next model in the same list, or the one before when it was the last.
    const left = q.items.filter(isModel)
    selectedId.value = left[Math.min(idx, left.length - 1)]?.id ?? null
  }
}

/** Whatever is selected: the picked rows, a model, a picture, a sequence, or a crop shape. */
function deleteSelected() {
  if (itemPicks.value.length) deleteItems(selectedItems())
  else if (selectedObj.value) deleteObject(selectedObj.value.id)
  else if (selectedImage.value) removeImage(selectedImage.value.id)
  else if (selectedSequence.value) removeImage(selectedSequence.value.id)
  else if (selectedCrop.value) removeCrop(selectedCrop.value.id)
}

function duplicateSelected() {
  if (selectedCrop.value) return duplicateCrop(selectedCrop.value.id)
  if (itemPicks.value.length || selectedImage.value || selectedSequence.value || selectedObj.value) duplicateItems(selectedItems())
}

function resetSelected() {
  const obj = selectedObj.value
  if (!obj) return
  pushHistory()
  const place = defaultObjectPlacement(s.preset, 0, designSize.value)
  obj.positionMm = [...place.positionMm] as Vec3
  obj.rotationDeg = [...place.rotationDeg] as Vec3
  obj.scaleMm = [...place.scaleMm] as Vec3
}

let sliderSnapshotTaken = false
function beginControlEdit() {
  if (!sliderSnapshotTaken) {
    pushHistory()
    sliderSnapshotTaken = true
    window.setTimeout(() => (sliderSnapshotTaken = false), 350)
  }
}

function setSelectedDepth(z: number) {
  const obj = selectedObj.value
  if (!obj) return
  obj.positionMm[2] = round1(z)
}

/** The model's size along each of its own axes: width, height and thickness. */
const SIZE_AXES = ['holo.sizeX', 'holo.sizeY', 'holo.sizeZ'] as const

function setSelectedScale(idx: number, v: number) {
  const obj = selectedObj.value
  if (!obj) return
  obj.scaleMm[idx] = round1(v)
}

function setSelectedStyle(key: keyof HoloInkStyle, v: number) {
  for (const o of pickedModels.value) o.style[key] = Math.round(v * 100) / 100
}

function setSelectedPosAxis(idx: number, e: Event) {
  const obj = selectedObj.value
  if (!obj) return
  const v = Number((e.target as HTMLInputElement).value)
  if (!Number.isFinite(v)) return
  obj.positionMm[idx] = Math.max(-60, Math.min(60, round1(v)))
}

function setSelectedRotAxis(idx: number, e: Event) {
  const obj = selectedObj.value
  if (!obj) return
  const v = Number((e.target as HTMLInputElement).value)
  if (!Number.isFinite(v)) return
  obj.rotationDeg[idx] = Math.max(-180, Math.min(180, round1(v)))
}

function setSelectedScaleInput(idx: number, e: Event) {
  const obj = selectedObj.value
  if (!obj) return
  const v = Number((e.target as HTMLInputElement).value)
  if (!Number.isFinite(v)) return
  obj.scaleMm[idx] = Math.max(2, Math.min(120, round1(v)))
}

function onTransformStart(_id: string) {
  pushHistory()
}

function onTransformChange(payload: { id: string; positionMm: Vec3; rotationDeg: Vec3; scaleMm: Vec3 }) {
  if (payload.id === LAMP_ID) {
    opts.lampMm = payload.positionMm
    syncCylindricalFromLampMm(opts.lampMm)
    opts.lampPreset = matchLampPreset(opts.lampMm, opts.distanceMm)
    return
  }
  const obj = sceneModels.value.find((o) => o.id === payload.id)
  if (!obj) return
  obj.positionMm = payload.positionMm
  obj.rotationDeg = payload.rotationDeg
  obj.scaleMm = payload.scaleMm
}

/** A picture or sequence moved, turned or sized with the handles in the 3D view. */
function onImageTransform(p: { id: string; x: number; y: number; size: number; stretchX: number; stretchY: number; rotationDeg: number }) {
  const target = scenePictures.value.find((i) => i.id === p.id) ?? sceneSequences.value.find((seq) => seq.id === p.id)
  if (target) Object.assign(target, { x: p.x, y: p.y, size: p.size, stretchX: p.stretchX, stretchY: p.stretchY, rotationDeg: p.rotationDeg })
}


// ---- Lamp & optical controls ----
function syncCylindricalFromLampMm(at: Vec3) {
  const { radiusMm, azimuthDeg } = lampMmToCylindrical(at, opts.lampAzimuthDeg)
  opts.lampRadiusMm = radiusMm
  opts.lampAzimuthDeg = azimuthDeg
}

function matchLampPreset(lampMm: Vec3, distanceMm: number, eyeOffsetMm: [number, number] = opts.eyeOffsetMm): string {
  return lampPresetOf({ lampMm, distanceMm, eyeOffsetMm })
}

function setLampPreset(preset: string) {
  const own = userLamps.value.find((l) => l.id === preset)
  if (own) {
    if (
      String(own.lampMm) !== String(opts.lampMm) ||
      own.distanceMm !== opts.distanceMm ||
      opts.eyeOffsetMm[0] !== 0 ||
      opts.eyeOffsetMm[1] !== 0
    ) pushHistory()
    opts.lampMm = [...own.lampMm]
    syncCylindricalFromLampMm(opts.lampMm)
    opts.distanceMm = own.distanceMm
    opts.eyeOffsetMm = [0, 0]
    opts.lampPreset = own.id
    return
  }
  if (!(preset in LAMP_PRESETS)) return
  const nextDist = preset === 'flash' ? FLASH_DISTANCE_MM : DEFAULT_DISTANCE_MM
  const nextEye = preset === 'flash' ? EYE_OFFSET_FLASH_MM : [0, 0]
  if (
    String(LAMP_PRESETS[preset as LampPresetId]) !== String(opts.lampMm) ||
    opts.distanceMm !== nextDist ||
    opts.eyeOffsetMm[0] !== nextEye[0] ||
    opts.eyeOffsetMm[1] !== nextEye[1]
  ) pushHistory()
  applyLampPreset(preset as LampPresetId)
}

/** Puts the lamp at `preset` and configures its matching distance and eye offset, without an undo step. */
function applyLampPreset(preset: LampPresetId) {
  opts.lampPreset = preset
  opts.lampMm = [...LAMP_PRESETS[preset]]
  syncCylindricalFromLampMm(opts.lampMm)
  if (preset === 'flash') {
    opts.distanceMm = FLASH_DISTANCE_MM
    opts.eyeOffsetMm = [...EYE_OFFSET_FLASH_MM]
  } else {
    opts.distanceMm = DEFAULT_DISTANCE_MM
    opts.eyeOffsetMm = [0, 0]
  }
}

function setFiducial(v: boolean) {
  if (opts.fiducial === v) return
  pushHistory()
  opts.fiducial = v
}

const lampNaming = ref(false)
const lampName = ref('')
const lampNameInput = ref<HTMLInputElement | null>(null)

function openSaveLamp() {
  lampName.value = ''
  lampNaming.value = true
  void nextTick(() => lampNameInput.value?.focus())
}

function submitSaveLamp() {
  const name = lampName.value.trim()
  if (!name) return
  opts.lampPreset = saveUserLamp(name, opts.lampMm, opts.distanceMm).id
  lampNaming.value = false
}

function removeUserLamp() {
  deleteUserLamp(opts.lampPreset)
  opts.lampPreset = matchLampPreset(opts.lampMm, opts.distanceMm)
}

function updateLampCylindrical(radiusMm: number, azimuthDeg: number, upMm: number) {
  opts.lampRadiusMm = Math.min(LAMP_REACH_MM, Math.max(0, Math.round(radiusMm)))
  opts.lampAzimuthDeg = ((Math.round(azimuthDeg) % 360) + 360) % 360
  opts.lampMm = cylindricalToLampMm(opts.lampRadiusMm, opts.lampAzimuthDeg, upMm)
  opts.lampPreset = matchLampPreset(opts.lampMm, opts.distanceMm)
}

function setLampAzimuth(deg: number) {
  updateLampCylindrical(opts.lampRadiusMm, deg, opts.lampMm[2])
}

function setLampRadius(r: number) {
  updateLampCylindrical(r, opts.lampAzimuthDeg, opts.lampMm[2])
}

function setLampUp(z: number) {
  updateLampCylindrical(opts.lampRadiusMm, opts.lampAzimuthDeg, z)
}

function setDistance(v: number) {
  opts.distanceMm = Math.round(v)
  opts.lampPreset = matchLampPreset(opts.lampMm, opts.distanceMm)
}

const cm = (x: number) => t('holo.cm', { n: Math.round(Math.abs(x) / 5) / 2 })

// The lamp, eye offset, fiducial, and distance belong to the scene, so they are saved, opened and undone with
// it; a preset's name is only read off them.
const sameEyeOffset = (a?: [number, number], b?: [number, number]) =>
  (a?.[0] ?? 0) === (b?.[0] ?? 0) && (a?.[1] ?? 0) === (b?.[1] ?? 0)
watch(() => [...opts.lampMm], (v) => {
  if (String(v) !== String(scene.value.lampMm)) scene.value.lampMm = [...v] as Vec3
}, { immediate: true })
watch(() => opts.distanceMm, (v) => {
  if (scene.value.distanceMm !== v) scene.value.distanceMm = v
}, { immediate: true })
watch(() => [...opts.eyeOffsetMm], (v) => {
  const next = v as [number, number]
  if (sameEyeOffset(next, scene.value.eyeOffsetMm)) return
  if (next[0] !== 0 || next[1] !== 0) scene.value.eyeOffsetMm = [...next] as [number, number]
  else delete scene.value.eyeOffsetMm
}, { immediate: true })
watch(() => opts.fiducial, (v) => {
  if (Boolean(scene.value.fiducial) === v) return
  if (v) scene.value.fiducial = true
  else delete scene.value.fiducial
}, { immediate: true })
watch(() => scene.value, (sc) => {
  if (sc.distanceMm == null) sc.distanceMm = opts.distanceMm
  else opts.distanceMm = sc.distanceMm
  if (!sc.lampMm) sc.lampMm = [...opts.lampMm] as Vec3
  else if (String(sc.lampMm) !== String(opts.lampMm)) {
    opts.lampMm = [...sc.lampMm]
    syncCylindricalFromLampMm(sc.lampMm)
  }
  const scEye: [number, number] = sc.eyeOffsetMm ? [...sc.eyeOffsetMm] : [0, 0]
  if (!sameEyeOffset(scEye, opts.eyeOffsetMm)) opts.eyeOffsetMm = scEye
  const scFid = Boolean(sc.fiducial)
  if (scFid !== opts.fiducial) opts.fiducial = scFid
  opts.lampPreset = matchLampPreset(opts.lampMm, opts.distanceMm, opts.eyeOffsetMm)
})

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
const recentDesigns = ref<RecentDesign[]>([])
/** A recent design's lesser actions, behind its "more" button. */
function recentMenu(r: RecentDesign): MenuItem[] {
  const items: MenuItem[] = []
  if (r.found) items.push({ key: 'reveal', title: t(mac ? 'holo.revealMac' : 'holo.reveal'), icon: mdiFolderSearchOutline, run: () => void revealRecent(r) })
  items.push({ key: 'forget', title: t('holo.forgetRecent'), icon: mdiClose, run: () => void forgetRecent(r) })
  return items
}
async function loadRecents() {
  try {
    recentDesigns.value = await call<RecentDesign[]>('design_recents')
  } catch {
    recentDesigns.value = []
  }
}
/** Back to the list with nothing open; unsaved changes are asked about first (`guardUnsaved`). */
function closeDesign() {
  const empty = emptyScene()
  scene.value = empty
  positionId.value = empty.positions[0].id
  pickedRaw.value = []
  selectedId.value = null
  selectedImageId.value = null
  selectedCropId.value = null
  designDir.value = null
  draftName.value = ''
  editing.value = null
  missingFiles.value = []
  undoStack.value = []
  redoStack.value = []
  markSaved()
  tab.value = 'edit'
  home.value = true
  void loadRecents()
}
/** The editor, once a design is in it. */
function enterDesign() {
  home.value = false
}
function openRecent(r: RecentDesign) {
  void openDesignAt(r.dir)
}
async function revealRecent(r: RecentDesign) {
  try {
    await revealPath(r.dir)
  } catch (e) {
    notifyError(String(e))
  }
}
async function forgetRecent(r: RecentDesign) {
  try {
    recentDesigns.value = await call<RecentDesign[]>('design_forget_recent', { dir: r.dir })
  } catch (e) {
    notifyError(String(e))
  }
}
/** Point a moved design at its new folder, then open it there. */
async function relocateRecent(r: RecentDesign) {
  const dir = await pickDesign()
  if (!dir) return
  try {
    recentDesigns.value = await call<RecentDesign[]>('design_relocate_recent', { old: r.dir, dir })
  } catch (e) {
    notifyError(String(e))
    return
  }
  await openDesignAt(dir)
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
  await openSaveDesignDialog(false)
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

const INVALID_DESIGN_NAME_RE = /[\/\\:*?"<>|]/
const MAX_DESIGN_NAME_LEN = 100

type DesignFolderState = 'missing' | 'empty' | 'design' | 'other'

// ---- The design's name and description, edited in place ----
const editing = ref<'name' | 'description' | null>(null)
const draft = ref('')
const editError = ref('')
const editInput = ref<HTMLInputElement | null>(null)

function startEdit(field: 'name' | 'description') {
  editing.value = field
  draft.value = field === 'name' ? designName.value : (scene.value.description ?? '')
  editError.value = ''
  void nextTick(() => {
    editInput.value?.focus()
    editInput.value?.select()
  })
}
function cancelEdit() {
  editing.value = null
  editError.value = ''
}
/** Enter: a name that cannot be used stays open with the reason; anything else is kept. */
async function commitEdit() {
  const field = editing.value
  if (!field) return
  const text = draft.value.trim()
  if (field === 'name') {
    const error = designNameError(text)
    if (error) {
      editError.value = error
      return
    }
  }
  cancelEdit()
  if (field === 'name') await renameDesign(text)
  else setDescription(text)
}
/** Leaving the field keeps what is good and drops what is not, saying why. */
function blurEdit() {
  if (editing.value === 'name') {
    const error = designNameError(draft.value.trim())
    if (error) {
      cancelEdit()
      notifyError(error)
      return
    }
  }
  void commitEdit()
}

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
    for (const q of sc.positions) {
      for (const i of q.items) {
        i.path = rebase(i.path)
        if (isSequence(i)) i.frames = i.frames.map(rebase)
      }
      for (const c of q.crops) if (c.kind === 'mask') c.path = rebase(c.path)
    }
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
    // A template keeps its own lamp.
    const sc = cloneScene(scene.value)
    sc.lampMm = [...opts.lampMm] as Vec3
    await call('design_template_save', { name, scene: sc })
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
  selectedId.value = null
  selectedImageId.value = null
  selectedCropId.value = null
  await nextTick()
  const thumb = (await designThumb(512)) ?? ''
  if (!thumb) {
    notifyError(t('holo.submitNoPicture'))
    return
  }
  const sc = cloneScene(scene.value)
  sc.lampMm = [...opts.lampMm] as Vec3
  sc.distanceMm = opts.distanceMm
  try {
    const file = await call<string>('community_export', { scene: sc, name, description, thumb })
    await revealPath(file)
    await openInBrowser(submissionUrl(name, description))
    notifySuccess(t('holo.submitReady'))
  } catch (e) {
    notifyError(String(e))
  }
}

const saveDesignDialog = ref(false)
const saveDesignAsNew = ref(false)
const saveDesignName = ref('')
const saveDesignLocation = ref('')
const saveDesignError = ref('')
const saveDesignBusy = ref(false)
const saveNameInput = ref<HTMLInputElement | null>(null)
const pendingOverwrite = ref<{ dir: string; name: string; location: string } | null>(null)
let openingSaveDialog = false

function joinFolderPath(parent: string, name: string): string {
  const p = parent.trim()
  if (!p) return name
  const sep = p.includes('\\') && !p.includes('/') ? '\\' : '/'
  if (p === '/' || p === '\\') return `${p}${name}`
  return `${p.replace(/[\\/]+$/, '')}${sep}${name}`
}

const saveDesignTrimmedName = computed(() => saveDesignName.value.trim())
/** Why `name` (trimmed) cannot name a design folder, or ''. */
function designNameError(name: string) {
  if (!name) return t('holo.nameEmpty')
  if (name === '.' || name === '..') return t('holo.nameReserved')
  if (INVALID_DESIGN_NAME_RE.test(name)) return t('holo.nameInvalidChars')
  if (name.length > MAX_DESIGN_NAME_LEN) return t('holo.nameTooLong')
  return ''
}
const saveDesignNameError = computed(() => designNameError(saveDesignTrimmedName.value))
const saveDesignTargetPath = computed(() =>
  saveDesignLocation.value.trim() && saveDesignTrimmedName.value
    ? joinFolderPath(saveDesignLocation.value, saveDesignTrimmedName.value)
    : '',
)
const canSubmitSaveDesign = computed(
  () => !saveDesignBusy.value && !saveDesignNameError.value && !!saveDesignLocation.value.trim(),
)

watch([saveDesignName, saveDesignLocation], () => {
  saveDesignError.value = ''
})

function closeSaveDesignDialog() {
  if (saveDesignBusy.value) return
  saveDesignDialog.value = false
  saveDesignError.value = ''
  afterSave = null
}

async function openSaveDesignDialog(asNew: boolean) {
  if (openingSaveDialog || saveDesignDialog.value || pendingOverwrite.value) return
  openingSaveDialog = true
  try {
    saveDesignAsNew.value = asNew
    saveDesignName.value = designName.value
    saveDesignError.value = ''
    saveDesignLocation.value = s.designLocation || (await defaultDesignLocation())
    saveDesignDialog.value = true
    void nextTick(() => {
      saveNameInput.value?.focus()
      saveNameInput.value?.select()
    })
  } finally {
    openingSaveDialog = false
  }
}

async function chooseSaveLocation() {
  const picked = await pickFolder(saveDesignLocation.value || undefined)
  if (picked) saveDesignLocation.value = picked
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

/** The design's picture (holo/designThumb), `px` square, as a PNG data URL; null before the view is up. */
async function designThumb(px: number): Promise<string | null> {
  const shot = await designShots(Math.round(px * THUMB_DISC))
  return shot ? composeThumb(shot.design, shot.simulated, px) : null
}

/** The design's disc face on, `px` square: as designed, and as solved and seen once the solve is done. */
async function designShots(px: number) {
  const solved = await settledWeights()
  const q = position.value
  const look = solved && tables.value
    ? { weights: solved, tables: tables.value, innerRadiusMm: radii.value.inner, outerRadiusMm: radii.value.outer, turnDeg: q.spin ? 0 : q.phiDeg, lampMm: opts.lampMm, distanceMm: opts.distanceMm, eyeOffsetMm: opts.eyeOffsetMm }
    : null
  return viewportRef.value?.portraits(px, look) ?? null
}

/** A saved design's two thumbnails, one disc each, made once its solve is done; a failure only leaves the old ones. */
async function keepThumb(dir: string) {
  try {
    const version = sceneVersion
    const q = position.value
    const turnDeg = q.spin ? 0 : q.phiDeg
    // As designed, at once: whatever comes after saving (closing, opening another) changes the view.
    const now = viewportRef.value?.portraits(THUMB_PX, null)
    if (!now) return
    // As seen: from the solve of this very design, already done or done soon; else it waits for the next save.
    const solved = solvedVersion === version ? weights.value : await Promise.race([settledWeights(), wait(SEEN_WAIT_MS).then(() => null)])
    const look = solved && tables.value && sceneVersion === version
      ? { weights: solved, tables: tables.value, innerRadiusMm: radii.value.inner, outerRadiusMm: radii.value.outer, turnDeg, lampMm: opts.lampMm, distanceMm: opts.distanceMm, eyeOffsetMm: opts.eyeOffsetMm }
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
    const saved = validateScene(await call<HoloScene>('design_save', { dir, scene: cloneScene(scene.value) }))
    // Only the paths change: they now point at the copies inside the folder.
    for (const q of scene.value.positions) {
      const sq = saved.positions.find((x) => x.id === q.id)
      if (!sq) continue
      for (const i of q.items) {
        const si = sq.items.find((x) => x.id === i.id)
        if (!si) continue
        i.path = si.path
        if (isSequence(i) && isSequence(si)) {
          i.frames = [...si.frames]
          i.path = si.frames[0] ?? si.path
        }
      }
      for (const c of q.crops) {
        if (c.kind !== 'mask') continue
        const sc = sq.crops.find((x): x is HoloMaskCrop => x.kind === 'mask' && x.id === c.id)
        if (sc) c.path = sc.path
      }
    }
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

async function submitSaveDesign() {
  if (!canSubmitSaveDesign.value) return
  const name = saveDesignTrimmedName.value
  const location = saveDesignLocation.value.trim()
  const dir = joinFolderPath(location, name)
  saveDesignBusy.value = true
  saveDesignError.value = ''
  try {
    const state = await call<DesignFolderState>('design_folder_state', { dir })
    if (state === 'other') {
      saveDesignError.value = t('holo.folderOccupied')
      return
    }
    if (state === 'design') {
      pendingOverwrite.value = { dir, name, location }
      return
    }
    if (await commitSaveDesign(dir, location)) {
      saveDesignDialog.value = false
    }
  } catch (e) {
    saveDesignError.value = String(e)
  } finally {
    saveDesignBusy.value = false
  }
}

async function confirmOverwriteDesign() {
  const target = pendingOverwrite.value
  if (!target || saveDesignBusy.value) return
  saveDesignBusy.value = true
  try {
    const ok = await commitSaveDesign(target.dir, target.location)
    pendingOverwrite.value = null
    if (ok) saveDesignDialog.value = false
  } finally {
    saveDesignBusy.value = false
  }
}

/** Save into the design's folder, or open the save dialog when there is none yet or `asNew`. */
async function saveDesign(asNew = false) {
  if (!asNew && designDir.value) {
    await commitSaveDesign(designDir.value)
    return
  }
  await openSaveDesignDialog(asNew)
}

async function openDesign() {
  const path = await pickDesign()
  if (path) await openDesignAt(path)
}

async function openDesignAt(path: string) {
  try {
    const opened = await call<{ scene: unknown; dir: string | null }>('design_open', { path })
    await applyLoadedScene(validateScene(opened.scene), opened.dir)
    enterDesign()
    notifySuccess(t('holo.opened', { name: fileName(opened.dir ?? path) }))
    if (opened.dir && !missingFiles.value.length) void refreshThumbs(opened.dir)
  } catch (e) {
    notifyError(String(e))
    void loadRecents()
  }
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
  const defaultSize: DiscSizeCm = s.preset && s.preset.media !== 'cd' ? sizeCm(s.preset) : 12
  if (start.kind === 'blank') {
    const fresh = emptyScene(defaultSize)
    fresh.lampMm = [...LAMP_HELD_MM] as Vec3
    fresh.distanceMm = DEFAULT_DISTANCE_MM
    fresh.fiducial = true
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
  if (target.description) scene.value.description = target.description
  draftName.value = target.name
  // Saved first, so a folder that cannot be written keeps the dialog open.
  if (!(await commitSaveDesign(target.dir, target.location))) throw t('wizard.saveFailed')
  wizardOpen.value = false
  enterDesign()
}

async function applyLoadedScene(loaded: HoloScene, dir: string | null) {
  const missing = await ensureMeshesLoaded(allModels(loaded))
  const imagePaths = new Set<string>([
    ...allPictures(loaded).map((i) => i.path),
    ...allSequences(loaded).flatMap((seq) => seq.frames),
  ])
  for (const q of loaded.positions) {
    for (const c of q.crops) {
      if (c.kind === 'mask') imagePaths.add(c.path)
    }
  }
  // A picture, sequence frame, or crop mask is there if it can be read.
  for (const path of imagePaths) {
    try {
      pictures.value[path] = await call<ArtworkAnalysis>('analyze_artwork', { imagePath: path })
    } catch {
      missing.push(path)
    }
  }
  const missingSet = new Set(missing)
  const positions = loaded.positions.map((q) => ({
    ...q,
    items: q.items.flatMap((i): HoloItem[] => {
      if (isSequence(i)) {
        const keptFrames = i.frames.filter((f) => !missingSet.has(f))
        return keptFrames.length ? [{ ...i, frames: keptFrames, path: keptFrames[0] }] : []
      }
      return missingSet.has(i.path) ? [] : [i]
    }),
    crops: q.crops.filter((c) => c.kind !== 'mask' || !missingSet.has(c.path)),
  }))
  missingFiles.value = missing.map((p) => fileName(p))
  // Everything else as it was read: only what cannot be found is left out.
  scene.value = { ...loaded, positions }
  positionId.value = positions[0].id
  lookTurn.value = positions[0].phiDeg
  selectedId.value = positions[0].items.find(isModel)?.id ?? null
  selectedImageId.value = null
  selectedCropId.value = null
  designDir.value = dir
  draftName.value = ''
  editing.value = null
  undoStack.value = []
  redoStack.value = []
  markSaved()
}


// ---- Drag & drop (HTML5 + Tauri native file drop) ----
const MODEL_EXT_RE = /\.(obj|glb|gltf)$/i
const BLEND_EXT_RE = /\.blend$/i

async function importBlendFile(blendPath: string) {
  const name = fileBaseName(blendPath)
  loadingMesh.value = true
  loadError.value = ''
  notifySuccess(t('holo.importingBlend', { name }))
  try {
    await call('blender_import_blend', {
      req: {
        blendPath,
        kind: 'model',
        name,
      },
    })
  } catch (e) {
    const msg = String(e)
    loadError.value = msg
    notifyError(msg)
  } finally {
    loadingMesh.value = false
  }
}

function onDragOver(e: DragEvent) {
  if (e.dataTransfer?.types.includes('Files')) dropHover.value = true
}
function onDragLeave(e: DragEvent) {
  if (e.currentTarget === e.target) dropHover.value = false
}
async function onDrop(e: DragEvent) {
  dropHover.value = false
  if (home.value) return
  const files = Array.from(e.dataTransfer?.files ?? [])
  for (const f of files) {
    const p = (f as File & { path?: string }).path ?? f.name
    if (MODEL_EXT_RE.test(p)) {
      await addModelPath(p, fileBaseName(f.name))
    } else if (BLEND_EXT_RE.test(p)) {
      await importBlendFile(p)
    }
  }
}

let unlistenTauriDrop: (() => void) | null = null
async function setupTauriFileDrop() {
  if (!('__TAURI_INTERNALS__' in window)) return
  try {
    const { getCurrentWebview } = await import('@tauri-apps/api/webview')
    unlistenTauriDrop = await getCurrentWebview().onDragDropEvent((ev) => {
      if (s.view !== 'holo' || home.value) return
      if (ev.payload.type === 'enter' || ev.payload.type === 'over') {
        dropHover.value = true
      } else if (ev.payload.type === 'leave') {
        dropHover.value = false
      } else if (ev.payload.type === 'drop') {
        dropHover.value = false
        for (const fp of ev.payload.paths) {
          if (MODEL_EXT_RE.test(fp)) void addModelPath(fp)
          else if (BLEND_EXT_RE.test(fp)) void importBlendFile(fp)
        }
      }
    })
  } catch {
    // Webview drop API unavailable; HTML5 fallback remains active.
  }
}

// ---- Preview & Burn pipeline ----
function activePresetForPreview(): DiscGeometryPreset {
  if (s.preset && s.preset.media !== 'cd' && sizeCm(s.preset) === designSize.value) {
    return s.preset
  }
  return designSize.value === 8 ? FALLBACK_MINI_DVD_PRESET : FALLBACK_DVD_PRESET
}

const sceneOptions = () => ({
  distanceMm: opts.distanceMm,
  eyeOffsetMm: opts.eyeOffsetMm,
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

/** Solves the scene as it is now, coarse first; a change on the way starts over. */
async function solveScene() {
  if (solving) return
  solving = true
  try {
    while (solvedVersion !== sceneVersion) {
      const version = sceneVersion
      // Nothing to solve: what the last scene left must not stay.
      if (!visibleObjects.value.length && !scenePictures.value.length && !visibleSequences.value.length) {
        weights.value = null
        solvedVersion = version
        break
      }
      const request = { scene: cloneScene(scene.value), options: sceneOptions(), preset: activePresetForPreview() }
      previewBusy.value = true
      const key = `${request.preset.id} ${request.preset.channelBitLengthNm} ${request.preset.basePitchUm}`
      if (tablesFor !== key) {
        tables.value = await call<ArrayBuffer>('holo_response_tables', { preset: request.preset })
        tablesFor = key
      }
      const began = performance.now()
      for (const stride of LOOK_STRIDES) {
        const options = { ...request.options, stride }
        const solved = await call<ArrayBuffer>('holo_scene_weights', { ...request, options, tone: carveTone() })
        if (version !== sceneVersion) break
        if (stride === 1) {
          weights.value = solved
          solvedVersion = version
        } else if (!weights.value || performance.now() - began >= COARSE_AFTER_MS) {
          weights.value = solved
        }
      }
    }
  } catch (e) {
    solvedVersion = sceneVersion
    notifyError(String(e))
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
  const guidePos = positionObjects.value.some((o) => o.visible)
    ? position.value
    : sceneSnapshot.positions.find((q) => q.items.some((o) => isModel(o) && o.visible)) ?? null
  // Counted now, worded when shown, so a change of language reaches the burn page.
  const models = visibleObjects.value.length
  const pictures = scenePictures.value.length
  const sequences = visibleSequences.value.length
  const note = () =>
    models
      ? t('holo.burnNoteModels', { n: models })
      : pictures
        ? t('holo.burnNoteImages', { n: pictures })
        : t('holo.burnNoteSequences', { n: sequences })
  const build = async (path: string, ctx: StepContext) => {
    ctx.report(5, () => t('holo.previewSolve'))
    const discSectors = discSectorsFor(s.drive, preset)
    await call('holo_build_scene_iso', { preset, scene: sceneSnapshot, options: sceneOpts, tone, outputIsoPath: path, discSectors })
  }
  return { guidePos, note, build }
}

/** How the burn page shows the disc being looked at, from `guidePos`. */
function viewingOf(guidePos: HoloPosition | null): ViewingSetup | undefined {
  return guidePos
    ? { ...lookOf(guidePos), lampMm: [...opts.lampMm] as Vec3, distanceMm: opts.distanceMm, eyeOffsetMm: opts.eyeOffsetMm, discOuterMm: physicalOuterOfSize(designSize.value) }
    : undefined
}

/** The design face on, as the editor shows it, for the burn page's disc. */
function designPicture(): DiscPicture | undefined {
  const shot = home.value ? null : viewportRef.value?.portraits(BURN_PICTURE_PX, null)
  return shot ? { image: shot.design, halfMm: portraitHalfMm(physicalOuterOfSize(designSize.value)) } : undefined
}
/** The burn page's design picture, px square: sharp on the stage's disc at any window size. */
const BURN_PICTURE_PX = 1024

function burnDesign() {
  if (sizeMismatch.value) {
    notifyError(t('holo.sizeMismatch', { design: designSize.value, preset: presetSize.value ?? 12 }))
    return
  }
  const { guidePos, note, build } = discImage()
  const preset = s.preset!
  p.openBurn({
    title: () => t('holo.burnTitle'),
    note,
    fileName: 'holo.iso',
    prepareLabel: () => t('holo.compose'),
    viewing: viewingOf(guidePos),
    picture: designPicture(),
    prepare: build,
    // A design burned with a calibration proves it as well as a carved picture does.
    rateIssue: issueOf(preset.id) ?? undefined,
    shareable: preset.id.startsWith('user-') ? preset : undefined,
    onBurned: () => s.markBurned(preset),
  })
}

/** The same image as a burn makes, written to a file the user picks; nothing touches a disc. */
async function exportDesignIso() {
  if (sizeMismatch.value) {
    notifyError(t('holo.sizeMismatch', { design: designSize.value, preset: presetSize.value ?? 12 }))
    return
  }
  const { build } = discImage()
  const out = await pickSavePath(`${designName.value}.iso`)
  if (!out) return
  p.open({
    title: () => t('carve.exportTitle'),
    note: fileName(out),
    writes: false,
    doneMessage: () => t('carve.exported', { name: fileName(out) }),
    steps: [{ label: () => t('holo.compose'), estimate: () => COMPOSE_SECONDS, timing: () => ({ key: 'prepare', scope: 'holo.iso' }), run: (ctx) => build(out, ctx) }],
  })
}

// ---- Keyboard shortcuts ----
function isTypingTarget(el: EventTarget | null): boolean {
  if (!(el instanceof HTMLElement)) return false
  const tag = el.tagName
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || el.isContentEditable
}

function onKeyDown(e: KeyboardEvent) {
  if (s.view !== 'holo' || home.value || isTypingTarget(e.target)) return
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
    if (key === 'q') { gizmoMode.value = 'all'; e.preventDefault() }
    else if (key === 'h') { isolate.value = !isolate.value; e.preventDefault() }
    else if (key === 'w') { gizmoMode.value = 'translate'; e.preventDefault() }
    else if (key === 'e') { gizmoMode.value = 'rotate'; e.preventDefault() }
    else if (key === 'r') { gizmoMode.value = 'scale'; e.preventDefault() }
    else if (key === 'f' && selectedObj.value) { viewportRef.value?.focusSelected(); e.preventDefault() }
    else if ((e.key === 'Delete' || e.key === 'Backspace') && (selectedObj.value || selectedImage.value || selectedSequence.value || selectedCrop.value)) {
      deleteSelected()
      e.preventDefault()
    }
  }
}

// ---- Reactive persistence & preview watchers ----
watch(scene, sceneChanged, { deep: true })

watch([opts, () => s.preset], sceneChanged, { deep: true })
// Flat pictures and sequences are previewed with the burn safety they will be burned with.
watch(() => [s.config.servoSafeDither, s.config.maxDarkDutyCycle], () => {
  if (scenePictures.value.length || visibleSequences.value.length) sceneChanged()
})

// ---- Blender Bridge & MCP live sync ----
function ensureOpenSceneForAutomation(discSizeCm?: DiscSizeCm, name?: string) {
  if (!home.value) return
  const defaultSize: DiscSizeCm = discSizeCm ?? (s.preset && s.preset.media !== 'cd' ? sizeCm(s.preset) : 12)
  const fresh = emptyScene(defaultSize)
  fresh.lampMm = [...LAMP_HELD_MM] as Vec3
  fresh.distanceMm = DEFAULT_DISTANCE_MM
  scene.value = fresh
  positionId.value = fresh.positions[0].id
  lookTurn.value = fresh.positions[0].phiDeg
  pickedRaw.value = []
  selectedId.value = null
  selectedImageId.value = null
  selectedCropId.value = null
  designDir.value = null
  draftName.value = name ?? ''
  editing.value = null
  missingFiles.value = []
  undoStack.value = []
  redoStack.value = []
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
      if (item.kind === kind && item.sourceKey === sourceKey) {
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
  const stillUsed =
    scenePictures.value.some((p) => p.path === oldPath) ||
    sceneSequences.value.some((seq) => seq.path === oldPath || seq.frames.includes(oldPath)) ||
    scene.value.positions.some((q) => q.crops.some((c) => c.kind === 'mask' && c.path === oldPath))
  if (!stillUsed) {
    delete pictures.value[oldPath]
  }
}

async function handleBlenderImport(payload: BlenderImportPayload) {
  ensureOpenSceneForAutomation()
  const isLive = !!payload.liveUpdate && !!payload.sourceKey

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
          linked.item.motion = asMotion(payload.motion)
        }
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
        goToPosition(nonSpin.id)
      } else {
        const q = makePosition(freePhi(scene.value.positions))
        scene.value.positions.push(q)
        goToPosition(q.id)
      }
    }
    loadingMesh.value = true
    loadError.value = ''
    try {
      await loadMeshForPath(payload.path)
      pushHistory()
      const place = defaultObjectPlacement(s.preset, positionObjects.value.length, designSize.value)
      const obj: HoloSceneObject = {
        kind: 'model',
        id: makeObjectId(),
        path: payload.path,
        name: payload.name || fileBaseName(payload.path),
        visible: true,
        style: defaultInkStyle(),
        motion: payload.motion ? asMotion(payload.motion) : defaultMotion(),
        mode: payload.mode === 'transform' ? 'transform' : 'real',
        parallax: DEFAULT_PARALLAX,
        tiltDeg: typeof payload.tiltDeg === 'number' && Number.isFinite(payload.tiltDeg) ? Math.min(30, Math.max(0, payload.tiltDeg)) : 0,
        ...(payload.colour ? { colour: true } : {}),
        ...(payload.sourceKey ? { sourceKey: payload.sourceKey } : {}),
        positionMm: payload.positionMm ?? place.positionMm,
        rotationDeg: payload.rotationDeg ?? place.rotationDeg,
        scaleMm: payload.scaleMm ?? place.scaleMm,
      }
      position.value.items.unshift(obj)
      chooseModel(obj.id)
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
      const a = payload.analysis ?? (await call<ArtworkAnalysis>('analyze_artwork', { imagePath: payload.path }))
      pictures.value[payload.path] = a
      const linked = isLive ? findBySourceKey('picture', payload.sourceKey) : null
      if (linked) {
        const oldPath = linked.item.path
        linked.item.path = payload.path
        linked.item.width = a.width
        linked.item.height = a.height
        if (payload.colourSolver === 'enhanced') delete linked.item.colourSolver
        else if (payload.colourSolver === 'original') linked.item.colourSolver = 'original'
        if (payload.deadZoneFill === 'background') delete linked.item.deadZoneFill
        else if (payload.deadZoneFill === 'spinFill') linked.item.deadZoneFill = 'spinFill'
        if (oldPath !== payload.path) evictUnusedPictureCache(oldPath)
        return
      }
      pushHistory()
      const l = makeLayer(payload.path, a, positionImages.value.length === 0 && positionSequences.value.length === 0)
      if (payload.name) l.name = payload.name
      position.value.items.unshift({
        ...l,
        invert: false,
        kind: 'picture',
        colour: payload.colour ?? true,
        ...(typeof payload.exposure === 'number' && Number.isFinite(payload.exposure)
          ? { exposure: Math.min(1.5, Math.max(0.3, payload.exposure)) }
          : {}),
        ...(payload.colourSolver === 'original' ? { colourSolver: 'original' as const } : {}),
        ...(payload.deadZoneFill === 'spinFill' ? { deadZoneFill: 'spinFill' as const } : {}),
        ...(payload.sourceKey ? { sourceKey: payload.sourceKey } : {}),
      })
      choosePicture(l.id)
      openPositionPart('contents')
      tab.value = 'edit'
    } catch (e) {
      if (!payload.liveUpdate) notifyError(String(e))
    }
    return
  }

  if (payload.kind === 'sequence') {
    const frames = payload.frames.filter((f) => typeof f === 'string' && f.trim().length > 0)
    if (!frames.length) return
    const linked = isLive ? findBySourceKey('sequence', payload.sourceKey) : null
    if (linked) {
      try {
        const first = frames[0]
        const a0 = payload.analysis ?? pictures.value[first] ?? (await call<ArtworkAnalysis>('analyze_artwork', { imagePath: first }))
        pictures.value[first] = a0
        void Promise.allSettled(
          frames.slice(1).map(async (f) => {
            if (!pictures.value[f]) {
              pictures.value[f] = await call<ArtworkAnalysis>('analyze_artwork', { imagePath: f })
            }
          }),
        )
        const oldFrames = [...linked.item.frames]
        linked.item.frames = frames
        linked.item.path = first
        linked.item.width = a0.width
        linked.item.height = a0.height
        if (payload.spin === true) linked.item.spin = true
        else if (payload.spin === false) delete linked.item.spin
        if (payload.deadZoneFill === 'background') delete linked.item.deadZoneFill
        else if (payload.deadZoneFill === 'spinFill') linked.item.deadZoneFill = 'spinFill'
        for (const oldF of oldFrames) {
          if (!frames.includes(oldF)) evictUnusedPictureCache(oldF)
        }
      } catch (e) {
        if (!payload.liveUpdate) notifyError(String(e))
      }
      return
    }

    await addSequenceFrames(frames, {
      name: payload.name,
      colour: payload.colour,
      tiltDeg: payload.tiltDeg,
      exposure: payload.exposure,
      multiplex: payload.multiplex,
      stripWidthMm: payload.stripWidthMm,
      suppression: payload.suppression,
      spin: payload.spin,
      deadZoneFill: payload.deadZoneFill,
      firstAnalysis: payload.analysis,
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
  return asMotion(raw)
}

function moveItemToPosition(loc: { pos: HoloPosition; idx: number; item: HoloItem }, targetPosId?: string, index?: number) {
  const dest = targetPosId ? scene.value.positions.find((q) => q.id === targetPosId) : loc.pos
  if (!dest) return
  if (dest.spin && loc.item.kind === 'model') return
  const [moved] = loc.pos.items.splice(loc.idx, 1)
  const insertAt = typeof index === 'number' && Number.isFinite(index)
    ? Math.max(0, Math.min(dest.items.length, Math.round(index)))
    : dest.id === loc.pos.id
      ? Math.max(0, Math.min(dest.items.length, loc.idx))
      : 0
  dest.items.splice(insertAt, 0, moved)
}

async function handleSceneCommand(cmd: BlenderSceneCommand) {
  if (cmd.op === 'open_design') {
    await openDesignAt(cmd.path)
    return
  }

  if (cmd.op === 'new_design') {
    const size: DiscSizeCm = cmd.discSizeCm === 8 ? 8 : 12
    const fresh = emptyScene(size)
    fresh.lampMm = [...LAMP_HELD_MM] as Vec3
    fresh.distanceMm = DEFAULT_DISTANCE_MM
    fresh.fiducial = true
    scene.value = fresh
    positionId.value = fresh.positions[0].id
    lookTurn.value = fresh.positions[0].phiDeg
    pickedRaw.value = []
    selectedId.value = null
    selectedImageId.value = null
    selectedCropId.value = null
    designDir.value = null
    draftName.value = cmd.name ?? ''
    editing.value = null
    missingFiles.value = []
    undoStack.value = []
    redoStack.value = []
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
      applyLampPreset(cmd.lampPreset as LampPresetId)
    }
    applyLightingCommand(cmd)
    if (cmd.discSizeCm === 8 || cmd.discSizeCm === 12) {
      scene.value.discSizeCm = cmd.discSizeCm
    }
    if (typeof cmd.description === 'string') {
      scene.value.description = cmd.description.trim() || undefined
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
        : dataSources.value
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
      if (target) goToPosition(target.id)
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
      const idx = typeof cmd.index === 'number' && Number.isFinite(cmd.index)
        ? Math.max(0, Math.min(scene.value.positions.length, Math.round(cmd.index)))
        : scene.value.positions.length
      scene.value.positions.splice(idx, 0, q)
      goToPosition(q.id)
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
      copy.items = copy.items.map((i) => ({
        ...i,
        id: i.kind === 'model' ? makeObjectId() : i.kind === 'sequence' ? makeSequenceId() : crypto.randomUUID(),
      }))
      const at = scene.value.positions.indexOf(src)
      scene.value.positions.splice(at + 1, 0, copy)
      goToPosition(copy.id)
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
        if (target.id === position.value.id) lookTurn.value = target.phiDeg
      }
      if (cmd.neutral === null) {
        delete target.neutral
      } else if (typeof cmd.neutral === 'number' && Number.isFinite(cmd.neutral)) {
        target.neutral = Math.max(0, cmd.neutral)
      }
      return
    }
    if (action === 'remove') {
      if (scene.value.positions.length < 2) return
      const target = (typeof cmd.id === 'string' ? scene.value.positions.find((q) => q.id === cmd.id) : null) ?? position.value
      const at = scene.value.positions.indexOf(target)
      pushHistory()
      scene.value.positions = scene.value.positions.filter((q) => q.id !== target.id)
      if (positionId.value === target.id) {
        goToPosition(scene.value.positions[Math.max(0, at - 1)].id)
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
      if (src.mode === 'add' || src.mode === 'subtract') crop.mode = src.mode
      if (crop.kind === 'sector') {
        if (src.side === 'up' || src.side === 'down' || src.side === 'both') crop.side = src.side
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
      if (targetPos.id === position.value.id) selectedCropId.value = null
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
      const idx = typeof cmd.index === 'number' && Number.isFinite(cmd.index)
        ? Math.max(0, Math.min(targetPos.crops.length, Math.round(cmd.index)))
        : targetPos.crops.length
      targetPos.crops.splice(idx, 0, created)
      if (targetPos.id === position.value.id) {
        chooseCrop(created.id)
        openPositionPart('crops')
      }
      return
    }
    const cropId = typeof cmd.cropId === 'string' ? cmd.cropId : ''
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
      if (selectedCropId.value === cropId) selectedCropId.value = null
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
    const loc = locateItem(cmd.id)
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
      if (typeof patch.parallax === 'number' && Number.isFinite(patch.parallax)) target.parallax = Math.min(10, Math.max(0.1, round1(patch.parallax)))
      if (typeof patch.tiltDeg === 'number' && Number.isFinite(patch.tiltDeg)) target.tiltDeg = Math.min(30, Math.max(0, patch.tiltDeg))
      if (typeof patch.colour === 'boolean') {
        if (patch.colour) target.colour = true
        else delete target.colour
      }
      if (patch.style && typeof patch.style === 'object') {
        const st = patch.style as Record<string, unknown>
        for (const k of ['lines', 'shading', 'texture'] as const) {
          if (typeof st[k] === 'number' && Number.isFinite(st[k])) target.style[k] = Math.min(1.5, Math.max(0, st[k] as number))
        }
      }
      if (patch.motion && typeof patch.motion === 'object') {
        target.motion = buildMotionPatch(patch.motion as Record<string, unknown>)
      }
    } else {
      for (const k of ['x', 'y', 'size', 'stretchX', 'stretchY', 'rotationDeg', 'contrast', 'brightness', 'repeatDensity', 'repeatAngle', 'repeatStagger'] as const) {
        if (typeof patch[k] === 'number' && Number.isFinite(patch[k])) target[k] = patch[k] as number
      }
      for (const k of ['invert', 'pixelated', 'repeat', 'ring', 'colour'] as const) {
        if (typeof patch[k] === 'boolean') target[k] = patch[k] as boolean
      }
      if (typeof patch.exposure === 'number' && Number.isFinite(patch.exposure)) {
        target.exposure = Math.min(3, Math.max(0.05, patch.exposure))
      }
      if (patch.deadZoneFill === 'background') delete target.deadZoneFill
      else if (patch.deadZoneFill === 'spinFill') target.deadZoneFill = 'spinFill'
      if (isPicture(target)) {
        if (patch.colourSolver === 'enhanced') delete target.colourSolver
        else if (patch.colourSolver === 'original') target.colourSolver = 'original'
      }
      if (isSequence(target)) {
        if (typeof patch.visible === 'boolean') target.visible = patch.visible
        if (typeof patch.tiltDeg === 'number' && Number.isFinite(patch.tiltDeg)) target.tiltDeg = Math.min(30, Math.max(1, patch.tiltDeg))
        if (patch.multiplex === 'angle') delete target.multiplex
        else if (patch.multiplex === 'radialStrips' || patch.multiplex === 'hogelGrid' || patch.multiplex === 'sectors') {
          target.multiplex = patch.multiplex
        }
        if (typeof patch.stripWidthMm === 'number' && Number.isFinite(patch.stripWidthMm)) {
          target.stripWidthMm = Math.min(4, Math.max(0.25, patch.stripWidthMm))
        }
        if (typeof patch.suppression === 'number' && Number.isFinite(patch.suppression)) {
          target.suppression = Math.min(3, Math.max(0, patch.suppression))
        }
        if (typeof patch.spin === 'boolean') {
          if (patch.spin) target.spin = true
          else delete target.spin
        }
      }
    }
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
    removeItem(scene.value, cmd.id)
    if (selectedId.value === cmd.id) selectedId.value = null
    if (selectedImageId.value === cmd.id) selectedImageId.value = null
    return
  }

  if (cmd.op === 'set_lighting') {
    pushHistory()
    applyLightingCommand(cmd)
  }
}

function applyLightingCommand(cmd: Record<string, unknown>) {
  if (Array.isArray(cmd.lampMm) && cmd.lampMm.length === 3 && cmd.lampMm.every((n) => typeof n === 'number' && Number.isFinite(n))) {
    opts.lampMm = [...cmd.lampMm] as Vec3
    syncCylindricalFromLampMm(opts.lampMm)
  }
  if (typeof cmd.distanceMm === 'number' && Number.isFinite(cmd.distanceMm)) {
    opts.distanceMm = Math.round(Math.min(1200, Math.max(120, cmd.distanceMm)))
  }
  if (cmd.eyeOffsetMm === null) {
    opts.eyeOffsetMm = [0, 0]
  } else if (
    Array.isArray(cmd.eyeOffsetMm) &&
    cmd.eyeOffsetMm.length >= 2 &&
    typeof cmd.eyeOffsetMm[0] === 'number' &&
    typeof cmd.eyeOffsetMm[1] === 'number' &&
    Number.isFinite(cmd.eyeOffsetMm[0]) &&
    Number.isFinite(cmd.eyeOffsetMm[1])
  ) {
    opts.eyeOffsetMm = [
      Math.round(Math.min(300, Math.max(-300, cmd.eyeOffsetMm[0])) * 10) / 10,
      Math.round(Math.min(300, Math.max(-300, cmd.eyeOffsetMm[1])) * 10) / 10,
    ]
  }
  if (typeof cmd.fiducial === 'boolean') {
    opts.fiducial = cmd.fiducial
  }
  if (typeof cmd.chromaWeight === 'number' && Number.isFinite(cmd.chromaWeight)) {
    opts.chromaWeight = Math.min(10, Math.max(0, cmd.chromaWeight))
  }
  if (typeof cmd.exposure === 'number' && Number.isFinite(cmd.exposure)) {
    opts.exposure = Math.min(3, Math.max(0.05, cmd.exposure))
  }
  opts.lampPreset = matchLampPreset(opts.lampMm, opts.distanceMm, opts.eyeOffsetMm)
}

let drainingImports = false
async function drainBlenderImports() {
  if (drainingImports) return
  drainingImports = true
  try {
    while (s.pendingBlenderImports.length > 0) {
      const next = s.pendingBlenderImports.shift()!
      await handleBlenderImport(next)
    }
  } finally {
    drainingImports = false
  }
}

let drainingCommands = false
async function drainSceneCommands() {
  if (drainingCommands) return
  drainingCommands = true
  try {
    while (s.pendingSceneCommands.length > 0) {
      const next = s.pendingSceneCommands.shift()!
      await handleSceneCommand(next)
    }
  } finally {
    drainingCommands = false
  }
}

watch(() => s.pendingBlenderImports.length, () => void drainBlenderImports(), { immediate: true })
watch(() => s.pendingSceneCommands.length, () => void drainSceneCommands(), { immediate: true })

let liveSyncTimer = 0
function scheduleLiveSync() {
  window.clearTimeout(liveSyncTimer)
  liveSyncTimer = window.setTimeout(() => {
    const syncedScene = home.value
      ? null
      : {
          ...cloneScene(scene.value),
          lampMm: [...opts.lampMm] as Vec3,
          distanceMm: opts.distanceMm,
          ...(opts.eyeOffsetMm[0] !== 0 || opts.eyeOffsetMm[1] !== 0 ? { eyeOffsetMm: [...opts.eyeOffsetMm] as [number, number] } : {}),
          ...(opts.fiducial ? { fiducial: true } : {}),
        }
    void call('holo_sync_live_scene', {
      scene: syncedScene,
      designDir: home.value ? null : designDir.value,
      presetId: s.preset?.id ?? null,
      options: home.value
        ? null
        : {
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
  }, 150)
}
watch(
  [
    scene,
    designDir,
    () => s.preset?.id,
    home,
    () => opts.lampMm,
    () => opts.distanceMm,
    () => opts.eyeOffsetMm,
    () => opts.fiducial,
    () => opts.chromaWeight,
    () => opts.exposure,
    () => s.config.servoSafeDither,
    () => s.config.maxDarkDutyCycle,
    positionId,
    tab,
    previewT,
    lookTurn,
  ],
  scheduleLiveSync,
  { deep: true, immediate: true },
)

watch(tab, async (to) => {
  const turn = lookTurn.value - position.value.phiDeg
  const view = viewportRef.value
  if (to === 'preview') {
    await view?.faceOn(turn, SWING_MS)
    if (tab.value === 'preview') shownTab.value = 'preview'
  } else {
    await view?.faceOn(turn, 0)
    shownTab.value = 'edit'
    // Once the preview has faded out.
    window.setTimeout(() => { if (tab.value === 'edit') void viewportRef.value?.faceOff(SWING_MS) }, 200)
  }
})

watch(tab, () => {
  if (tab.value !== 'preview') return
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
    discSize: () => designSize.value,
    canBurn: () => canBurn.value,
    undo,
    redo,
    canUndo: () => !home.value && undoStack.value.length > 0,
    canRedo: () => !home.value && redoStack.value.length > 0,
    duplicate: duplicateSelected,
    remove: deleteSelected,
    burnLook: () => ({ viewing: viewingOf(discImage().guidePos), picture: designPicture() }),
    hasSelection: () => !home.value && !!(itemPicks.value.length || selectedObj.value || selectedImage.value || selectedSequence.value || selectedCrop.value),
  }
  window.addEventListener('keydown', onKeyDown)
  void setupTauriFileDrop()

  void loadRecents()
  void refreshBridgeStatus()
})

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
/* The stage runs to the panel's edge, so the panel keeps its own gap from it. */
.side { width: calc(var(--oc-page-gutter) + 348px + var(--oc-space-lg)); flex: none; min-height: 0; display: flex; flex-direction: column; gap: var(--oc-space-md); padding: 64px var(--oc-space-lg) var(--oc-space-lg) var(--oc-page-gutter); }
/* A scroller clips sideways too: room for the 2px focus ring of full-width fields, the content stays put. */
.fields { width: auto; max-width: none; min-height: 0; overflow-y: auto; scrollbar-gutter: stable; margin-inline: -4px; padding-inline: 4px; }
.fields .section + .section { margin-top: var(--oc-space-sm); }
.actions { flex: none; display: flex; gap: var(--oc-space-sm); }
.cd-hint { flex: none; line-height: 1.5; }
.cd-link { color: var(--oc-fg-accent); cursor: pointer; text-decoration: none; }
.cd-link:hover { text-decoration: underline; }
.obj-list { position: relative; display: flex; flex-direction: column; gap: 2px; }
.obj-row.dragging { position: relative; z-index: 1; cursor: grabbing; box-shadow: inset 0 0 0 1px var(--oc-accent), var(--oc-shadow-md); background: var(--oc-bg-raised); }
.crop-mode { flex: none; }
.design-title { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
.design-name { display: flex; align-items: center; gap: var(--oc-space-sm); min-width: 0; }
.design-name .unsaved { flex: none; color: var(--oc-fg-warning); }
.design-name .placeholder { color: var(--oc-fg-subtle); }
.design-name .edit-input { flex: 1; height: var(--oc-size-md); }
.disc-size-row { margin-top: var(--oc-space-xs); }
.start { flex: 1; min-width: 0; }
.start .lead.missing, .start .said.missing { color: var(--oc-fg-warning); }
/* A design's own picture, two discs on nothing, in place of the folder. */
.start .lead.pictured { background: none; perspective: 160px; }
/* A card with the design on the front and its solved look on the back: it holds, turns over about
   its "/" diagonal, holds, and turns again, each row a little after the one above, so the turn runs
   down the list. The axis runs from bottom left to top right; y points down. */
.start .card { position: relative; width: 100%; height: 100%; transform-style: preserve-3d; }
.start .card.turns { animation: turn-over 9s var(--oc-ease) infinite; animation-delay: calc(var(--row) * 180ms); }
.start .card .face { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; backface-visibility: hidden; }
.start .card .face.back { transform: rotate3d(1, -1, 0, 180deg); }
@keyframes turn-over {
  0%, 42% { transform: rotate3d(1, -1, 0, 0deg); }
  50%, 92% { transform: rotate3d(1, -1, 0, 180deg); }
  100% { transform: rotate3d(1, -1, 0, 360deg); }
}
@media (prefers-reduced-motion: reduce) { .start .card.turns { animation: none; } }
.start .group { display: flex; flex-direction: column; gap: var(--oc-space-xs); }
.image-controls { display: flex; flex-direction: column; gap: var(--oc-space-md); }
.drop { position: relative; width: 100%; height: 148px; border: 1px dashed var(--oc-border-strong); border-radius: var(--oc-radius-control); background: var(--oc-bg-base); overflow: hidden; transition: height var(--oc-duration-layout) var(--oc-ease); }
.drop.compact { height: 72px; }
.drop.compact .formats { display: none; }
.half .formats { white-space: nowrap; }
.drop.over { background-image: linear-gradient(var(--oc-bg-hover), var(--oc-bg-hover)); }
.slash { position: absolute; inset: 0; width: 100%; height: 100%; pointer-events: none; }
.slash line { stroke: var(--oc-border-strong); stroke-width: 1; vector-effect: non-scaling-stroke; }
.half { position: absolute; inset: 0; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: var(--oc-space-2xs); border: 0; background: transparent; color: var(--oc-fg-default); }
.half.model { padding-right: 56%; clip-path: polygon(0 0, 55% 0, 45% 100%, 0 100%); }
.half.picture { padding-left: 56%; clip-path: polygon(55% 0, 100% 0, 100% 100%, 45% 100%); }
.single .half.picture { padding-left: 0; clip-path: none; }
.half:hover:not(:disabled) { background: var(--oc-bg-hover); }
.half:disabled { opacity: var(--oc-opacity-disabled); }
.seq-add-row { display: flex; align-items: center; gap: var(--oc-space-2xs); margin-top: var(--oc-space-xs); }
.seq-scrubber-row { display: flex; align-items: center; gap: var(--oc-space-sm); }
.seq-badge { flex: none; padding: 1px 5px; border-radius: 4px; background: var(--oc-bg-base); }
.live-badge { flex: none; display: inline-flex; align-items: center; color: var(--oc-accent); opacity: 0.9; }
.crop-add-grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: var(--oc-space-2xs); }
img.thumb { object-fit: cover; }
.obj-row { display: flex; align-items: center; gap: var(--oc-space-sm); height: 40px; padding: 0 var(--oc-space-2xs) 0 var(--oc-space-xs); border-radius: var(--oc-radius-control); cursor: pointer; user-select: none; }
.obj-row:hover { background: var(--oc-bg-hover); }
.obj-row.on { background: var(--oc-bg-selected, var(--oc-bg-hover)); box-shadow: inset 0 0 0 1px var(--oc-accent); }
.obj-row.hidden .thumb, .obj-row.hidden .ellipsis { opacity: 0.5; }
.thumb { width: 30px; height: 30px; flex: none; display: grid; place-items: center; border-radius: 4px; background: var(--oc-bg-base); }
.obj-tools { display: flex; opacity: 0; }
.obj-row:hover .obj-tools, .obj-row.on .obj-tools, .obj-row:focus-within .obj-tools { opacity: 1; }
.positions { position: relative; display: flex; flex-wrap: wrap; gap: 2px; }
/* Square, like the add button beside them. */
.positions .pos { width: var(--oc-size-md); padding: 0; }
/* With several picked, the one shown is ringed. */
.positions .pos.lead { box-shadow: inset 0 0 0 1px var(--oc-accent); }
.positions .pos { touch-action: none; }
.positions .pos.dragging { position: relative; z-index: 1; cursor: grabbing; box-shadow: inset 0 0 0 1px var(--oc-accent), var(--oc-shadow-md); }
.field { display: flex; flex-direction: column; gap: var(--oc-space-2xs); }
.data-facts { display: flex; flex-direction: column; gap: var(--oc-space-xs); }
.fact-row { display: flex; justify-content: space-between; gap: var(--oc-space-sm); }
/* How full the ring set by hand is, drawn like a slider's rail. */
.meter { height: 4px; border-radius: var(--oc-radius-pill); background: var(--oc-bg-input); overflow: hidden; }
.meter > i { display: block; height: 100%; background: var(--oc-accent); }
.location-row { display: flex; align-items: center; gap: var(--oc-space-sm); min-width: 0; }
.location-row > :not(.grow) { flex: none; }
.field-error { color: var(--oc-fg-danger); }
.text-input { width: 100%; min-width: 0; height: var(--oc-size-md); padding: 0 var(--oc-space-sm); border: 0; border-radius: var(--oc-radius-control); background: var(--oc-bg-input); color: var(--oc-fg-default); }
.num-grid { display: grid; grid-template-columns: repeat(3, 1fr); gap: var(--oc-space-xs); }
.num-field { display: flex; align-items: center; gap: var(--oc-space-2xs); min-width: 0; }
.num-input { width: 100%; min-width: 0; height: var(--oc-size-md); padding: 0 var(--oc-space-xs); border: 0; border-radius: var(--oc-radius-control); background: var(--oc-bg-input); appearance: textfield; -moz-appearance: textfield; }
.num-input::-webkit-inner-spin-button, .num-input::-webkit-outer-spin-button { appearance: none; -webkit-appearance: none; margin: 0; }
.var-row { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) auto; align-items: center; gap: var(--oc-space-2xs); }
.var-name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--oc-fg-muted); }
.action-link.end { align-self: flex-end; }
.mat-grid { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: var(--oc-space-2xs); }
.mat-input { width: 100%; min-width: 0; height: var(--oc-size-sm); padding: 0 var(--oc-space-2xs); border: 0; border-radius: 4px; background: var(--oc-bg-input); color: var(--oc-fg-default); font-size: var(--oc-text-xs); text-align: center; }
.mat-input[readonly] { background: var(--oc-bg-base); color: var(--oc-fg-muted); text-overflow: ellipsis; }
.stage { position: relative; flex: 1; min-width: 0; min-height: 0; overflow: hidden; }
.stage-bar { position: absolute; z-index: 1; top: var(--oc-space-md); left: var(--oc-space-lg); right: var(--oc-space-md); display: flex; align-items: center; gap: var(--oc-space-sm); pointer-events: none; }
.stage-bar > :not(.grow) { pointer-events: auto; }
.mode-seg { width: 148px; }
.toolbar { display: flex; align-items: center; gap: 2px; padding: 2px; border-radius: var(--oc-radius-control); background: var(--oc-bg-glass); box-shadow: var(--oc-glass-edge); backdrop-filter: blur(18px); }
.sep { width: 1px; height: 16px; margin: 0 var(--oc-space-2xs); background: var(--oc-border-muted); }
.stage-body { position: absolute; inset: 0; display: grid; place-items: center; }
/* Edit and preview cross-fade, the one arriving settling in from a touch larger. */
.stage-enter-active, .stage-leave-active { transition: opacity 280ms var(--oc-ease), transform 280ms var(--oc-ease); }
.stage-enter-from { opacity: 0; transform: scale(1.02); }
.stage-leave-to { opacity: 0; transform: scale(0.98); }
.bar-enter-active, .bar-leave-active { transition: opacity 120ms var(--oc-ease), transform 120ms var(--oc-ease); }
.bar-enter-from, .bar-leave-to { opacity: 0; transform: translateY(-2px); }
@media (prefers-reduced-motion: reduce) { .stage-enter-active, .stage-leave-active, .bar-enter-active, .bar-leave-active { transition: none; } }
.drop-scrim { position: absolute; inset: 0; display: grid; place-items: center; background: var(--oc-bg-glass); pointer-events: none; }
.hint { position: absolute; padding: var(--oc-space-2xs) var(--oc-space-md); border-radius: var(--oc-radius-pill); background: var(--oc-bg-glass); box-shadow: var(--oc-glass-edge); backdrop-filter: blur(18px); pointer-events: none; }
.float { position: absolute; right: var(--oc-space-md); bottom: var(--oc-space-sm); pointer-events: none; }
.float.left { right: auto; left: var(--oc-space-lg); }
.gestures { display: flex; gap: var(--oc-space-md); }
/* Beside the axes in the corner. */
.float.left.edit-gestures { left: 96px; flex-wrap: wrap; max-width: calc(100% - 96px - 260px); }
.gesture { display: inline-flex; align-items: center; gap: var(--oc-space-2xs); }
.legend { display: flex; align-items: flex-start; gap: var(--oc-space-sm); }
.legend-name { line-height: 8px; }
.zone-name-enter-active, .zone-name-leave-active { transition: opacity 300ms var(--oc-ease), transform 300ms var(--oc-ease); }
.zone-name-enter-from { opacity: 0; transform: translateY(3px); }
.zone-name-leave-to { opacity: 0; transform: translateY(-3px); }
@media (prefers-reduced-motion: reduce) { .zone-name-enter-active, .zone-name-leave-active { transition: none; } }
.scale { display: grid; grid-template-columns: repeat(3, 44px) 52px 64px; row-gap: var(--oc-space-2xs); text-align: center; }
.scale.one-col { grid-template-columns: 64px; }
.ramp, .unusable, .cropped { height: 8px; }
/* As the zones are drawn (usability.ts): good, fair and poor, the accent and then its hue turned by
   half of ZONE_HUE_TURN_DEG and all of it, each fading into the next where they meet. */
.ramp { grid-column: span 3; border-radius: var(--oc-radius-pill) 0 0 var(--oc-radius-pill); background: linear-gradient(in oklch 90deg, oklch(from var(--oc-accent) l c h / 0.85) 0% 25%, oklch(from var(--oc-accent) l c calc(h + 40) / 0.6) 42% 58%, oklch(from var(--oc-accent) l c calc(h + 80) / 0.35) 75% 100%), var(--oc-3d-disc-face); }
.unusable { border-radius: 0 var(--oc-radius-pill) var(--oc-radius-pill) 0; background: repeating-linear-gradient(45deg, var(--oc-zone-hatch) 0 1px, var(--oc-zone-ground) 1px 4px); }
/* The crop's outline on the disc. */
.cropped { box-sizing: border-box; margin: 0 var(--oc-space-sm); border: 1.5px solid color-mix(in srgb, var(--oc-accent) 90%, transparent); border-radius: 2px; }
.info-tip { flex: none; display: inline-flex; align-items: center; cursor: help; }
.bridge-group { display: flex; flex-direction: column; gap: var(--oc-space-xs); padding-top: var(--oc-space-xs); border-top: 1px solid var(--oc-border-muted); }
.bridge-head { display: flex; align-items: center; gap: var(--oc-space-xs); }
.bridge-state { flex: none; }
.bridge-state.ok { color: var(--oc-fg-good, var(--oc-accent)); }
.bridge-actions { display: flex; flex-wrap: wrap; gap: var(--oc-space-xs); }
</style>
