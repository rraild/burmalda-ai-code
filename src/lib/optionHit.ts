type Box = Pick<DOMRect, 'top' | 'bottom' | 'left' | 'right'>

export function containsPoint({ top, bottom, left, right }: Box, x: number, y: number) {
  return x >= left && x < right && y >= top && y < bottom
}

// Use actual row bounds: access descriptions wrap, and search hides options.
export function optionIndex(boxes: Box[], x: number, y: number) {
  return boxes.findIndex((box) => containsPoint(box, x, y))
}

export function scrollSpeed(box: Box, x: number, y: number) {
  if (!containsPoint(box, x, y)) return 0
  const edge = Math.min(32, (box.bottom - box.top) / 3)
  const offset = Math.max(0, edge - (box.bottom - y)) - Math.max(0, edge - (y - box.top))
  return 600 * offset / edge
}
