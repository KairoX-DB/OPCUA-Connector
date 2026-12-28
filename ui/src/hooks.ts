import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useCallback, useEffect, useState } from 'react'
import { api } from './api.ts'

export const useSession = () => useQuery({ queryKey: ['session'], queryFn: api.session, refetchInterval: 60_000 })
export const useIsAdmin = () => useSession().data?.role === 'admin'
export const useStatus = () => useQuery({ queryKey: ['status'], queryFn: api.status, refetchInterval: 2000 })
export const useSettings = () => useQuery({ queryKey: ['settings'], queryFn: api.settings })

/** Read everything again after a change. */
export function useRefresh() {
  const client = useQueryClient()
  return useCallback(() => void client.invalidateQueries(), [client])
}

/** State kept in this browser. */
export function useStored<T>(key: string, first: T): [T, (v: T) => void] {
  const read = (): T => {
    try {
      const s = localStorage.getItem(key)
      return s ? (JSON.parse(s) as T) : first
    } catch {
      return first
    }
  }
  const [at, setAt] = useState({ key, value: read() })
  // Another key, such as another server: read that one.
  if (at.key !== key) setAt({ key, value: read() })
  const set = useCallback(
    (value: T) => {
      localStorage.setItem(key, JSON.stringify(value))
      setAt({ key, value })
    },
    [key],
  )
  return [at.value, set]
}

/** The server chosen on the picker, recorded and live pages: they share it. */
export function useServer() {
  const settings = useSettings()
  const [id, setId] = useStored('kairox-opcua-server', '')
  const all = settings.data?.connections ?? []
  const conn = all.find((c) => c.id === id) ?? all[0]
  return { conn, all, setId, loading: settings.isLoading, settings: settings.data }
}

/** `value`, once it stood still for a moment. */
export function useSettled<T>(value: T, ms = 300): T {
  const [v, setV] = useState(value)
  useEffect(() => {
    const t = setTimeout(() => setV(value), ms)
    return () => clearTimeout(t)
  }, [value, ms])
  return v
}

/** One watched variable of the live view. */
export interface Watched {
  node: string
  path: string[]
}
export const useWatched = (id: string) => useStored<Watched[]>(`kairox-opcua-live-${id}`, [])
export const MAX_WATCHED = 200
