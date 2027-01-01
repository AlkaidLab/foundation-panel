import { computed, ref, watch } from 'vue'

// WebView2 reports the active descendant as the focused UIA element. Keep
// accessibility focus in the field until the user navigates the list.
export function useSearchFocus(search) {
  const navigating = ref(false)
  watch([search.open, search.query], () => { navigating.value = false })

  // MUnifiedSearch only uses rows to bind aria-activedescendant. Results
  // render from the groups, and onKey keeps the original rows and index.
  const view = {
    ...search,
    rows: computed(() => navigating.value ? search.rows.value : []),
    onKey(event) {
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp' || (event.ctrlKey && event.key === 'Home')) {
        navigating.value = true
      }
      return search.onKey(event)
    },
  }
  function onPointerDown(event) {
    if (event.target?.closest?.('.m-usearch__input, .m-usearch__field')) navigating.value = false
  }
  return { view, onPointerDown }
}
