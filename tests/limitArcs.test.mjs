import test from 'node:test'
import assert from 'node:assert/strict'
import { BOTTOM_ARC, TOP_ARC } from '../src/lib/limitArcs.ts'

function arc(path) {
  const [m, x, y, a, rx, ry, rotation, large, sweep, endX, endY] = path.split(' ')
  assert.deepEqual([m, a, rx, ry, rotation, large], ['M', 'A', '15', '15', '0', '0'])
  return { x: +x, y: +y, endX: +endX, endY: +endY, sweep: +sweep }
}

test('the weekly path runs from the left through the bottom, the session through the top', () => {
  const top = arc(TOP_ARC)
  const bottom = arc(BOTTOM_ARC)
  assert.equal(top.sweep, 1)
  assert.equal(bottom.sweep, 0)
  assert.ok(top.y < 20 && bottom.y > 20)
  for (const half of [top, bottom]) {
    assert.ok(half.x < 20 && half.endX > 20)
    assert.equal(half.x + half.endX, 40)
    assert.equal(half.y, half.endY)
    assert.ok(Math.abs(Math.hypot(half.x - 20, half.y - 20) - 15) < 0.01)
  }
})

test('the full strokes leave equal gaps after both round caps', () => {
  const top = arc(TOP_ARC)
  const bottom = arc(BOTTOM_ARC)
  const left = bottom.y - top.y - 3.5
  const right = bottom.endY - top.endY - 3.5
  assert.equal(left, right)
  assert.ok(left >= 3 && left <= 4)
})
