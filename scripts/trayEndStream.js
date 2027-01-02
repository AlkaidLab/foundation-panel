// The pinned foundation-ui MTrayRow has no header slot. Add the Panel-only
// action before Vue compiles each of its three status layouts.
export function trayEndStream() {
  return {
    name: 'panel-tray-end-stream',
    enforce: 'pre',
    transform(source, id) {
      if (!id.endsWith('/src/vue/MTrayRow.vue')) return
      const button = `<button v-if="s.canEndStream != null" type="button" class="m-tray__chip panel-end-stream"
        :disabled="s.connection !== 'connected' || !s.canEndStream"
        @click="act('end_stream')">{{ labelOf('end_stream') }}</button>`
      const anchor = '<span v-if="s.ds5" class="m-tray__chip">'
      const headers = source.split(anchor)
      if (headers.length !== 4) throw new Error('Check the three foundation-ui tray headers for End Stream placement')
      return headers.join(button + anchor) + `
<style>
.m-tray .panel-end-stream:disabled { opacity: 0.38; }
.m-tray .panel-end-stream:enabled { cursor: pointer; background: var(--md-sys-color-error-container); color: var(--md-sys-color-on-error-container); }
.m-tray .panel-end-stream:enabled:hover { background: var(--md-sys-color-error); color: var(--md-sys-color-on-error); }
</style>`
    },
  }
}
