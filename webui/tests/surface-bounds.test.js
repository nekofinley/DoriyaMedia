import { describe, expect, it } from 'vitest'
import {
  physicalSurfaceBounds,
  serializeSurfaceBounds,
} from '../src/platform/surface.js'

const viewport = { width: 1920, height: 1080 }
const rect = { left: 100, top: 50, right: 900, bottom: 500 }

describe('physicalSurfaceBounds', () => {
  it('converts CSS edges at common Windows DPI scales', () => {
    expect(physicalSurfaceBounds(rect, viewport, 1)).toEqual({
      x: 100,
      y: 50,
      width: 800,
      height: 450,
    })
    expect(physicalSurfaceBounds(rect, viewport, 1.25)).toEqual({
      x: 125,
      y: 63,
      width: 1000,
      height: 562,
    })
    expect(physicalSurfaceBounds(rect, viewport, 1.5)).toEqual({
      x: 150,
      y: 75,
      width: 1200,
      height: 675,
    })
    expect(physicalSurfaceBounds(rect, viewport, 2)).toEqual({
      x: 200,
      y: 100,
      width: 1600,
      height: 900,
    })
  })

  it('clips in CSS space before scaling', () => {
    expect(physicalSurfaceBounds(
      { left: -100, top: -50, right: 900, bottom: 500 },
      viewport,
      1.5,
    )).toEqual({ x: 0, y: 0, width: 1350, height: 750 })
    expect(physicalSurfaceBounds(
      { left: 1800, top: 1000, right: 2200, bottom: 1200 },
      viewport,
      2,
    )).toEqual({ x: 3600, y: 2000, width: 240, height: 160 })
  })

  it('clips against a CSS-pixel viewport even when the ratio is 2', () => {
    expect(physicalSurfaceBounds(
      { left: 960, top: 540, right: 2400, bottom: 1600 },
      { width: 1280, height: 720 },
      2,
    )).toEqual({ x: 1920, y: 1080, width: 640, height: 360 })
  })

  it('independently rounds final edges so width and height are exact', () => {
    for (const ratio of [1, 1.25, 1.5, 2]) {
      const bounds = physicalSurfaceBounds(
        { left: 10.4, top: 20.6, right: 110.5, bottom: 120.7 },
        viewport,
        ratio,
      )
      expect(bounds.width).toBe(
        Math.round(110.5 * ratio) - Math.round(10.4 * ratio),
      )
      expect(bounds.height).toBe(
        Math.round(120.7 * ratio) - Math.round(20.6 * ratio),
      )
    }
  })

  it('collapses fully off-screen or malformed rectangles', () => {
    expect(physicalSurfaceBounds(
      { left: 2000, top: 50, right: 2200, bottom: 500 },
      viewport,
      1.5,
    )).toEqual({ x: 0, y: 0, width: 0, height: 0 })
    expect(physicalSurfaceBounds(rect, { width: 0, height: 0 }, 1.5)).toEqual({
      x: 0,
      y: 0,
      width: 0,
      height: 0,
    })
  })
})

describe('serializeSurfaceBounds', () => {
  it('is stable and includes every physical edge value', () => {
    expect(serializeSurfaceBounds({ x: 1, y: 2, width: 3, height: 4 }))
      .toBe('1:2:3:4')
  })
})
