import { parsePanelLogs, parseRecords } from 'foundation-ui/diagnostics'

/**
 * The host log and the panel's own entries as one record list. source.id keeps
 * them apart for the viewer filter; the order is host first, then panel.
 */
export function createDiagnosticsRecords() {
  let text, entries, host, panel, records
  return (hostText, panelEntries) => {
    if (records && text === hostText && entries === panelEntries) return records
    if (!host || text !== hostText) host = parseRecords(hostText)
    if (!panel || entries !== panelEntries) panel = parsePanelLogs(panelEntries)
    text = hostText
    entries = panelEntries
    records = [...host, ...panel]
    return records
  }
}
