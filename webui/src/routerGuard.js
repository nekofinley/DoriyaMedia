/**
 * Build the navigation gate with injected auth and capabilities so the
 * fail-closed Web-only rules stay unit-testable without a browser.
 */
export function createAccessGuard({
  loadMe,
  capabilities,
  onUnsupported = () => {},
  onForbidden = () => {},
}) {
  function permitted(required) {
    const requiredCapabilities = Array.isArray(required) ? required : [required]
    if (requiredCapabilities.length === 0) return true
    // OR capability: an entry such as ['webPlayer', 'nativePlayer'] means the
    // route is available when either player engine is available.
    return requiredCapabilities.some((capability) => capabilities?.[capability] === true)
  }

  return async function accessGuard(to) {
    const requiredCapability = to.meta?.requiredCapability
    if (requiredCapability) {
      const candidates = Array.isArray(requiredCapability)
        ? requiredCapability
        : [requiredCapability]
      if (candidates.length > 0 && !permitted(candidates)) {
        // Report the capability that the active client actually lacks. An OR
        // route can be unsupported for different reasons on different clients.
        const unsupported = candidates.find(
          (capability) => capabilities?.[capability] !== true,
        ) || candidates[0]
        onUnsupported(to, unsupported)
        return { path: '/' }
      }
    }

    if (to.meta?.public) return true

    const user = await loadMe()
    if (!user) return { path: '/login', query: { redirect: to.fullPath } }
    if (to.meta?.admin && user.role !== 'admin') {
      onForbidden(to)
      return { path: '/' }
    }
    return true
  }
}
