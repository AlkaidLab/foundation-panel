import { latestCrashBundle } from 'foundation-ui/telemetry'

// A console session switch also replaces the host process. Leave recovery to
// the connection watcher unless there is something to show in the crash dialog.
export async function reportHostStopWithDiagnostics({ at }, reportHostStop) {
  const bundle = await latestCrashBundle()
  if (bundle?.files.length) reportHostStop({ at })
}
