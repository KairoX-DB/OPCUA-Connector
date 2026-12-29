import { IconArrowRight, IconKey, IconLock, IconTag, IconWorld } from '@tabler/icons-react'
import { useMutation } from '@tanstack/react-query'
import { useState, type ReactNode } from 'react'
import { useNavigate } from 'react-router'
import { api, type Role } from '../api.ts'
import Logo from '../components/Logo.tsx'
import { Steps } from '../components/ui.tsx'
import { useRefresh } from '../hooks.ts'

function Screen({ children }: { children: ReactNode }) {
  return (
    <div className="kx-auth">
      <div aria-hidden="true" className="kx-auth-orb a" />
      <div aria-hidden="true" className="kx-auth-orb b" />
      <div aria-hidden="true" className="kx-auth-orb c" />
      <div className="kx-auth-row">
        <div className="kx-auth-hero">
          <div className="d-flex align-items-center gap-3">
            <Logo size={44} />
            <span className="kx-display fw-bold" style={{ fontSize: 26, letterSpacing: '-.5px' }}>
              KairoX
            </span>
          </div>
          <h1 className="kx-auth-h1">
            Your plant,
            <br />
            <span className="kx-gradient-text">on the record.</span>
          </h1>
          <p className="kx-auth-lead">The OPC UA connector reads your PLCs and DCS and stores every reading in KairoX.</p>
        </div>
        {children}
      </div>
    </div>
  )
}

function Input({ id, label, icon, ...rest }: { id: string; label: string; icon: ReactNode } & React.InputHTMLAttributes<HTMLInputElement>) {
  return (
    <div className="d-flex flex-column gap-2">
      <label htmlFor={id} className="fw-semibold" style={{ fontSize: 13 }}>
        {label}
      </label>
      <div className="kx-auth-field">
        <span className="kx-auth-icon">{icon}</span>
        <input id={id} className="kx-auth-input" required {...rest} />
      </div>
    </div>
  )
}

const head = { fontSize: 28, fontWeight: 600, letterSpacing: '-.4px' }

export function SignInScreen({ viewer }: { viewer: boolean }) {
  const refresh = useRefresh()
  const [role, setRole] = useState<Role>('admin')
  const [password, setPassword] = useState('')
  const go = useMutation({ mutationFn: () => api.signIn(role, password), onSuccess: refresh })
  return (
    <Screen>
      <form
        className="kx-auth-card"
        onSubmit={(e) => {
          e.preventDefault()
          go.mutate()
        }}
      >
        <div className="d-flex flex-column gap-1">
          <h2 className="m-0 kx-display" style={head}>
            Welcome back
          </h2>
          <p className="m-0 text-secondary">Sign in to this OPC UA connector</p>
        </div>
        {viewer && (
          <div className="kx-pills kx-chip" role="group" aria-label="Login">
            {(['admin', 'viewer'] as const).map((r) => (
              <button key={r} type="button" className={`kx-pill flex-fill${r === role ? ' on' : ''}`} aria-pressed={r === role} onClick={() => setRole(r)}>
                {r === 'admin' ? 'Admin' : 'View only'}
              </button>
            ))}
          </div>
        )}
        <Input
          id="password"
          label="Password"
          icon={<IconLock size={18} />}
          type="password"
          autoComplete="current-password"
          autoFocus
          value={password}
          onChange={(e) => setPassword(e.target.value)}
        />
        {go.error && (
          <div className="kx-auth-error" role="alert">
            {go.error.message}
          </div>
        )}
        <button type="submit" className="kx-primary kx-auth-submit" disabled={go.isPending}>
          {go.isPending ? 'Signing in…' : 'Sign in'}
          <IconArrowRight size={18} stroke={2.4} />
        </button>
        <p className="m-0 text-secondary" style={{ fontSize: 12.5 }}>
          This login belongs to the connector, not to KairoX.
        </p>
      </form>
    </Screen>
  )
}

/** The first two steps of the setup. The other two are on the Setup page, signed in. */
export function SetupScreen() {
  const refresh = useRefresh()
  const navigate = useNavigate()
  const [step, setStep] = useState(0)
  const [wrong, setWrong] = useState('')
  const [f, setF] = useState({ code: '', password: '', again: '', name: '', prefix: '' })
  const set = (k: keyof typeof f) => (e: { target: { value: string } }) => setF({ ...f, [k]: e.target.value })
  const go = useMutation({
    mutationFn: () => api.setup({ code: f.code, password: f.password, name: f.name, prefix: f.prefix || 'opcua' }),
    onSuccess: () => {
      void navigate('/setup')
      refresh()
    },
    onError: (e) => {
      setWrong(e.message)
      // The code and the password are on the first step.
      if (/code|password/i.test(e.message)) setStep(0)
    },
  })
  const next = () => {
    setWrong('')
    if (step === 1) return go.mutate()
    if (f.password.length < 12) return setWrong('The password needs 12 characters or more.')
    if (f.password !== f.again) return setWrong('The two passwords are not the same.')
    setStep(1)
  }
  return (
    <Screen>
      <form
        className="kx-auth-card op-setup"
        onSubmit={(e) => {
          e.preventDefault()
          next()
        }}
      >
        <Steps at={step} />
        <div className="d-flex flex-column gap-1">
          <h2 className="m-0 kx-display" style={head}>
            {step === 0 ? 'Choose a password' : 'Name this connector'}
          </h2>
          <p className="m-0 text-secondary">{step === 0 ? 'The install script printed the setup code.' : 'The prefix goes in front of every metric name, so each plant has its own.'}</p>
        </div>
        {step === 0 ? (
          <>
            <Input id="code" label="Setup code" icon={<IconKey size={18} />} placeholder="ABCD-EFGH" autoComplete="off" autoFocus value={f.code} onChange={set('code')} />
            <Input id="new" label="Admin password" icon={<IconLock size={18} />} type="password" autoComplete="new-password" placeholder="12 characters or more" value={f.password} onChange={set('password')} />
            <Input id="again" label="Same password again" icon={<IconLock size={18} />} type="password" autoComplete="new-password" value={f.again} onChange={set('again')} />
          </>
        ) : (
          <>
            <Input id="name" label="Name of this connector" icon={<IconWorld size={18} />} placeholder="boiler-house" autoFocus value={f.name} onChange={set('name')} />
            <Input id="prefix" label="Metric prefix" icon={<IconTag size={18} />} placeholder="opcua" required={false} value={f.prefix} onChange={set('prefix')} />
            <p className="m-0 text-secondary" style={{ fontSize: 12.5 }}>
              A metric will look like this: <code>{f.prefix || 'opcua'}.dcs1.Area1.FIC101.PV</code>
            </p>
          </>
        )}
        {wrong && (
          <div className="kx-auth-error" role="alert">
            {wrong}
          </div>
        )}
        <div className="d-flex gap-2">
          {step === 1 && (
            <button type="button" className="btn btn-outline-secondary" onClick={() => setStep(0)}>
              Back
            </button>
          )}
          <button type="submit" className="kx-primary kx-auth-submit flex-fill" disabled={go.isPending}>
            {go.isPending ? 'Saving…' : 'Next'}
            <IconArrowRight size={18} stroke={2.4} />
          </button>
        </div>
      </form>
    </Screen>
  )
}
