import { useId, useLayoutEffect, useRef, useState, type ReactNode } from 'react'

type Props = {
  label: string
  trigger: ReactNode
  className: string
  title?: string
  menu?: boolean
  disabled?: boolean
  children: (close: () => void) => ReactNode
}

// Native top layer keeps the panel above scrolling containers and modal settings.
export function Popover({ label, title, trigger, className, children, menu, disabled }: Props) {
  const id = useId()
  const button = useRef<HTMLButtonElement>(null)
  const panel = useRef<HTMLDivElement>(null)
  const [open, setOpen] = useState(false)
  function close() {
    panel.current?.hidePopover()
    button.current?.focus({ preventScroll: true })
  }
  useLayoutEffect(() => {
    if (!open) return
    const el = panel.current!
    const anchor = button.current!
    const place = () => {
      const r = anchor.getBoundingClientRect()
      const above = r.top > innerHeight - r.bottom
      const space = (above ? r.top : innerHeight - r.bottom) - 20
      el.style.maxHeight = `${Math.max(100, space)}px`
      const left = Math.max(12, Math.min(innerWidth - el.offsetWidth - 12, r.left))
      el.style.left = `${left}px`
      el.style.top = `${above ? r.top - el.offsetHeight - 8 : r.bottom + 8}px`
      el.style.transformOrigin = `${r.left - left + r.width / 2}px ${above ? 'bottom' : 'top'}`
      el.dataset.placed = 'true'
    }
    place()
    const first =
      el.querySelector<HTMLElement>('[aria-selected=true]:enabled, [aria-checked=true]:enabled') ??
      el.querySelector('button:enabled')
    first?.focus({ preventScroll: true })
    first?.scrollIntoView({ block: 'nearest' })
    const scroll = (e: Event) => {
      if (e.target instanceof Node && e.target.contains(anchor)) el.hidePopover()
    }
    window.addEventListener('resize', place)
    window.addEventListener('scroll', scroll, true)
    return () => {
      delete el.dataset.placed
      window.removeEventListener('resize', place)
      window.removeEventListener('scroll', scroll, true)
    }
  }, [open])
  return (
    <>
      <button
        ref={button}
        className={className}
        aria-label={label}
        title={title ?? label}
        disabled={disabled}
        aria-expanded={open}
        aria-controls={id}
        aria-haspopup={menu ? 'menu' : 'listbox'}
        popoverTarget={id}
        onKeyDown={(e) => {
          if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
            e.preventDefault()
            panel.current?.showPopover()
          }
        }}
      >
        {trigger}
      </button>
      <div
        ref={panel}
        id={id}
        popover="auto"
        className={'floating ' + className + '-panel'}
        role={menu ? 'menu' : 'listbox'}
        aria-label={label}
        onToggle={(e) => setOpen(e.newState === 'open')}
        onBlur={(e) => {
          if (
            e.relatedTarget &&
            e.relatedTarget !== button.current &&
            !e.currentTarget.contains(e.relatedTarget)
          )
            e.currentTarget.hidePopover()
        }}
        onKeyDown={(e) => {
          if (e.key === 'Escape') {
            e.preventDefault()
            e.stopPropagation()
            close()
            return
          }
          const options = Array.from(
            e.currentTarget.querySelectorAll<HTMLButtonElement>('button:enabled'),
          )
          const i = options.indexOf(document.activeElement as HTMLButtonElement)
          if (e.key.length === 1 && e.key.trim() && !e.ctrlKey && !e.altKey) {
            const ordered = [...options.slice(i + 1), ...options.slice(0, i + 1)]
            ordered
              .find((o) => o.textContent.trim().toLowerCase().startsWith(e.key.toLowerCase()))
              ?.focus()
          }
          const next = (
            { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: options.length - 1 } as Record<
              string,
              number
            >
          )[e.key]
          if (next !== undefined && options.length) {
            e.preventDefault()
            options[(next + options.length) % options.length].focus()
          }
        }}
      >
        {children(close)}
      </div>
    </>
  )
}
