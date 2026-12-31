// MTrayPopup owns the keyed MTrayMenu. Bind to its exposed navigation before
// Vue compiles the popup so wheel navigation never depends on a synthetic click.
export function trayWheel() {
  return {
    name: 'panel-tray-wheel',
    enforce: 'pre',
    transform(source, id) {
      if (!id.endsWith('/src/vue/MTrayPopup.vue')) return
      const menu = '<MTrayMenu :key="gen"'
      if (!source.includes(menu) || !source.includes('</script>')) {
        throw new Error('Check MTrayPopup wheel binding after the foundation-ui update')
      }
      return source
        .replace('</script>', "import { onTrayWheel } from '@/ctxmenu/trayWheel.js'\nconst wheelMenu = ref(null)\n</script>")
        .replace(menu, menu + ' ref="wheelMenu" @wheel="onTrayWheel($event, wheelMenu)"')
    },
  }
}
