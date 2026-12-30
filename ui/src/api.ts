// The connector's own API.

export class ApiError extends Error {
  status: number
  constructor(status: number, message: string) {
    super(message)
    this.status = status
  }
}

async function call<T>(method: string, path: string, body?: unknown): Promise<T> {
  let r: Response
  try {
    r = await fetch(`/api${path}`, {
      method,
      // Without this header the connector refuses any change.
      headers: { 'x-kairox': '1', ...(body === undefined ? {} : { 'content-type': 'application/json' }) },
      body: body === undefined ? undefined : JSON.stringify(body),
    })
  } catch {
    throw new ApiError(0, 'The connector does not answer. Check that it is running and that you can reach its server.')
  }
  const text = await r.text()
  let json: unknown
  try {
    json = text ? JSON.parse(text) : {}
  } catch {
    json = { error: text }
  }
  if (!r.ok) throw new ApiError(r.status, (json as { error?: string }).error || `The connector answered ${r.status}.`)
  return json as T
}

export type Tags = Record<string, string>
export type Value = number | string | boolean | null
export type Role = 'admin' | 'viewer'

export interface Session {
  setup: boolean
  role: Role | null
  name: string | null
  viewer: boolean
}
export interface Cert {
  fingerprint: string
  thumbprint: string
  subject: string
  not_before: string | null
  not_after: string | null
  key_bits: number | null
  warnings: string[]
}
export interface Status {
  version: string
  now_ms: number
  started_ms: number
  kairox: {
    url: string | null
    state: { ok: boolean; problem: string | null; last_ok_ms: number | null }
    sent: number
    waiting: number
    lost: number
    last_refusal: string | null
    disk_bytes: number
  }
  alarms: Omit<Status['kairox'], 'url'>
  connections: ConnStatus[]
}
export interface AlarmStatus {
  /** `waiting`: no connection to the server. */
  state: 'off' | 'waiting' | 'listening' | 'problem'
  problem: string | null
  /** The server can't list its current alarms. */
  no_refresh: boolean
  open: number
}
export interface OpenAlarm {
  alarm: string
  branch: string | null
  name: string
  source: string
  type: string
  severity: number
  message: string
  state: Partial<Record<'active' | 'acknowledged' | 'confirmed' | 'suppressed' | 'out_of_service' | 'enabled' | 'shelved' | 'open', boolean | null>>
  /** Microseconds since 1970. */
  active_since: number | null
  time: number
}
export interface ConnStatus {
  id: string
  name: string
  url: string
  enabled: boolean
  status: {
    state: 'off' | 'connecting' | 'connected' | 'needs_trust' | 'problem'
    problem: string | null
    cert: Cert | null
    since_ms: number
    real_speed_ms: Record<string, number>
  } | null
  recording: number
  problems: number
  variables: number
  received: number
  clock_skew_ms: number
  pending: number
  alarms: AlarmStatus | null
  alarms_received: number
}
export type Login =
  | { kind: 'anonymous' }
  | { kind: 'user'; username: string; password: string }
  | { kind: 'certificate'; cert_pem: string; key_pem: string }
export interface Folder {
  node: string
  path: string[]
  endings: string[]
  group: string
  auto_add: boolean
  tags: Tags
}
export interface Connection {
  id: string
  name: string
  url: string
  policy: string
  mode: string
  login: Login
  trusted: string | null
  enabled: boolean
  pattern: string
  tags: Tags
  folders: Folder[]
  alarms: { record: 'off' | 'alarms' | 'all'; min_severity: number }
}
export interface Group {
  id: string
  name: string
  speed_ms: number
  mode: 'on_change' | 'every_check'
  deadband: number
  repeat_s: number
}
export interface Settings {
  name: string
  prefix: string
  groups: Group[]
  connections: Connection[]
  viewer: boolean
  /** The settings from before an import can be downloaded. */
  was_imported: boolean
  kairox: { url: string; has_key: boolean; ca_pem: string | null } | null
}
/** A KairoX server that answered the search. */
export interface FoundKairox {
  url: string
  name: string
  cluster: string | null
  version: string
}
/** How a request for access to KairoX stands. */
export type Asked =
  | { state: 'waiting'; url: string; code: string; expires_ms: number; web_ui: boolean }
  | { state: 'certificate'; url: string; fingerprint: string; pem: string }
  | { state: 'connected'; url: string }
  | { state: 'failed'; url: string; problem: string }
export interface Endpoint {
  policy: string
  mode: string
  level: number
  supported: boolean
  outdated: boolean
  logins: ('anonymous' | 'user' | 'certificate')[]
  plain_password: boolean
}
export interface Discovered {
  url: string
  server: string
  endpoints: Endpoint[]
  cert: Cert | null
}
export interface Child {
  node: string
  name: string
  display: string
  variable: boolean
}
export interface Live {
  node: string
  value: Value
  type: string
  quality: 'good' | 'uncertain' | 'bad'
  problem: string | null
  source_ts: number | null
  server_ts: number | null
}
export interface Row {
  node: string
  path: string[]
  metric: string
  group: string
  enabled: boolean
  own_tags: Tags
  tags: Tags
  last: { value: Value; quality: string | null; ts: number | null; problem: string | null } | null
}
/** What importing a settings file does. */
export interface Restored {
  exported_ms: number
  name: [string, string]
  prefix: [string, string]
  groups_changed: boolean
  servers: { name: string; url: string; change: 'new' | 'changed' | 'same' | 'removed'; variables: number; added: number; changed: number; removed: number }[]
  /** What to type again, because the file has no secrets. */
  needs: string[]
}
/** What is recorded already. */
export interface RecordedNodes {
  nodes: string[]
  /** How many in each folder, by its path joined with `PATH_SEP`. */
  folders: Record<string, number>
}
export const PATH_SEP = '\u001f'
export interface Named {
  node: string
  path: string[]
  metric: string
}
export interface ScanState {
  done: boolean
  found: number
  unsupported?: number
  truncated?: boolean
  matching?: number
  new?: number
  endings?: [string, number][]
  names?: Named[]
}
export interface Filter {
  nodes?: string[]
  search?: string
  group?: string
  problems?: boolean
}
export interface Edit {
  group?: string
  enabled?: boolean
  set_tags?: Tags
  remove_tags?: string[]
  metric?: string
  rename?: boolean
}
export interface Import {
  added: number
  changed: number
  unchanged: number
  problem_count: number
  problems: string[]
  examples: [Row, Row][]
}

const q = (o: Record<string, string | number | boolean | undefined>) => {
  const p = new URLSearchParams()
  for (const [k, v] of Object.entries(o)) if (v !== undefined && v !== '' && v !== false) p.set(k, String(v))
  return p.toString()
}
const c = (id: string) => `/connections/${encodeURIComponent(id)}`

export const api = {
  session: () => call<Session>('GET', '/session'),
  signIn: (role: Role, password: string) => call('POST', '/session', { role, password }),
  signOut: () => call('DELETE', '/session'),
  setup: (b: { code: string; password: string; name: string; prefix: string }) => call('POST', '/setup', b),
  status: () => call<Status>('GET', '/status'),
  settings: () => call<Settings>('GET', '/settings'),
  saveSettings: (name: string, prefix: string) => call('PUT', '/settings', { name, prefix }),
  savePassword: (role: Role, current: string, next: string) => call('PUT', '/passwords', { role, current, new: next }),
  saveKairox: (b: { url: string; key: string; ca_pem: string | null }) => call('PUT', '/kairox', b),
  findKairox: () => call<FoundKairox[]>('GET', '/kairox/find'),
  askKairox: (url: string, ca_pem: string | null) => call<Asked>('POST', '/kairox/ask', { url, ca_pem }),
  askedKairox: () => call<Asked | null>('GET', '/kairox/ask'),
  stopAsking: () => call('DELETE', '/kairox/ask'),
  saveGroups: (g: Group[]) => call('PUT', '/groups', g),
  ownCertificate: () => call<Cert | null>('GET', '/own-certificate?info'),
  find: (url: string) => call<{ name: string; url: string }[]>('POST', '/find', { url }),
  discover: (url: string) => call<Discovered>('POST', '/discover', { url }),
  saveConnection: (b: Partial<Connection>) => call<{ id: string }>('POST', '/connections', b),
  removeConnection: (id: string) => call('DELETE', c(id)),
  trust: (id: string, fingerprint: string) => call('POST', `${c(id)}/trust`, { fingerprint }),
  setEnabled: (id: string, enabled: boolean) => call('POST', `${c(id)}/enabled`, { enabled }),
  browse: (id: string, node?: string) => call<Child[]>('GET', `${c(id)}/browse?${q({ node })}`),
  read: (id: string, nodes: string[]) => call<Live[]>('POST', `${c(id)}/read`, { nodes }),
  scan: (id: string, node: string, path: string[]) => call<{ job: string }>('POST', `${c(id)}/scan`, { node, path }),
  scanState: (job: string, endings: string) => call<ScanState>('GET', `/scans/${job}?${q({ endings })}`),
  recordScan: (job: string, b: { endings: string; group: string; tags: Tags; watch: boolean | null }) =>
    call<{ added: number }>('POST', `/scans/${job}/record`, b),
  record: (id: string, b: { items: { node: string; path: string[] }[]; group: string; tags: Tags }) =>
    call<{ added: number }>('POST', `${c(id)}/record`, b),
  variables: (id: string, f: Filter, offset: number, limit: number) =>
    call<{ total: number; matching: number; rows: Row[] }>(
      'GET',
      `${c(id)}/variables?${q({ search: f.search, group: f.group, problems: f.problems, offset, limit })}`,
    ),
  variable: (id: string, node: string) => call<{ rows: Row[] }>('GET', `${c(id)}/variables?${q({ node })}`).then((r) => r.rows[0] ?? null),
  alarms: (id: string) => call<{ total: number; alarms: OpenAlarm[] }>('GET', `${c(id)}/alarms`),
  recorded: (id: string) => call<RecordedNodes>('GET', `${c(id)}/recorded`),
  allRecorded: (id: string, node: string) => call<{ all: boolean | null }>('GET', `${c(id)}/all-recorded?${q({ node })}`),
  edit: (id: string, filter: Filter, change: Edit) =>
    call<{ changed: number }>('POST', `${c(id)}/edit`, { filter, change }),
  remove: (id: string, filter: Filter) => call<{ removed: number }>('POST', `${c(id)}/remove`, { filter }),
  removeFolder: (id: string, node: string) => call('POST', `${c(id)}/folders/remove`, { node }),
  pending: (id: string) => call<{ total: number; rows: Named[] }>('GET', `${c(id)}/pending`),
  answerPending: (id: string, nodes: string[] | null, record: boolean) =>
    call<{ done: number }>('POST', `${c(id)}/pending`, { nodes, record }),
  importSettings: (file: string, apply: boolean) => call<Restored>('POST', '/backup', { file, apply }),
  importCsv: (id: string, csv: string, apply: boolean) =>
    call<Import>('POST', `${c(id)}/import`, { csv, apply }),
}
