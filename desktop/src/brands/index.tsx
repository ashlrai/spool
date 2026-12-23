import { Bot, Cpu, MessageSquare, Monitor, Search, UserRound } from 'lucide-react'
import { brandKey, brandTones } from './catalog'
import './marks.css'

export { brandKey }
export { identityMark, workerMarks } from './catalog'

export function Brand({ id, size = 22 }: { id: string; size?: number }) {
  const key = brandKey(id)
  const side = Number.isFinite(size) && size > 0 ? size : 22
  if (!key) {
    const Icon = id === 'search' ? Search
      : id.startsWith('@') ? UserRound
      : /^(?:instinct|imessage)\b/i.test(id) ? MessageSquare
      : /^(?:nvidia[ -])?noca\b/i.test(id) ? Monitor
      : /^(?:local|here|mini|studio|peer|loopback|openai-compatible|nvidia)\b/i.test(id) ? Cpu
      : Bot
    return <Icon className="spoolBrand" size={side} style={{width:side,height:side}} aria-hidden="true" focusable="false" />
  }

  return (
    <img
      className="spoolBrand"
      data-brand={key}
      data-tone={brandTones[key]}
      src={`/brands/${key}.svg`}
      width={side}
      height={side}
      alt=""
      aria-hidden="true"
      draggable={false}
    />
  )
}
