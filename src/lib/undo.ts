import type { UndoResult } from './types'

export function filesWord(n: number): string {
  const mod10 = n % 10
  const mod100 = n % 100
  if (mod10 === 1 && mod100 !== 11) return 'файл'
  if (mod10 >= 2 && mod10 <= 4 && (mod100 < 12 || mod100 > 14)) return 'файла'
  return 'файлов'
}

export function undoSummary(result: UndoResult): string {
  const count = result.reverted.length
  const parts: string[] = []
  if (count > 0) parts.push(`Изменения отменены: ${count} ${filesWord(count)}`)
  else if (result.skipped.length > 0) parts.push('Файлы не восстановлены')
  if (result.skipped.length > 0) {
    const skipped = result.skipped.map((item) => `${item.path} (${item.reason})`).join(', ')
    parts.push(`Пропущено: ${skipped}`)
  }
  return parts.join('. ') || 'Файлы не изменены'
}
