import { Box, Check, ChevronDown, Gauge, RotateCcw } from 'lucide-react'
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
      list
      label="Модель"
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
  const supported = item?.levels ?? ['low', 'medium', 'high', 'xhigh']
  const rank = (s: string) => Object.keys(levels).indexOf(s)
  const closest = (choice: string) =>
    supported.reduce((a, b) =>
      Math.abs(rank(b) - rank(choice)) < Math.abs(rank(a) - rank(choice)) ? b : a,
    )
  const max = supported[supported.length - 1]
  const infinite = value === 'infinity'
  const level = infinite ? max : closest(value)
  const steps = supported.slice(0, 5)
  const index = infinite ? 4 : Math.min(4, supported.indexOf(level))
  const caption = levels[level]
  return (
    <Popover
      className="effort"
      label={'Мощность рассуждений: ' + caption}
      disabled={disabled}
      trigger={
        <>
          <Gauge />
          <span>{infinite ? '∞' : caption}</span>
        </>
      }
    >
      {() => (
        <>
          <div className="flex items-center justify-between gap-2">
            <div>
              <strong>
                {infinite ? '∞ · ' : ''}
                {caption}
              </strong>
              <div className="text-xs text-[var(--muted)]">
                {item?.name ?? modelName(model)} · {level}
              </div>
            </div>
            <button title="Сбросить до средней" onClick={() => select('medium')}>
              <RotateCcw />
              Сбросить
            </button>
          </div>
          <div className="scale">
            <div className="track">
              <div className="fill" style={{ width: index * 25 + '%' }} />
              {[0, 1, 2, 3, 4].map((i) => (
                <i
                  key={i}
                  title={steps[i] ? levels[steps[i]] : 'Не поддерживается'}
                  className={i <= index ? 'lit' : steps[i] ? '' : 'unavailable'}
                />
              ))}
              <b style={{ left: index * 25 + '%' }} />
              <input
                type="range"
                aria-label="Уровень рассуждений"
                aria-valuetext={caption}
                min={0}
                max={steps.length - 1}
                value={Math.min(index, steps.length - 1)}
                style={{ width: `calc(${(steps.length - 1) * 25}% + 16px)` }}
                onPointerDown={() => {
                  if (infinite) select(steps[steps.length - 1])
                }}
                onChange={(e) => select(steps[e.target.valueAsNumber])}
              />
            </div>
            <button
              className="infinite"
              title={'Максимум модели: ' + max}
              aria-pressed={infinite}
              onClick={() => select(infinite ? 'medium' : 'infinity')}
            >
              ∞
            </button>
          </div>
        </>
      )}
    </Popover>
  )
}
