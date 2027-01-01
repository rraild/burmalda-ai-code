import { Popover, PopoverContent, PopoverTitle, PopoverTrigger } from '@ui-sdk/react/popover'
import { ChevronDown } from 'lucide-react'
import type { Model } from '../lib/types'
import { useSettings } from '../stores/settingsStore'
import { GlassButton } from './liquid-glass/glass-button'
import { GlassCard } from './liquid-glass/glass-card'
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
      dragSelect
      label="Модель"
      className="model-select"
      value={model}
      placeholder={current?.name ?? modelName(model)}
      options={options}
      search="Поиск модели"
      tempo="quick"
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

// Match Model::effort in llm/catalog.rs. Keep infinity as a preference across models.
function effortChoice(model: Model | undefined, value: string) {
  const supported = model?.levels.length ? model.levels : ['low', 'medium', 'high', 'xhigh']
  const rank = (s: string) => Object.keys(levels).indexOf(s)
  const distance = (s: string) => Math.abs(rank(s) - rank(value))
  const max = supported[supported.length - 1]
  const level = value === 'infinity' ? max : supported.reduce((a, b) => distance(b) < distance(a) ? b : a)
  const choice = value === 'infinity' ? value : level
  return { supported, max, level, choice }
}

export function ModelMenu({
  model,
  models,
  effort,
  select,
  open,
  onOpenChange,
}: {
  model: string
  models: Model[]
  effort: string
  select: (model: string, effort: string) => void
  open?: boolean
  onOpenChange?: (open: boolean) => void
}) {
  const current = models.find((m) => m.id === model)
  const name = current?.name ?? modelName(model)
  const { level, choice } = effortChoice(current, effort)
  const caption = choice === 'infinity' ? `∞ · ${levels[level]}` : levels[level]
  const label = `Модель: ${name}. Мощность: ${caption}`
  return (
    <Popover open={open} onOpenChange={onOpenChange}>
      <GlassButton asChild pull={false} tempo="quick" className="model-trigger">
        <PopoverTrigger aria-label={label} title={label}>
          <span className="model-name">{name}</span>
          <span className="model-effort">· {choice === 'infinity' ? '∞' : short[level]}</span>
          <ChevronDown aria-hidden />
        </PopoverTrigger>
      </GlassButton>
      <PopoverContent
        className="model-menu"
        side="top"
        align="start"
        sideOffset={10}
        initialFocus="[data-current]"
      >
        <GlassCard className="model-panel rounded-[22px]" surface="frosted" tintAmount="tinted">
          <PopoverTitle aria-live="polite">
            <span className="sr-only">Мощность: </span>{caption}
          </PopoverTitle>
          <ModelPicker
            model={model}
            models={models}
            select={(id) => select(id, effortChoice(models.find((m) => m.id === id), choice).choice)}
          />
          <EffortPicker model={model} value={effort} select={(v) => select(model, v)} dots />
        </GlassCard>
      </PopoverContent>
    </Popover>
  )
}

export function EffortPicker({
  model,
  value,
  select,
  disabled,
  dots,
}: {
  model: string
  value: string
  select: (s: string) => void
  disabled?: boolean
  dots?: boolean
}) {
  const item = useSettings((s) => s.models.find((m) => m.id === model))
  const { supported, max, choice } = effortChoice(item, value)
  const steps: (string | undefined)[] = Array.from({ length: 5 }, (_, i) => supported[i])
  // Keep a saved higher level visible even when the catalog changes.
  steps.push('infinity')
  if (!steps.includes(choice)) steps[4] = choice
  const index = steps.indexOf(choice)
  return (
    <div
      className={dots ? 'effort-dots' : 'effort'}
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
            data-current={index === i ? '' : undefined}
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
            {dots && step !== 'infinity' ? (
              <span aria-hidden className="effort-dot relative z-20" />
            ) : (
              <span className="relative z-20">{label}</span>
            )}
          </button>
        )
      })}
    </div>
  )
}
