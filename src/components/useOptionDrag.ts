import { useEffect, useRef, type PointerEvent as ReactPointerEvent, type MouseEvent as ReactMouseEvent } from 'react'
import { containsPoint, optionIndex, scrollSpeed } from '../lib/optionHit'

// Capture on the list, not on the pressed item. The browser targets the
// resulting click at the list, so only the explicit click selects a row.
export function useOptionDrag(selector: string, disabled = false) {
  const pressed = useRef(false)
  const cancel = useRef<(() => void) | null>(null)
  useEffect(() => () => cancel.current?.(), [disabled])

  function start(event: ReactPointerEvent<HTMLElement>) {
    if (event.isPrimary) pressed.current = false
    if (disabled || cancel.current || !event.isPrimary || event.button !== 0 ||
      !['mouse', 'pen'].includes(event.pointerType)) return
    const row = (event.target as Element).closest(selector)
    if (!row || row.matches('[data-disabled], [aria-disabled="true"]')) return

    const list = event.currentTarget
    const { pointerId, pointerType } = event
    event.preventDefault()
    event.stopPropagation()
    list.setPointerCapture(pointerId)
    pressed.current = true
    list.setAttribute('data-option-drag', '')
    let x = event.clientX
    let y = event.clientY
    let active: HTMLElement | undefined
    let frame = 0
    let last = performance.now()
    const listeners = new AbortController()
    const capture = { capture: true, signal: listeners.signal }

    function hit() {
      if (!containsPoint(list.getBoundingClientRect(), x, y)) return
      const rows = Array.from(list.querySelectorAll<HTMLElement>(selector))
      const index = optionIndex(rows.map((el) => el.getBoundingClientRect()), x, y)
      const item = rows[index]
      if (item && !item.matches('[data-disabled], [aria-disabled="true"]')) return item
    }
    function highlight() {
      const next = hit()
      if (next === active) return
      active?.removeAttribute('data-drag-active')
      active = next
      if (!next) return
      next.setAttribute('data-drag-active', '')
      // Let the SDK update focus and aria-activedescendant as on a real hover.
      // The SDK also reveals the full row synchronously. Undo that scroll
      // during dragging so a partially visible row cannot cascade into the next.
      const top = list.scrollTop
      next.dispatchEvent(new PointerEvent('pointermove', {
        bubbles: true, clientX: x, clientY: y, pointerId, pointerType,
      }))
      if (list.scrollTop !== top) list.scrollTop = top
    }
    function scroll(now: number) {
      frame = 0
      const speed = scrollSpeed(list.getBoundingClientRect(), x, y)
      const before = list.scrollTop
      if (!speed) return
      const distance = Math.abs(speed) * Math.min(50, now - last) / 1000
      list.scrollTop += Math.sign(speed) * Math.max(1, distance)
      last = now
      if (before !== list.scrollTop) frame = requestAnimationFrame(scroll)
    }
    function move(e: PointerEvent) {
      if (e.pointerId !== pointerId || e.target !== list) return
      x = e.clientX
      y = e.clientY
      highlight()
      if (!frame && list.scrollHeight > list.clientHeight) {
        last = performance.now()
        frame = requestAnimationFrame(scroll)
      }
    }
    function stop() {
      listeners.abort()
      cancelAnimationFrame(frame)
      active?.removeAttribute('data-drag-active')
      list.removeAttribute('data-option-drag')
      if (list.hasPointerCapture(pointerId)) list.releasePointerCapture(pointerId)
      cancel.current = null
    }
    cancel.current = stop
    list.addEventListener('pointermove', move, capture)
    list.addEventListener('scroll', highlight, { signal: listeners.signal })
    list.addEventListener('lostpointercapture', stop, capture)
    window.addEventListener('pointerup', (e) => {
      if (e.pointerId !== pointerId) return
      x = e.clientX
      y = e.clientY
      const target = hit()
      stop()
      target?.click()
    }, capture)
    window.addEventListener('pointercancel', (e) => {
      if (e.pointerId === pointerId) stop()
    }, capture)
    window.addEventListener('blur', stop, { signal: listeners.signal })
    window.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') stop()
    }, capture)
    highlight()
  }

  // When capture is cancelled early (e.g. window blur), the native follow-up
  // click can land back on the original item. Keep keyboard/AT and .click().
  function suppressClick(event: ReactMouseEvent<HTMLElement>) {
    if (pressed.current && event.detail > 0) {
      event.preventDefault()
      event.stopPropagation()
      pressed.current = false
    }
  }

  return { onPointerDownCapture: start, onClickCapture: suppressClick }
}
