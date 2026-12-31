import { useId, useLayoutEffect, useRef, useState, type ReactNode } from 'react'

type Props = {
  label: string
  trigger: ReactNode
  className: string
  list?: boolean
  disabled?: boolean
  children: (close: () => void) => ReactNode
}

// Native top layer keeps the panel above scrolling containers and modal settings.
export function Popover({ label, trigger, className, children, list, disabled }: Props) {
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
      el.style.left = `${Math.max(12, Math.min(innerWidth - el.offsetWidth - 12, r.left))}px`
      el.style.top = `${above ? r.top - el.offsetHeight - 8 : r.bottom + 8}px`
      el.style.transformOrigin = above ? 'bottom left' : 'top left'
    }
    place()
    const first =
      el.querySelector<HTMLElement>(
        '[aria-selected=true], [aria-checked=true], input[type=range]',
      ) ?? el.querySelector('button')
    first?.focus({ preventScroll: true })
    first?.scrollIntoView({ block: 'nearest' })
    const scroll = (e: Event) => {
      if (!(e.target instanceof Node && el.contains(e.target))) el.hidePopover()
    }
    window.addEventListener('resize', place)
    window.addEventListener('scroll', scroll, true)
    return () => {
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
        title={label}
        disabled={disabled}
        aria-expanded={open}
        aria-haspopup={list ? 'listbox' : 'dialog'}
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
        role={list ? 'listbox' : 'dialog'}
        aria-label={label}
        onToggle={(e) => setOpen(e.newState === 'open')}
        onKeyDown={(e) => {
          if (e.key === 'Escape') {
            e.preventDefault()
            e.stopPropagation()
            close()
            return
          }
          if (!list) return
          const options = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('button'))
          const i = options.indexOf(document.activeElement as HTMLButtonElement)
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
