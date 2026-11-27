/**
 * Legacy Web-only startup data. The Tauri bridge intentionally maps only v1
 * commands, so asking the WebView for these routes would fail before first paint.
 */
export function loadSiteForPlatform(platformClient, loadSite) {
  if (platformClient.capabilities?.siteContent !== true) return Promise.resolve(null)
  return loadSite()
}

export function loadSystemInfoForPlatform(platformClient, loadSystemInfo) {
  if (platformClient.capabilities?.systemInfo !== true) return Promise.resolve(null)
  return loadSystemInfo()
}
