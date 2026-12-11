import { useCallback, useState } from 'react';
import { ArrowDownToLine, Check, ChevronDown, FlaskConical, KeyRound, LoaderCircle, LockKeyhole, Star } from 'lucide-react';
import { api, errorMessage } from '../api';
import { engineNames, environmentNames, fileName, newProfile, type Engine, type Environment, type Profile, type Tls } from '../model';
import { SqliteFileField } from './SqliteFileField';
import { Dialog, EngineIcon, ErrorNotice } from './ui';

type Props = { profile?: Profile; existing: boolean; onClose: () => void; onSave: (profile: Profile) => void };

function parsedUri(raw: string, engine: Engine): { patch: Partial<Profile>; secret?: string } {
  const url = new URL(raw);
  const scheme = url.protocol.slice(0, -1);
  if ((engine === 'postgres' && !['postgresql', 'postgres'].includes(scheme)) || (engine === 'mysql' && scheme !== 'mysql')) {
    throw new Error(`Enter a ${engineNames[engine]} connection URI.`);
  }
  const database = decodeURIComponent(url.pathname.slice(1));
  const port = Number(url.port || (engine === 'postgres' ? 5432 : 3306));
  const mode = (url.searchParams.get('sslmode') ?? url.searchParams.get('ssl-mode'))?.toLowerCase();
  const modes: Record<string, Tls> = { disable: 'disabled', disabled: 'disabled', prefer: 'preferred', preferred: 'preferred',
    require: 'required', required: 'required', 'verify-full': 'verified', verify_identity: 'verified', 'verify-identity': 'verified' };
  if (mode && !modes[mode]) throw new Error('Choose the equivalent TLS mode in the form.');
  return {
    patch: { host: url.hostname.replace(/^\[|\]$/g, ''), port, database,
      user: decodeURIComponent(url.username), ...(mode ? { tls: modes[mode] } : {}) },
    secret: url.password ? decodeURIComponent(url.password) : undefined,
  };
}

export function ConnectionDialog({ profile, existing, onClose, onSave }: Props) {
  const [form, setForm] = useState(() => profile ?? newProfile());
  const [secret, setSecret] = useState<string>();
  const [uriOpen, setUriOpen] = useState(false);
  const [uri, setUri] = useState('');
  const [advanced, setAdvanced] = useState(!!profile?.ssh || !!profile?.caFile);
  const [busy, setBusy] = useState<'test' | 'save' | 'login' | 'pick'>();
  const [feedback, setFeedback] = useState<{ ok: boolean; text: string }>();
  const bigQuery = form.engine === 'bigquery';
  const sqlite = form.engine === 'sqlite';
  const canSubmit = !busy && (!sqlite || !!form.sqlitePath);
  const patch = <K extends keyof Profile>(key: K, value: Profile[K]) => {
    setFeedback(undefined);
    setForm(current => ({ ...current, [key]: value }));
  };

  const selectSqliteFile = useCallback((path: string) => {
    const file = fileName(path);
    setFeedback(undefined);
    setForm(current => ({ ...current, sqlitePath: path, name: current.name.trim() ? current.name : file.replace(/\.[^.]+$/, '') || file }));
  }, []);

  const showError = useCallback((message: string) => setFeedback({ ok: false, text: message }), []);

  async function chooseSqliteFile() {
    setBusy('pick');
    try {
      const path = await api.pickSqliteFile();
      if (path) selectSqliteFile(path);
    } catch (error) {
      showError(errorMessage(error));
    } finally { setBusy(undefined); }
  }

  function switchEngine(engine: Engine) {
    if (engine === form.engine) return;
    setSecret('');
    setUriOpen(false);
    setFeedback(undefined);
    setForm({ ...newProfile(engine), id: form.id, name: form.name, favorite: form.favorite, environment: form.environment });
  }

  function importUri() {
    try {
      const result = parsedUri(uri, form.engine);
      setForm(current => ({ ...current, ...result.patch }));
      setSecret(result.secret ?? '');
      setUriOpen(false);
      setUri('');
      setFeedback(undefined);
    } catch (error) {
      setFeedback({ ok: false, text: errorMessage(error) });
    }
  }

  async function submit(action: 'test' | 'save') {
    if (!canSubmit) return;
    const clean = {
      ...form, name: form.name.trim(), host: form.host.trim(), database: form.database.trim(),
      project: form.project.trim(), billingProject: form.billingProject.trim(), location: form.location.trim(),
      maxBytesBilled: form.maxBytesBilled.trim(),
    };
    setBusy(action);
    setFeedback(undefined);
    try {
      if (action === 'test') {
        await api.test(clean, secret);
        setFeedback({ ok: true, text: 'Connection verified.' });
      } else {
        await api.save(clean, secret);
        onSave(clean);
      }
    } catch (error) {
      setFeedback({ ok: false, text: errorMessage(error) });
    } finally { setBusy(undefined); }
  }

  return <Dialog title={existing ? 'Edit connection' : 'New connection'} onClose={onClose} busy={!!busy} className="connection-dialog">
    <form onSubmit={event => { event.preventDefault(); void submit('save'); }}>
      <div className="dialog-body">
        <fieldset disabled={!!busy}>
          <div className="field-label">Engine</div>
          <div className="engine-options" role="group" aria-label="Database engine">
            {(Object.keys(engineNames) as Engine[]).map(engine =>
              <button type="button" key={engine} aria-pressed={form.engine === engine} className="engine-option" onClick={() => switchEngine(engine)}>
                <EngineIcon engine={engine} size={19} /><span>{engineNames[engine]}</span>
                {form.engine === engine && <Check size={14} className="engine-check" />}
              </button>)}
          </div>
          <div className="fields two">
            <label>Name<input autoFocus required value={form.name} onChange={event => patch('name', event.target.value)} placeholder="My database" /></label>
            <label>Environment<select value={form.environment} onChange={event => patch('environment', event.target.value as Environment)}>
              {Object.entries(environmentNames).map(([key, name]) => <option key={key} value={key}>{name}</option>)}
            </select></label>
          </div>
          {sqlite ? <SqliteFileField path={form.sqlitePath} disabled={!!busy}
            onChoose={() => void chooseSqliteFile()} onSelect={selectSqliteFile} onError={showError} /> : bigQuery ? <>
            <div className="fields two">
              <label>Data project<input required value={form.project} onChange={event => patch('project', event.target.value)} placeholder="my-project" spellCheck={false} /></label>
              <label>Execution project<input value={form.billingProject} onChange={event => patch('billingProject', event.target.value)} placeholder="Use data project" spellCheck={false} /></label>
              <label>Default location<input required value={form.location} onChange={event => patch('location', event.target.value)} placeholder="EU" spellCheck={false} /></label>
              <label>Max billable bytes<input value={form.maxBytesBilled} onChange={event => patch('maxBytesBilled', event.target.value)} placeholder="Optional" inputMode="numeric" pattern="[0-9]*" /></label>
            </div>
            <div className="notice auth-notice"><KeyRound size={17} /><div><strong>Application Default Credentials</strong><p>Google Cloud CLI opens your browser when you need to sign in again.</p></div></div>
            <button type="button" className="button text small google-login" onClick={() => {
              setBusy('login');
              setFeedback(undefined);
              void api.loginGoogle().then(() => setFeedback({ ok: true, text: 'Google sign-in updated.' }),
                error => setFeedback({ ok: false, text: errorMessage(error) })).finally(() => setBusy(undefined));
            }}><KeyRound size={14} /> Sign in with Google</button>
          </> : <>
            <div className="form-section-row"><span>Server</span><button type="button" className="button text small" onClick={() => setUriOpen(!uriOpen)}><ArrowDownToLine size={14} /> Import URI</button></div>
            {uriOpen && <div className="inline-form">
              <input aria-label="Connection URI" type="password" autoComplete="off" placeholder={form.engine === 'postgres' ? 'postgresql://…' : 'mysql://…'} value={uri} onChange={event => setUri(event.target.value)} />
              <button type="button" className="button secondary" onClick={importUri} disabled={!uri}>Apply</button>
            </div>}
            <div className="fields address">
              <label>Host<input required value={form.host} onChange={event => patch('host', event.target.value)} spellCheck={false} /></label>
              <label>Port<input required min="1" max="65535" type="number" value={form.port || ''} onChange={event => patch('port', Number(event.target.value))} /></label>
            </div>
            <div className="fields two">
              <label>Database<input required={form.engine === 'postgres'} value={form.database} onChange={event => patch('database', event.target.value)} spellCheck={false} /></label>
              <label>User<input required value={form.user} onChange={event => patch('user', event.target.value)} spellCheck={false} /></label>
              <label>Password<input type="password" autoComplete="new-password" value={secret ?? ''} placeholder={existing ? 'Keep saved Keychain password' : 'Optional'} onChange={event => setSecret(event.target.value)} /></label>
              <label>TLS<select value={form.tls} onChange={event => patch('tls', event.target.value as Tls)}>
                <option value="disabled">Disabled</option><option value="preferred">Preferred</option>
                <option value="required">Required</option><option value="verified">Verify identity</option>
              </select></label>
            </div>
            <button type="button" className="button text advanced-toggle" aria-expanded={advanced} onClick={() => setAdvanced(!advanced)}>
              <ChevronDown size={14} className={advanced ? '' : 'closed'} /><LockKeyhole size={14} /> Certificate and SSH tunnel
            </button>
            {advanced && <div className="advanced-fields">
              <label>CA certificate path<input value={form.caFile} placeholder="Optional" onChange={event => patch('caFile', event.target.value)} spellCheck={false} /></label>
              <label className="check"><input type="checkbox" checked={!!form.ssh}
                onChange={event => patch('ssh', event.target.checked ? { host: '', port: 22, user: '', identityFile: '' } : null)} /> Use SSH tunnel</label>
              {form.ssh && <div className="fields two">
                <label>SSH host<input required value={form.ssh.host} onChange={event => patch('ssh', { ...form.ssh!, host: event.target.value })} /></label>
                <label>SSH port<input required min="1" max="65535" type="number" value={form.ssh.port || ''} onChange={event => patch('ssh', { ...form.ssh!, port: Number(event.target.value) })} /></label>
                <label>SSH user<input required value={form.ssh.user} onChange={event => patch('ssh', { ...form.ssh!, user: event.target.value })} /></label>
                <label>Private key path<input value={form.ssh.identityFile} placeholder="Use SSH agent" onChange={event => patch('ssh', { ...form.ssh!, identityFile: event.target.value })} /></label>
                <p className="field-help">Use a host listed in known_hosts. You can let your SSH agent manage the key.</p>
              </div>}
            </div>}
          </>}
          <label className="check favorite-check"><input type="checkbox" checked={form.favorite} onChange={event => patch('favorite', event.target.checked)} /><Star size={15} /> Add to favorites</label>
        </fieldset>
        {(busy === 'test' || busy === 'login') && bigQuery && <p className="field-help" role="status">Checking ADC. If your browser opens, sign in to continue.</p>}
        {feedback && (feedback.ok ? <div className="notice success" role="status"><Check size={16} />{feedback.text}</div> : <ErrorNotice>{feedback.text}</ErrorNotice>)}
      </div>
      <div className="dialog-footer">
        <button type="button" className="button secondary" disabled={!canSubmit} onClick={event => {
          if (event.currentTarget.form?.reportValidity()) void submit('test');
        }}>{busy === 'test' ? <LoaderCircle size={15} className="spin" /> : <FlaskConical size={15} />} Test</button>
        <div className="spacer" />
        <button type="button" className="button text" disabled={!!busy} onClick={onClose}>Cancel</button>
        <button type="submit" className="button primary" disabled={!canSubmit}>{busy === 'save' && <LoaderCircle size={15} className="spin" />} Save connection</button>
      </div>
    </form>
  </Dialog>;
}
