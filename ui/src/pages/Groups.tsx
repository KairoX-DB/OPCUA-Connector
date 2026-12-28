import { IconPlus, IconTrash } from '@tabler/icons-react'
import { useMutation } from '@tanstack/react-query'
import { useState } from 'react'
import type { Group } from '../api.ts'
import { api } from '../api.ts'
import { Help } from '../components/Help.tsx'
import Select from '../components/Select.tsx'
import { PageHeader, Problem } from '../components/ui.tsx'
import { useIsAdmin, useRefresh, useSettings } from '../hooks.ts'

export default function Groups() {
  const settings = useSettings()
  return (
    <>
      <Problem error={settings.error} />
      {/* A new list from the connector starts the form again. */}
      {settings.data && <Form key={JSON.stringify(settings.data.groups)} saved={settings.data.groups} />}
    </>
  )
}

/** Numbers are kept as typed until they are saved. */
interface Draft extends Omit<Group, 'speed_ms' | 'deadband' | 'repeat_s'> {
  speed: string
  deadband: string
  repeat: string
}
const draft = (g: Group): Draft => ({ ...g, speed: String(g.speed_ms / 1000), deadband: String(g.deadband), repeat: String(g.repeat_s / 60) })

function number(g: Draft, what: string, text: string): number {
  const n = Number(text.replace(',', '.'))
  if (!text.trim() || !Number.isFinite(n)) throw new Error(`${g.name || 'New group'}: ${what} must be a number.`)
  return n
}

function Form({ saved }: { saved: Group[] }) {
  const admin = useIsAdmin()
  const refresh = useRefresh()
  const [list, setList] = useState(() => saved.map(draft))
  const dirty = JSON.stringify(list) !== JSON.stringify(saved.map(draft))
  const set = (i: number, p: Partial<Draft>) => setList(list.map((g, j) => (j === i ? { ...g, ...p } : g)))
  const save = useMutation({
    mutationFn: () =>
      api.saveGroups(
        list.map((g) => ({
          id: g.id,
          name: g.name.trim(),
          mode: g.mode,
          speed_ms: Math.round(number(g, 'the speed', g.speed) * 1000),
          deadband: number(g, 'the smallest change', g.deadband),
          repeat_s: Math.round(number(g, 'the longest time', g.repeat) * 60),
        })),
      ),
    onSuccess: refresh,
  })
  const add = () => setList([...list, { id: `g${Date.now().toString(36)}`, name: '', mode: 'on_change', speed: '5', deadband: '0', repeat: '10' }])
  return (
    <>
      <PageHeader title="Speed groups" help="groups" sub="Every recorded variable is in one group.">
        {admin && (
          <>
            <button type="button" className="btn btn-outline-secondary" onClick={add}>
              <IconPlus size={17} /> Add group
            </button>
            <button type="button" className="btn btn-primary" disabled={!dirty || save.isPending} onClick={() => save.mutate()}>
              {save.isPending ? 'Saving…' : 'Save'}
            </button>
          </>
        )}
      </PageHeader>
      <Problem error={save.error} />
      <section className="kx-panel kx-glass">
        <div className="kx-table-wrap">
          <table className="table op-table m-0">
            <thead>
              <tr>
                <th>Name</th>
                <th>Check every (seconds)</th>
                <th>
                  <span className="kx-help-label mb-0">
                    Store <Help topic="mode" />
                  </span>
                </th>
                <th>
                  <span className="kx-help-label mb-0">
                    Ignore changes below <Help topic="deadband" />
                  </span>
                </th>
                <th>
                  <span className="kx-help-label mb-0">
                    Store unchanged after (minutes) <Help topic="repeat" />
                  </span>
                </th>
                {admin && <th style={{ width: 60 }} />}
              </tr>
            </thead>
            <tbody>
              {list.map((g, i) => (
                <tr key={g.id}>
                  <td>
                    <input className="form-control" aria-label="Name" placeholder="Fast" disabled={!admin} value={g.name} onChange={(e) => set(i, { name: e.target.value })} />
                  </td>
                  <td>
                    <input className="form-control" aria-label="Check every, seconds" inputMode="decimal" disabled={!admin} value={g.speed} onChange={(e) => set(i, { speed: e.target.value })} />
                  </td>
                  <td>
                    <Select aria-label="When to store" disabled={!admin} value={g.mode} onChange={(e) => set(i, { mode: e.target.value as Group['mode'] })}>
                      <option value="on_change">On change</option>
                      <option value="every_check">Every check</option>
                    </Select>
                  </td>
                  <td>
                    <input className="form-control" aria-label="Ignore changes below" inputMode="decimal" disabled={!admin || g.mode === 'every_check'} value={g.deadband} onChange={(e) => set(i, { deadband: e.target.value })} />
                  </td>
                  <td>
                    <input className="form-control" aria-label="Store unchanged after, minutes" inputMode="decimal" disabled={!admin || g.mode === 'every_check'} value={g.repeat} onChange={(e) => set(i, { repeat: e.target.value })} />
                  </td>
                  {admin && (
                    <td>
                      <button type="button" className="kx-icon-btn plain" aria-label={`Remove ${g.name}`} disabled={list.length === 1} onClick={() => setList(list.filter((_, j) => j !== i))}>
                        <IconTrash size={17} />
                      </button>
                    </td>
                  )}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>
    </>
  )
}
