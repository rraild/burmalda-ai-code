import { call } from './ipc'
import type { Attachment } from './types'

export const MAX_ATTACHMENTS = 8
export const MAX_SOURCE_BYTES = 20 * 1024 * 1024
export const IMAGE_TYPES = ['image/png', 'image/jpeg', 'image/webp', 'image/gif']

const resolved = new Map<string, string>()
const inflight = new Map<string, Promise<string>>()
let cachedChars = 0

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return ''
  if (bytes < 1024) return `${bytes} Б`
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} КБ`
  return `${(bytes / (1024 * 1024)).toFixed(1).replace('.', ',')} МБ`
}

export function mediaLabel(type: string): string {
  return (
    { 'image/png': 'PNG', 'image/jpeg': 'JPEG', 'image/webp': 'WebP', 'image/gif': 'GIF' }[type] ??
    type.replace('image/', '').toUpperCase()
  )
}

// One cache for every place an attachment is shown: composer previews, chat
// messages, the queue and the lightbox. Failed loads are evicted so a retry works.
export function cachedUrl(id: string): string | undefined {
  return resolved.get(id)
}

export function loadAttachmentUrl(id: string): Promise<string> {
  const hit = resolved.get(id)
  if (hit) return Promise.resolve(hit)
  const running = inflight.get(id)
  if (running) return running
  const request = call<string>('attachment_data', { id }).then(
    (url) => {
      if (inflight.get(id) !== request) return url
      resolved.set(id, url)
      cachedChars += url.length
      for (const key of resolved.keys()) {
        if (cachedChars <= 32 * 1024 * 1024) break
        forgetAttachment(key)
      }
      inflight.delete(id)
      return url
    },
    (error) => {
      if (inflight.get(id) === request) inflight.delete(id)
      throw error
    },
  )
  inflight.set(id, request)
  return request
}

export function forgetAttachment(id: string) {
  cachedChars -= resolved.get(id)?.length ?? 0
  resolved.delete(id)
  inflight.delete(id)
}

export function isImageFile(file: { type: string; name: string }): boolean {
  if (IMAGE_TYPES.includes(file.type)) return true
  if (file.type && !file.type.startsWith('image/')) return false
  return /\.(png|jpe?g|webp|gif)$/i.test(file.name)
}

export function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => resolve(String(reader.result ?? ''))
    reader.onerror = () => reject(new Error('Не удалось прочитать файл'))
    reader.readAsDataURL(file)
  })
}

export function partImageAttachment(part: {
  attachmentId: string
  name: string
  mediaType: string
  width: number
  height: number
  size: number
}): Attachment {
  return {
    id: part.attachmentId,
    name: part.name,
    mediaType: part.mediaType,
    width: part.width,
    height: part.height,
    size: part.size,
  }
}
