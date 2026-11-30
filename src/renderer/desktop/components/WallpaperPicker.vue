<template>
  <MDialog ref="dialog" :model-value="true" :title="t.themeEditor.wallpaper" icon="image" @update:model-value="back">
    <MGroup v-if="!folders.length">
      <MItem v-for="picture in WALLPAPERS" :key="picture.id" action :title="texts[picture.labelKey] || picture.label || picture.id"
        @click="pick(() => loadBundled(picture.url))">
        <template #lead><img class="wallpaper-thumb" :src="picture.url" alt="" /></template>
      </MItem>
    </MGroup>
    <MSection :title="[t.themeEditor.picturesFolder, ...folders].join(' / ')">
      <MGroup>
        <MItem v-if="folders.length" action icon="arrow_back" :title="t.themeEditor.parentFolder" @click="back" />
        <MItem v-for="entry in entries" :key="entry.name" action :icon="entry.isDirectory ? 'folder' : 'image'"
          :title="entry.name" @click="select(entry)" />
      </MGroup>
      <MLoading v-if="busy" />
      <MNotice v-else-if="failed" tone="error">{{ t.themeEditor.pictureReadFailed }}</MNotice>
      <p v-else-if="!entries.length">{{ t.themeEditor.noPictures }}</p>
    </MSection>
    <template #actions><MButton variant="text" @click="emit('close')">{{ t.common.cancel }}</MButton></template>
  </MDialog>
</template>

<script setup>
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { MButton, MDialog, MGroup, MItem, MLoading, MNotice, MSection, WALLPAPERS, appearanceTexts } from 'foundation-ui/vue'
import { BaseDirectory, readDir, readFile } from '@tauri-apps/plugin-fs'
import { useI18n } from '../i18n/index.js'
import { focusFirst, useModalFocusScope } from '../composables/useFocusNav.js'

const emit = defineEmits(['pick', 'close'])
const { t, locale } = useI18n()
const texts = computed(() => appearanceTexts(locale.value))
const dialog = ref(null)
const root = computed(() => dialog.value?.$el)
useModalFocusScope(root, () => true)
const folders = ref([])
const entries = ref([])
const busy = ref(false)
const failed = ref(false)
const options = { baseDir: BaseDirectory.Picture }
let revision = 0
let selecting = false
onBeforeUnmount(() => { revision++ })

watch(folders, async (path, previous) => {
  const id = ++revision
  selecting = false
  busy.value = true
  failed.value = false
  entries.value = []
  try {
    const items = await readDir(path.join('/') || '.', options)
    if (id !== revision) return
    entries.value = items.filter(item => !item.isSymlink && (item.isDirectory || (item.isFile && /\.(png|jpe?g|gif|webp|bmp|avif)$/i.test(item.name))))
      .sort((a, b) => Number(b.isDirectory) - Number(a.isDirectory) || a.name.localeCompare(b.name))
  } catch {
    if (id === revision) failed.value = true
  } finally {
    if (id === revision) {
      busy.value = false
      if (previous) {
        await nextTick()
        if (id === revision) focusFirst(root.value)
      }
    }
  }
}, { immediate: true })

function back() {
  if (folders.value.length) folders.value = folders.value.slice(0, -1)
  else emit('close')
}
function select(entry) {
  if (entry.isDirectory) folders.value = [...folders.value, entry.name]
  else pick(async () => new Blob([await readFile([...folders.value, entry.name].join('/'), options)]))
}
async function loadBundled(url) {
  const response = await fetch(url)
  if (!response.ok) throw new Error('Wallpaper unavailable')
  return response.blob()
}
async function pick(load) {
  if (selecting) return
  selecting = true
  const id = ++revision
  busy.value = true
  failed.value = false
  try {
    const file = await load()
    // Decode before dismissing so a damaged image leaves the picker usable.
    const bitmap = await createImageBitmap(file)
    bitmap.close()
    if (id !== revision) return
    emit('pick', file)
    emit('close')
  } catch {
    if (id === revision) failed.value = true
  } finally {
    if (id === revision) { busy.value = false; selecting = false }
  }
}
</script>

<style scoped>
.wallpaper-thumb { width: 80px; height: 48px; border-radius: 8px; object-fit: cover; }
</style>
