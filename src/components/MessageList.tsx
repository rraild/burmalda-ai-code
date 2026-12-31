import { useLayoutEffect, useRef, type ReactNode } from 'react'
import { blank, useChat } from '../stores/chatStore'
import { MessageItem } from './MessageItem'
export function MessageList({ id, children }: { id: string; children: ReactNode }) {
  const { messages, run, pending } = useChat((s) => s.chats[id] ?? blank)
  const area = useRef<HTMLElement>(null),
    follow = useRef(true)
  useLayoutEffect(() => {
    follow.current = true
    const el = area.current!
    const observer = new ResizeObserver(() => {
      if (follow.current) el.scrollTop = el.scrollHeight
    })
    observer.observe(el)
    return () => observer.disconnect()
  }, [id])
  useLayoutEffect(() => {
    if (follow.current) area.current!.scrollTop = area.current!.scrollHeight
  }, [messages])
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
        </div>
      ) : (
        children
      )}
    </section>
  )
}
