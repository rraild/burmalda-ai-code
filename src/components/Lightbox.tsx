import { useEffect, useRef, useState } from 'react'
import { create } from 'zustand'
import { ImageIcon, LoaderCircle, X } from 'lucide-react'
import { cachedUrl, formatBytes, loadAttachmentUrl, mediaLabel } from '../lib/attachments'

export interface LightboxItem {
  // Stored attachments are loaded on demand by id; tool images may carry a data URL.
  id?: string
  dataUrl?: string
  name: string
  mediaType?: string
  width?: number
  height?: number
  size?: number
}

interface LightboxState {
  item: LightboxItem | null
  open: (item: LightboxItem) => void
  close: () => void
}
export const useLightbox = create<LightboxState>((set) => ({
  item: null,
  open: (item) => set({ item }),
  close: () => set({ item: null }),
}))
export const openLightbox = (item: LightboxItem) => useLightbox.getState().open(item)

export function Lightbox() {
  const item = useLightbox((s) => s.item)
  const close = useLightbox((s) => s.close)
  const dialog = useRef<HTMLDialogElement>(null)
  const opener = useRef<Element | null>(null)
  const [src, setSrc] = useState<string>()
  const [failed, setFailed] = useState(false)

  useEffect(() => {
    const el = dialog.current
    if (!el) return
    if (item && !el.open) {
      opener.current = document.activeElement
      el.showModal()
      el.querySelector<HTMLButtonElement>('.lightbox-close')?.focus()
    } else if (!item && el.open) {
      el.close()
      // Chromium restores focus on close(); keep an explicit fallback for the
      // case where the opener was removed from the DOM while viewing.
      const back = opener.current
      if (back instanceof HTMLElement && back.isConnected) back.focus()
      opener.current = null
    }
  }, [item])

  useEffect(() => {
    setFailed(false)
    if (!item) return setSrc(undefined)
    if (item.dataUrl) return setSrc(item.dataUrl)
    const cached = cachedUrl(item.id ?? '')
    if (cached) return setSrc(cached)
    setSrc(undefined)
    let alive = true
    loadAttachmentUrl(item.id ?? '')
      .then((url) => alive && setSrc(url))
      .catch(() => alive && setFailed(true))
    return () => {
      alive = false
    }
  }, [item])

  const meta = item
    ? [
        item.width && item.height ? `${item.width}×${item.height}` : '',
        item.mediaType ? mediaLabel(item.mediaType) : '',
        item.size ? formatBytes(item.size) : '',
      ]
        .filter(Boolean)
        .join(' · ')
    : ''

  return (
    <dialog
      ref={dialog}
      className="lightbox"
      aria-label={item ? `Просмотр изображения: ${item.name}` : 'Просмотр изображения'}
      onClose={() => {
        if (useLightbox.getState().item) close()
      }}
      onClick={(e) => {
        if (e.target === e.currentTarget) close()
      }}
    >
      {item && (
        <figure className="lightbox-panel">
          <figcaption className="lightbox-head">
            <div className="lightbox-meta">
              <strong title={item.name}>{item.name}</strong>
              {meta && <span>{meta}</span>}
            </div>
            <button
              type="button"
              className="lightbox-close"
              onClick={close}
              aria-label="Закрыть просмотр"
              title="Закрыть (Esc)"
            >
              <X aria-hidden />
            </button>
          </figcaption>
          <div className="lightbox-stage" onClick={(e) => e.target === e.currentTarget && close()}>
            {src ? (
              <img src={src} alt={item.name} draggable={false} />
            ) : failed ? (
              <p className="lightbox-error" role="status">
                <ImageIcon aria-hidden /> Не удалось открыть изображение
              </p>
            ) : (
              <p className="lightbox-loading" role="status">
                <LoaderCircle className="animate-spin" aria-hidden /> Загрузка изображения…
              </p>
            )}
          </div>
        </figure>
      )}
    </dialog>
  )
}
