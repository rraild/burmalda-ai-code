import type { Model } from '../lib/types'
import { useSettings } from '../stores/settingsStore'
import { GlassLens } from './liquid-glass/glass-lens'
import { GlassSelect, type GlassSelectOption } from './liquid-glass/glass-select'

export const modelName = (id: string) =>
  id.replace(/^gpt-/, 'GPT-').replace(/-([a-z])/g, (_, l: string) => ' ' + l.toUpperCase())

export function ModelPicker({
  model,
  models,
  select,
  disabled,
}: {
  model: string
  models: Model[]
  select: (id: string) => void
  disabled?: boolean
}) {
  const current = models.find((m) => m.id === model)
  const options: GlassSelectOption[] = models.map((m) => ({ value: m.id, label: m.name }))
  if (!current) options.unshift({ value: model, label: modelName(model) })
  return (
    <GlassSelect
      label="Модель"
      className="model-select"
      value={model}
      placeholder={current?.name ?? modelName(model)}
      options={options}
      search={models.length > 6 ? 'Поиск модели' : undefined}
      empty="Модели не найдены"
      disabled={disabled}
      onValueChange={(next) => {
        if (next) select(next)
      }}
    />
  )
}

const levels: Record<string, string> = {
  none: 'Без рассуждений',
  minimal: 'Минимальная',
  low: 'Низкая',
  medium: 'Средняя',
  high: 'Высокая',
  xhigh: 'Очень высокая',
  max: 'Максимальная',
  ultra: 'Ультра',
  persistent: 'Предельная',
}
const short: Record<string, string> = {
  none: 'Без',
  minimal: 'Миним.',
  low: 'Низкая',
  medium: 'Средняя',
  high: 'Высокая',
  xhigh: 'Оч. высокая',
  max: 'Максимум',
  ultra: 'Ультра',
  persistent: 'Предел',
}
const fallbackNames = ['Низкая', 'Средняя', 'Высокая', 'Оч. высокая', 'Максимум']

export function EffortPicker({
  model,
  value,
  select,
  disabled,
}: {
  model: string
  value: string
  select: (s: string) => void
  disabled?: boolean
}) {
  const item = useSettings((s) => s.models.find((m) => m.id === model))
  const supported = item?.levels.length ? item.levels : ['low', 'medium', 'high', 'xhigh']
  const rank = (s: string) => Object.keys(levels).indexOf(s)
  const closest = (choice: string) =>
    supported.reduce((a, b) =>
      Math.abs(rank(b) - rank(choice)) < Math.abs(rank(a) - rank(choice)) ? b : a,
    )
  const max = supported[supported.length - 1]
  const infinite = value === 'infinity'
  const level = infinite ? max : closest(value)
  const steps: (string | undefined)[] = Array.from({ length: 5 }, (_, i) => supported[i])
  // Keep a saved higher level visible even when the catalog changes.
  if (!infinite && !steps.includes(level)) steps[4] = level
  steps.push('infinity')
  const index = steps.indexOf(infinite ? 'infinity' : level)
  return (
    <div
      className="effort"
      role="radiogroup"
      aria-label="Мощность рассуждений"
      data-glass-host=""
      onKeyDown={(e) => {
        const buttons = Array.from(
          e.currentTarget.querySelectorAll<HTMLButtonElement>('button:enabled'),
        )
        const at = buttons.indexOf(document.activeElement as HTMLButtonElement)
        const next = (
          {
            ArrowRight: at + 1,
            ArrowDown: at + 1,
            ArrowLeft: at - 1,
            ArrowUp: at - 1,
            Home: 0,
            End: buttons.length - 1,
          } as Record<string, number>
        )[e.key]
        if (next === undefined || !buttons.length) return
        e.preventDefault()
        const target = buttons[(next + buttons.length) % buttons.length]
        target.focus()
        target.click()
      }}
    >
      <GlassLens value={index >= 0 ? index : null} disabled={disabled} surface="liquid" />
      {steps.map((step, i) => {
        const caption = !step
          ? 'Не поддерживается'
          : step === 'infinity'
            ? `Максимум модели · ${levels[max] ?? max}`
            : `${levels[step] ?? step} · ${step}`
        const label = !step
          ? fallbackNames[i]
          : step === 'infinity'
            ? '∞'
            : (short[step] ?? step)
        return (
          <button
            type="button"
            key={i}
            role="radio"
            aria-checked={index === i}
            aria-label={caption}
            title={caption}
            tabIndex={index === i ? 0 : -1}
            disabled={disabled || !step}
            className="effort-pill"
            onClick={() => step && select(step)}
          >
            {index === i && (
              <span
                aria-hidden
                data-glass-highlight
                className="effort-highlight absolute inset-0 rounded-full"
              />
            )}
            <span className="relative z-20">{label}</span>
          </button>
        )
      })}
    </div>
  )
}
