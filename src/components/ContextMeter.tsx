import { LoaderCircle } from 'lucide-react'
import type { Model } from '../lib/types'
import { useChat } from '../stores/chatStore'

// Fallback when the catalog does not advertise a window (matches the backend).
export const DEFAULT_CONTEXT_WINDOW = 128_000
const number = new Intl.NumberFormat('ru-RU')
const ring = 2 * Math.PI * 8

// Non-interactive glass pill in the composer actions: ring + percent, turns
// into a spinner while the old context is being summarized.
export function ContextMeter({
  id,
  model,
  models,
}: {
  id: string
  model: string
  models: Model[]
}) {
  const context = useChat((s) => s.chats[id]?.context)
  if (!context || (context.tokens <= 0 && !context.compacting)) return null
  const limit =
    context.limit > 0
      ? context.limit
      : (models.find((m) => m.id === model)?.contextWindow ?? DEFAULT_CONTEXT_WINDOW)
  const raw = limit > 0 ? (context.tokens / limit) * 100 : 0
  const percent = Math.max(0, Math.min(100, Math.round(raw)))
  const level = percent >= 95 ? 'high' : percent >= 80 ? 'warn' : 'ok'
  const compacting = !!context.compacting
  const tokens = `${number.format(context.tokens)} из ${number.format(limit)} токенов`
  const detail = compacting ? 'Сжимаю контекст…' : `Заполнение контекста: ${percent}% · ${tokens}`
  const title = context.error
    ? `${detail}\nНе удалось сжать контекст: ${context.error}`
    : detail
  return (
    <div
      className={`context-meter ${level}${compacting ? ' compacting' : ''}`}
      role="progressbar"
      aria-label="Заполнение контекста"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={percent}
      aria-valuetext={compacting ? detail : `${percent}% · ${tokens}`}
      title={title}
      data-compacted={context.compacted ? '' : undefined}
    >
      {compacting ? (
        <LoaderCircle className="context-spin animate-spin" aria-hidden />
      ) : (
        <svg className="context-ring" viewBox="0 0 20 20" width="20" height="20" aria-hidden>
          <circle className="context-track" cx="10" cy="10" r="8" />
          <circle
            className="context-arc"
            cx="10"
            cy="10"
            r="8"
            strokeDasharray={ring}
            strokeDashoffset={ring * (1 - percent / 100)}
          />
        </svg>
      )}
      {compacting ? (
        <span className="context-compacting">
          <span className="context-long">Сжимаю контекст…</span>
          <span className="context-short">Сжатие…</span>
        </span>
      ) : (
        <span className="context-percent">{percent}%</span>
      )}
    </div>
  )
}
