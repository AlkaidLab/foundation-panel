// The error text of a manual update check (src-tauri/src/update.rs, PRERELEASE_UNAVAILABLE_ERROR): "prerelease_unavailable: <reason>" means the check found
// nothing newer but could not ask the prerelease side (the metadata prerelease channel was empty and the GitHub fallback failed, e.g. the anonymous rate limit).
// The panel then says that the prerelease information cannot be fetched right now, never "up to date".
const PREFIX = 'prerelease_unavailable'

export const isPrereleaseUnavailable = (error) => {
  const text = typeof error === 'string' ? error : String(error?.message ?? error ?? '')
  return text === PREFIX || text.startsWith(`${PREFIX}:`)
}

/** The sentence for a failed manual check, by the reason the backend named: the prerelease one, the "run as administrator" one, the
 *  unreadable-version one, otherwise the general one. */
export const updateCheckFailureText = (error, texts) => {
  if (isPrereleaseUnavailable(error)) return texts.prereleaseUnavailable
  if (isHostElevationRequired(error)) return texts.currentVersionElevationRequired
  if (isCurrentVersionUnknown(error)) return texts.currentVersionUnknown
  return texts.checkUpdatesFailed
}

/** Whether a check result offers a newer version: a result with is_latest is the answer "up to date" (the sheet of the newest version), not an update. */
export const hasUpdate = (info) => !!info && !info.is_latest

// "current_version_unknown: <reason>": the installed version could not be read, so nothing could be compared (a check never reports an update it cannot confirm).
export const isCurrentVersionUnknown = (error) => /^current_version_unknown(:|$)/.test(typeof error === 'string' ? error : String(error?.message ?? error ?? ''))

// "current_version_unknown: host_elevation_required: <reason>" (src-tauri/src/sunshine.rs, HOST_ELEVATION_REQUIRED_ERROR): Sunshine.exe is
// set to run as administrator, so the unelevated panel could not start it to read the version. The sentence names the setting to turn off.
export const isHostElevationRequired = (error) => /^current_version_unknown: host_elevation_required(:|$)/.test(typeof error === 'string' ? error : String(error?.message ?? error ?? ''))
