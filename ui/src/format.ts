import type { OpenAlarm, Value } from './api.ts'

export const count = (n: number) => n.toLocaleString('en-US')

/** 1000 → "1 s", 250 → "0.25 s", 60000 → "1 min". */
export function speed(ms: number): string {
  if (ms >= 3_600_000 && ms % 3_600_000 === 0) return `${ms / 3_600_000} h`
  if (ms >= 60_000 && ms % 60_000 === 0) return `${ms / 60_000} min`
  return `${+(ms / 1000).toFixed(3)} s`
}

export function bytes(n: number): string {
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  let i = 0
  while (n >= 1000 && i < units.length - 1) {
    n /= 1000
    i++
  }
  return `${+n.toFixed(n < 10 && i > 0 ? 1 : 0)} ${units[i]}`
}

/** How long ago, in the largest whole unit. */
export function ago(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000))
  if (s < 60) return `${s} s`
  if (s < 3600) return `${Math.floor(s / 60)} min`
  if (s < 86_400) return `${Math.floor(s / 3600)} h`
  return `${Math.floor(s / 86_400)} d`
}

export const clock = (ts: number | null | undefined) =>
  ts == null
    ? ''
    : `${new Date(ts).toLocaleTimeString('en-GB')}.${String(new Date(ts).getMilliseconds()).padStart(3, '0')}`

export function show(v: Value | undefined): string {
  if (v === null || v === undefined) return ''
  if (typeof v === 'number') return Number.isInteger(v) ? String(v) : String(+v.toPrecision(7))
  return String(v)
}

/** "site=kolkata, area=boiler" → tags, or what is wrong with it. */
export function parseTags(text: string): { tags: Record<string, string>; problem?: string } {
  const tags: Record<string, string> = {}
  for (const part of text.split(/[,\n]/)) {
    const p = part.trim()
    if (!p) continue
    const i = p.indexOf('=')
    const [k, v] = [p.slice(0, i).trim(), p.slice(i + 1).trim()]
    if (i < 1 || !k || !v) return { tags, problem: `Write tags as name=value, for example area=boiler. “${p}” is not.` }
    tags[k] = v
  }
  return { tags }
}

export const tagText = (t: Record<string, string>) =>
  Object.entries(t)
    .map(([k, v]) => `${k}=${v}`)
    .join(', ')

/** { active: true, acknowledged: false } → "Active, not acknowledged" */
export function alarmState(s: OpenAlarm['state']): string {
  const out: string[] = []
  if (s.enabled === false) out.push('disabled')
  if (s.active != null) out.push(s.active ? 'active' : 'cleared')
  if (s.acknowledged != null) out.push(s.acknowledged ? 'acknowledged' : 'not acknowledged')
  if (s.shelved) out.push('shelved')
  if (s.suppressed) out.push('suppressed')
  if (s.out_of_service) out.push('out of service')
  const t = out.join(', ')
  return t.charAt(0).toUpperCase() + t.slice(1)
}
