import { Box, ChevronDown } from 'lucide-react'
export const modelName = (id: string) =>
  id.replace(/^gpt-/, 'GPT-').replace(/-([a-z])/g, (_, l: string) => ' ' + l.toUpperCase())
export function ModelPicker({
  model,
  models,
  select,
}: {
  model: string
  models: string[]
  select: (v: string) => void
}) {
  return (
    <label className="model">
      <Box />
      {modelName(model)}
      <ChevronDown />
      <select aria-label="Модель" value={model} onChange={(e) => select(e.target.value)}>
        {models.map((m) => (
          <option key={m} value={m}>
            {modelName(m)}
          </option>
        ))}
      </select>
    </label>
  )
}
