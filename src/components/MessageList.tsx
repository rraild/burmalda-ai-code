import { useLayoutEffect, useRef, type ReactNode } from 'react'
import { blank, useChat } from '../stores/chatStore'
import { MessageItem } from './MessageItem'
import { EmptyState } from './EmptyState'
import { UndoBar } from './UndoBar'
export function MessageList({ id, children }: { id: string; children: ReactNode }) {
  const { messages, run, pending, undo } = useChat((s) => s.chats[id] ?? blank)
  // The undo bar appears after its state loads, which can be after the initial
  // scroll to the latest message, so it counts as new content for auto-follow.
  const undoKey = undo?.runId ? `${undo.runId}:${undo.files.length}` : ''
  const area = useRef<HTMLElement>(null),
    composer = useRef<HTMLDivElement>(null),
    follow = useRef(true)
  useLayoutEffect(() => {
    follow.current = true
    const el = area.current!
    // The sticky footer shares the scrollbar with the history. Reserve its
    // current height for keyboard navigation and follow changes to the plan.
    const footer = composer.current!
    const observer = new ResizeObserver(() => {
      el.style.scrollPaddingBottom = `${footer.offsetHeight}px`
      if (follow.current) el.scrollTop = el.scrollHeight
    })
    observer.observe(el)
    observer.observe(footer)
    return () => observer.disconnect()
  }, [id])
  useLayoutEffect(() => {
    if (follow.current) area.current!.scrollTop = area.current!.scrollHeight
  }, [messages, undoKey])
  return (
    <section
      className="messages"
      ref={area}
      onLoadCapture={({ currentTarget: el }) => {
        if (follow.current) el.scrollTop = el.scrollHeight
      }}
      onScroll={({ currentTarget: a }) => {
        follow.current = a.scrollHeight - a.scrollTop - a.clientHeight < 65
      }}
    >
      <div className="message-history">
        {messages.length ? (
          <div className="column" aria-busy={!!run || !!pending}>
            {messages.map((message) => (
              <MessageItem key={message.id} message={message} />
            ))}
            {(run || pending) && (
              <div role="status" className="progress">
                Работаю…
              </div>
            )}
            <UndoBar id={id} />
          </div>
        ) : (
          <EmptyState />
        )}
      </div>
      <div className="composer-wrap" ref={composer}>
        {children}
      </div>
    </section>
  )
}
