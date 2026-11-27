function finite(value, fallback = 0) {
  const number = Number(value)
  return Number.isFinite(number) ? number : fallback
}

/**
 * Clips a viewport-relative CSS rectangle, then converts its final edges to
 * physical pixels. Converting edges independently avoids rounding drift and
 * keeps width/height consistent with x/y.
 */
export function physicalSurfaceBounds(rect, viewport, pixelRatio) {
  const viewportWidth = Math.max(0, finite(viewport?.width))
  const viewportHeight = Math.max(0, finite(viewport?.height))
  const ratio = finite(pixelRatio, 1)
  if (!(ratio > 0) || !viewportWidth || !viewportHeight) {
    return { x: 0, y: 0, width: 0, height: 0 }
  }

  const left = Math.max(0, Math.min(viewportWidth, finite(rect?.left)))
  const top = Math.max(0, Math.min(viewportHeight, finite(rect?.top)))
  const right = Math.max(left, Math.min(viewportWidth, finite(rect?.right)))
  const bottom = Math.max(top, Math.min(viewportHeight, finite(rect?.bottom)))
  if (right <= left || bottom <= top) {
    return { x: 0, y: 0, width: 0, height: 0 }
  }

  const x = Math.round(left * ratio)
  const y = Math.round(top * ratio)
  const physicalRight = Math.round(right * ratio)
  const physicalBottom = Math.round(bottom * ratio)
  return {
    x,
    y,
    width: Math.max(0, physicalRight - x),
    height: Math.max(0, physicalBottom - y),
  }
}

export function serializeSurfaceBounds(bounds) {
  return `${bounds.x}:${bounds.y}:${bounds.width}:${bounds.height}`
}
