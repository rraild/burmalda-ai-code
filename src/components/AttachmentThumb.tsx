import { useEffect, useState } from 'react'
import { ImageIcon, LoaderCircle } from 'lucide-react'
import { cachedUrl, loadAttachmentUrl } from '../lib/attachments'
import { openLightbox } from './Lightbox'
import type { Attachment } from '../lib/types'

export function AttachmentThumb({
  att,
  variant = 'message',
}: {
  att: Attachment
  variant?: 'chip' | 'message' | 'queued-image'
}) {
  const [src, setSrc] = useState(() => cachedUrl(att.id))
  const [failed, setFailed] = useState(false)
  useEffect(() => {
    let alive = true
    setFailed(false)
    const hit = cachedUrl(att.id)
    if (hit) {
      setSrc(hit)
      return
    }
    setSrc(undefined)
    loadAttachmentUrl(att.id).then(
      (url) => alive && setSrc(url),
      () => alive && setFailed(true),
    )
    return () => {
      alive = false
    }
  }, [att.id])
  return (
    <button
      type="button"
      className={'att-thumb ' + variant}
      onClick={() => openLightbox(att)}
      aria-label={`Открыть изображение ${att.name}`}
      title={`${att.name} · ${att.width}×${att.height}`}
    >
      {src ? (
        <img src={src} alt={att.name} draggable={false} />
      ) : failed ? (
        <ImageIcon aria-hidden />
      ) : (
        <LoaderCircle className="animate-spin" aria-hidden />
      )}
    </button>
  )
}
