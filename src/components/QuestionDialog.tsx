import { useLayoutEffect, useRef, useState } from 'react'
import { Check, MessageCircleQuestion } from 'lucide-react'
import type { AgentEvent, QuestionAnswer } from '../lib/types'
import { notify, useChat } from '../stores/chatStore'

// Native modal dialog keeps focus inside while open. Escape is intentionally
// ignored: the user either cancels the question with the button or answers it.
export function QuestionDialog({ sessionId, event }: { sessionId: string; event: AgentEvent }) {
  const questions = event.questions ?? []
  const requestId = event.requestId ?? ''
  const dialog = useRef<HTMLDialogElement>(null)
  const [step, setStep] = useState(0)
  const [selected, setSelected] = useState<string[][]>(() => questions.map(() => []))
  const [custom, setCustom] = useState<string[]>(() => questions.map(() => ''))
  const [busy, setBusy] = useState(false)
  const question = questions[step]
  const multiple = !!question?.multiple
  const current = selected[step] ?? []
  const currentCustom = custom[step] ?? ''
  const isLast = step === questions.length - 1
  const headingId = `question-heading-${requestId}`
  const bodyId = `question-body-${requestId}`

  useLayoutEffect(() => {
    const el = dialog.current
    if (el && !el.open) el.showModal()
    return () => {
      if (el?.open) el.close()
    }
  }, [])

  useLayoutEffect(() => {
    dialog.current?.querySelector<HTMLButtonElement>('.question-option')?.focus()
  }, [step])

  if (!question) return null

  const setAnswer = (index: number, next: string[], nextCustom: string) => {
    setSelected((all) => all.map((value, i) => (i === index ? next : value)))
    setCustom((all) => all.map((value, i) => (i === index ? nextCustom : value)))
  }

  const choose = (label: string) => {
    if (multiple) {
      setAnswer(
        step,
        current.includes(label) ? current.filter((item) => item !== label) : [...current, label],
        currentCustom,
      )
    } else {
      setAnswer(step, [label], '')
    }
  }

  const typeCustom = (text: string) => {
    // In single-choice mode a typed answer replaces the selected option.
    setAnswer(step, multiple ? current : [], text)
  }

  const answers = (): QuestionAnswer[] =>
    questions.map((item, index) => {
      const typed = (custom[index] ?? '').trim()
      const picked = selected[index] ?? []
      const list = multiple ? (typed ? [...picked, typed] : picked) : typed ? [typed] : picked
      return { question: item.question, answers: list }
    })

  async function finish(value: QuestionAnswer[] | null) {
    if (busy) return
    setBusy(true)
    try {
      await useChat.getState().answerQuestion(sessionId, requestId, value)
    } catch (e) {
      notify(e)
      setBusy(false)
    }
  }

  const moveFocus = (from: number, delta: number) => {
    const buttons = Array.from(
      dialog.current?.querySelectorAll<HTMLButtonElement>('.question-option') ?? [],
    )
    if (!buttons.length) return
    const next = (from + delta + buttons.length) % buttons.length
    buttons[next]?.focus()
  }

  return (
    <dialog
      ref={dialog}
      className="question-dialog"
      aria-labelledby={headingId}
      aria-describedby={bodyId}
      onCancel={(e) => {
        e.preventDefault()
        e.stopPropagation()
      }}
    >
      <header className="question-head">
        <MessageCircleQuestion aria-hidden />
        <span className="question-header">{question.header}</span>
        <span className="question-step">
          Вопрос {step + 1} из {questions.length}
        </span>
      </header>
      <div className="question-scroll">
        <h3 id={headingId}>{question.question}</h3>
        <p id={bodyId} className="question-hint">
          {multiple ? 'Можно выбрать несколько вариантов' : 'Выберите один вариант'}
        </p>
        <div className="question-options" role="group" aria-labelledby={headingId}>
          {question.options.map((option, index) => {
            const on = current.includes(option.label)
            return (
              <button
                key={option.label}
                type="button"
                className={'question-option' + (on ? ' selected' : '')}
                aria-pressed={on}
                disabled={busy}
                onClick={() => choose(option.label)}
                onKeyDown={(e) => {
                  if (e.key === 'ArrowDown' || e.key === 'ArrowRight') {
                    e.preventDefault()
                    moveFocus(index, 1)
                  } else if (e.key === 'ArrowUp' || e.key === 'ArrowLeft') {
                    e.preventDefault()
                    moveFocus(index, -1)
                  } else if (e.key === 'Home') {
                    e.preventDefault()
                    moveFocus(0, 0)
                  } else if (e.key === 'End') {
                    e.preventDefault()
                    moveFocus(question.options.length - 1, 0)
                  }
                }}
              >
                <span className={'question-check' + (multiple ? ' multiple' : '')}>
                  {on && <Check aria-hidden />}
                </span>
                <span className="question-option-copy">
                  <span className="question-option-label">{option.label}</span>
                  {option.description && (
                    <span className="question-option-desc">{option.description}</span>
                  )}
                </span>
              </button>
            )
          })}
        </div>
        <label className="question-custom">
          <span>Свой ответ</span>
          <textarea
            rows={2}
            value={currentCustom}
            disabled={busy}
            placeholder="Введите свой вариант…"
            onChange={(e) => typeCustom(e.target.value)}
          />
        </label>
      </div>
      <footer className="question-actions">
        <button type="button" disabled={busy} onClick={() => void finish(null)}>
          Отмена
        </button>
        <span className="question-nav">
          {step > 0 && (
            <button type="button" disabled={busy} onClick={() => setStep(step - 1)}>
              Назад
            </button>
          )}
          {isLast ? (
            <button
              type="button"
              className="primary"
              disabled={busy}
              onClick={() => void finish(answers())}
            >
              Ответить
            </button>
          ) : (
            <button
              type="button"
              className="primary"
              disabled={busy}
              onClick={() => setStep(step + 1)}
            >
              Далее
            </button>
          )}
        </span>
      </footer>
    </dialog>
  )
}
