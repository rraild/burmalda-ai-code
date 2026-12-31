import { useLayoutEffect, useRef } from 'react'
import { LoaderCircle, X } from 'lucide-react'
import { cancelVoice, useVoice } from '../stores/voiceStore'

export function VoicePreview() {
  const { state, partial, file, total, bytes = 0, language } = useVoice()
  const ref = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    if (ref.current) ref.current.scrollTop = ref.current.scrollHeight
  }, [partial])
  if (state === 'idle') return null
  const progress = total
    ? `${Math.round((bytes / total) * 100)}%`
    : `${(bytes / 1048576).toFixed(1)} МБ`
  return (
    <div className="voice">
      <div className="flex gap-2 items-center" role="status">
        {state === 'recording' ? (
          <>
            <span className="recording animate-pulse" />
            Идёт запись {language?.toUpperCase()}
          </>
        ) : (
          <>
            <LoaderCircle className="animate-spin" />
            {state === 'processing'
              ? 'Распознаю речь…'
              : state === 'downloading'
                ? `Загрузка ${file} · ${progress}`
                : 'Подготовка диктовки…'}
          </>
        )}
        <button title="Отменить диктовку (Esc)" className="ml-auto" onClick={cancelVoice}>
          <X />
          Esc
        </button>
      </div>
      {partial && (
        <div ref={ref} className="partial">
          {partial}
        </div>
      )}
    </div>
  )
}
