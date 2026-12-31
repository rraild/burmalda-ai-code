import { Box, Check, ChevronDown } from 'lucide-react'
import { useId } from 'react'
import type { Model } from '../lib/types'
import { Popover } from './Popover'
import { useSettings } from '../stores/settingsStore'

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
  return (
    <Popover
      label={'Модель: ' + (current?.name ?? modelName(model))}
      disabled={disabled}
      className="model"
      trigger={
        <>
          <Box />
          <span className="truncate">{current?.name ?? modelName(model)}</span>
          <ChevronDown />
        </>
      }
    >
      {(close) =>
        models.map((m) => (
          <button
            role="option"
            key={m.id}
            title={m.id}
            aria-selected={m.id === model}
            onClick={() => {
              select(m.id)
              close()
            }}
          >
            <span className="truncate">{m.name}</span>
            {m.id === model && <Check className="ml-auto" />}
          </button>
        ))
      }
    </Popover>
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
  const group = useId()
  const supported = item?.levels.length ? item.levels : ['low', 'medium', 'high', 'xhigh']
  const rank = (s: string) => Object.keys(levels).indexOf(s)
  const closest = (choice: string) =>
    supported.reduce((a, b) =>
      Math.abs(rank(b) - rank(choice)) < Math.abs(rank(a) - rank(choice)) ? b : a,
    )
  const max = supported[supported.length - 1]
  const infinite = value === 'infinity'
  const level = infinite ? max : closest(value)
  const steps = Array.from({ length: 5 }, (_, i) => supported[i])
  // Keep a saved higher level visible even when the catalog changes.
  if (!infinite && !steps.includes(level)) steps[4] = level
  steps.push('infinity')
  const index = steps.indexOf(infinite ? 'infinity' : level)
  return (
    <div
      className="effort"
      role="radiogroup"
      aria-label="Мощность рассуждений"
      onKeyDown={(e) => {
        if (e.key !== 'Home' && e.key !== 'End') return
        e.preventDefault()
        const inputs = e.currentTarget.querySelectorAll<HTMLInputElement>('input:enabled')
        const next = inputs[e.key === 'Home' ? 0 : inputs.length - 1]
        next?.focus()
        next?.click()
      }}
    >
      <span
        className="lens"
        aria-hidden="true"
        style={{ transform: `translateX(${index * 100}%)` }}
      />
      {steps.map((step, i) => {
        const caption = !step
          ? 'Не поддерживается'
          : step === 'infinity'
            ? `Максимум модели · ${max}`
            : `${levels[step]} · ${step}`
        return (
          <label key={i} title={caption}>
            <input
              type="radio"
              name={group}
              aria-label={caption}
              checked={index === i}
              disabled={disabled || !step}
              onChange={() => select(step)}
            />
            <span>{i === 5 ? '∞' : i + 1}</span>
          </label>
        )
      })}
    </div>
  )
}
