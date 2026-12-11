import { useMemo, useRef, useState } from 'react';
import { MySQL, PostgreSQL, SQLite, StandardSQL, sql } from '@codemirror/lang-sql';
import { ensureSyntaxTree } from '@codemirror/language';
import CodeMirror, { EditorView, type ReactCodeMirrorRef } from '@uiw/react-codemirror';
import { AlertTriangle, Bookmark, Braces, Code2, LoaderCircle, Play, Square, SquareTerminal } from 'lucide-react';
import { api, errorCode, errorMessage } from '../api';
import { bytesLabel } from '../data';
import { engineNames, environmentNames, fileName, panelDomId, tabDomId, type Estimate, type Page, type Profile, type QueryTab } from '../model';
import { Grid, GridActions, Inspector, Pager } from './DataGrid';
import { Dialog, Empty, EngineIcon, ErrorNotice } from './ui';

type Props = {
  tab: QueryTab; active: boolean; online: boolean; profile: Profile; dark: boolean;
  schema: Record<string, string[]>;
  onChange: (sql: string) => void; onLocation: (location: string) => void;
  onSave: () => void; onConnect: () => void; notify: (message: string) => void;
  onRun: (query: string) => void; onBusy: (busy: boolean) => void;
};

function currentStatement(view: EditorView | undefined, source: string) {
  if (!view) return source.trim();
  const { state } = view;
  const selection = state.selection.main;
  if (!selection.empty) return state.sliceDoc(selection.from, selection.to).trim();
  const tree = ensureSyntaxTree(state, state.doc.length, 100);
  if (!tree) return source.trim();
  let previous: { from: number; to: number } | null = null;
  let next: { from: number; to: number } | null = null;
  for (let node = tree.topNode.firstChild; node; node = node.nextSibling) {
    if (node.name !== 'Statement') continue;
    if (node.from <= selection.head) previous = node;
    else { next = node; break; }
  }
  const statement = previous ?? next;
  return statement ? state.sliceDoc(statement.from, statement.to).trim() : source.trim();
}

const resultSize = 50;
const editorAppearance = EditorView.theme({
  '&': { fontSize: '13px', height: '100%', backgroundColor: 'var(--surface)' },
  '.cm-content': { fontFamily: 'var(--mono)', padding: '12px 0', caretColor: 'var(--accent-strong)' },
  '.cm-line': { padding: '0 12px' },
  '.cm-gutters': { backgroundColor: 'var(--panel)', color: 'var(--text-muted)', borderRight: '1px solid var(--border)' },
  '.cm-lineNumbers .cm-gutterElement': { padding: '0 10px 0 14px' },
  '.cm-activeLine': { backgroundColor: 'var(--hover)' },
  '.cm-activeLineGutter': { backgroundColor: 'var(--hover)' },
  '&.cm-focused': { outline: 'none' },
});

export function QueryPane({ tab, active, online, profile, dark, schema, onChange, onLocation, onSave, onConnect, notify, onRun, onBusy }: Props) {
  const editor = useRef<ReactCodeMirrorRef>(null);
  const started = useRef(false);
  const [results, setResults] = useState<Page>();
  const [offset, setOffset] = useState(0);
  const [selected, setSelected] = useState<number | null>(null);
  const [inspector, setInspector] = useState(false);
  const [stage, setStage] = useState<'estimating' | 'running' | 'cancelling'>();
  const [error, setError] = useState('');
  const [outcome, setOutcome] = useState('');
  const [confirmation, setConfirmation] = useState<{ sql: string; estimate?: Estimate; location?: string }>();
  const production = profile.environment === 'production';
  const bigQuery = profile.engine === 'bigquery';
  const location = bigQuery ? tab.location?.trim() || profile.location : undefined;
  const dialect = { postgres: PostgreSQL, mysql: MySQL, sqlite: SQLite, bigquery: StandardSQL }[profile.engine];
  const database = profile.sqlitePath ? fileName(profile.sqlitePath) : profile.database || profile.host;
  const extensions = useMemo(() => [sql({ dialect, schema }), editorAppearance], [dialect, schema]);
  const page = results ? { ...results, rows: results.rows.slice(offset, offset + resultSize), hasMore: results.rows.length > offset + resultSize } : undefined;

  async function execute(source: string, queryLocation: string | undefined, confirmed: boolean) {
    setStage('running');
    onBusy(true);
    setError('');
    setOutcome('');
    setConfirmation(undefined);
    try {
      const result = await api.run(profile.id, tab.id, source, queryLocation, confirmed);
      setResults(result);
      setSelected(null);
      setOffset(0);
    } catch (failure) {
      if (errorCode(failure) === 'cancelled') setOutcome('Query canceled.');
      else setError(errorMessage(failure));
    } finally { started.current = false; setStage(undefined); onBusy(false); }
  }

  async function prepare() {
    if (!online || started.current || confirmation) return;
    const source = currentStatement(editor.current?.view, tab.sql);
    if (!source) return;
    started.current = true;
    setError('');
    setOutcome('');
    try {
      if (bigQuery) {
        setStage('estimating');
        onBusy(true);
        const estimate = await api.estimate(profile.id, source, location);
        setStage(undefined);
        if (estimate.exceedsLimit) { setError('The estimate exceeds this profile’s maximum billable bytes.'); return; }
        setConfirmation({ sql: source, estimate, location });
      } else if (production) setConfirmation({ sql: source, location });
      else {
        onRun(source);
        await execute(source, location, false);
      }
    } catch (failure) {
      setError(errorMessage(failure));
      setStage(undefined);
    } finally { started.current = false; onBusy(false); }
  }

  function runConfirmed() {
    if (!confirmation || started.current) return;
    started.current = true;
    onRun(confirmation.sql);
    void execute(confirmation.sql, confirmation.location, true);
  }

  async function cancel() {
    setStage('cancelling');
    try { await api.cancel(tab.id); }
    catch (failure) {
      if (started.current) { setError(errorMessage(failure)); setStage('running'); }
    }
  }

  return <div className="pane query-pane" role="tabpanel" id={panelDomId(tab.id)} aria-labelledby={tabDomId(tab.id)} hidden={!active}>
    <div className="query-header">
      <div className="query-target"><EngineIcon engine={profile.engine} /><div><strong>{profile.name}</strong>
        <span title={profile.sqlitePath}>{bigQuery ? `${profile.billingProject || profile.project} · ${profile.project}` : `${engineNames[profile.engine]} · ${database}`}</span></div></div>
      <span className={`environment ${profile.environment}`}>{environmentNames[profile.environment]}</span>
      {bigQuery && <label className="location-field">Location<input value={tab.location ?? profile.location} onChange={event => onLocation(event.target.value)} aria-label="Execution location" /></label>}
      <div className="spacer" />
      <button className="button text small" onClick={async () => {
        try {
          const { formatDialect, postgresql, mysql, bigquery, sqlite } = await import('sql-formatter');
          const dialect = { postgres: postgresql, mysql, bigquery, sqlite }[profile.engine];
          onChange(formatDialect(tab.sql, { dialect, keywordCase: 'upper' }));
          setError('');
        } catch { setError('Could not format this SQL statement.'); }
      }} disabled={!tab.sql.trim()}><Braces size={15} /> Format</button>
      <button className="button secondary small" onClick={onSave} disabled={!tab.sql.trim()}><Bookmark size={15} /> Save SQL</button>
      {stage === 'running' || stage === 'cancelling' ? <button className="button danger-button" disabled={stage === 'cancelling'} onClick={() => void cancel()}><Square size={13} /> {stage === 'cancelling' ? 'Canceling…' : 'Cancel'}</button>
        : <button className="button primary run" onClick={() => void prepare()} disabled={!online || !tab.sql.trim() || !!stage}>
          {stage === 'estimating' ? <LoaderCircle size={15} className="spin" /> : <Play size={15} />} {stage === 'estimating' ? 'Estimating…' : 'Run'} <kbd>⌘ ↵</kbd></button>}
    </div>
    {!online && <div className="notice disconnected"><DatabaseStatus /> Connection closed.
      <button className="button secondary small" onClick={onConnect}>Connect</button></div>}
    <div className="query-split">
      <div className="editor" onKeyDownCapture={event => {
        if ((event.metaKey || event.ctrlKey) && event.key === 'Enter') {
          event.preventDefault();
          event.stopPropagation();
          void prepare();
        }
      }}>
        <CodeMirror ref={editor} value={tab.sql} height="100%" theme={dark ? 'dark' : 'light'}
          extensions={extensions} onChange={onChange} placeholder="SELECT …" aria-label="SQL editor"
          basicSetup={{ foldGutter: false, highlightActiveLine: true, autocompletion: true }} />
      </div>
      <section className="query-results">
        <div className="query-results-toolbar"><h2><TableLabel /> Results</h2>
          {stage && <span className="query-state" role="status"><LoaderCircle size={14} className="spin" /> {stage === 'estimating' ? 'Estimating bytes' : stage === 'cancelling' ? 'Cancellation requested' : 'Running'}</span>}
          <div className="spacer" />
          {results?.bytesProcessed != null && <span className="metric">{bytesLabel(results.bytesProcessed)} processed</span>}
          {results?.bytesBilled != null && <span className="metric">{bytesLabel(results.bytesBilled)} billed</span>}
          {results?.jobId && <span className="metric" title={results.jobId}>Job</span>}
          {results && <GridActions page={results} name={tab.title} selected={selected === null ? null : offset + selected}
            inspector={inspector} onInspector={() => setInspector(!inspector)} notify={notify} />}
        </div>
        {error && <ErrorNotice>{error}</ErrorNotice>}
        {outcome && <div className="notice" role="status">{outcome}</div>}
        <div className="object-content">
          {page ? <>
            <Grid page={page} offset={offset} selected={selected} onSelect={index => { setSelected(index); setInspector(true); }} />
            {inspector && <Inspector key={selected} columns={page.columns} row={selected === null ? undefined : page.rows[selected]}
              rowNumber={selected === null ? undefined : offset + selected + 1} onClose={() => setInspector(false)} notify={notify} />}
          </> : !stage && !error && !outcome ? <Empty icon={<SquareTerminal size={24} />} title="Run a query" description="Results will appear here." /> : null}
        </div>
        {results && <Pager page={page} offset={offset} reportedTotal={results.total ?? results.rows.length}
          previous={() => { setOffset(Math.max(0, offset - resultSize)); setSelected(null); }}
          next={() => { setOffset(offset + resultSize); setSelected(null); }} />}
        {results?.hasMore && <p className="result-limit">Showing the first {results.rows.length.toLocaleString('en-US')} rows. Narrow the query to see more.</p>}
      </section>
    </div>
    {active && confirmation && <Dialog title={production ? 'Run in production' : 'Run in BigQuery'} onClose={() => setConfirmation(undefined)}>
      <div className="dialog-body">
        {production && <div className="notice production-notice"><AlertTriangle size={18} /><div>This statement will run in production using the permissions of this connection.</div></div>}
        <dl className="confirm-details">
          <dt>Connection</dt><dd>{profile.name}</dd>
          {bigQuery && <><dt>Execution project</dt><dd>{profile.billingProject || profile.project}</dd><dt>Location</dt><dd>{confirmation.location}</dd>
            <dt>Estimated bytes</dt><dd>{confirmation.estimate?.bytes != null ? bytesLabel(confirmation.estimate.bytes) : 'Estimate unavailable'}</dd>
            {profile.maxBytesBilled && <><dt>Max billable bytes</dt><dd>{bytesLabel(profile.maxBytesBilled)}</dd></>}</>}
        </dl>
        <pre className="confirm-sql">{confirmation.sql}</pre>
      </div>
      <div className="dialog-footer"><div className="spacer" /><button className="button text" onClick={() => setConfirmation(undefined)}>Cancel</button>
        <button className="button primary" onClick={runConfirmed}><Play size={15} /> Run query</button></div>
    </Dialog>}
  </div>;
}

function DatabaseStatus() { return <SquareTerminal size={15} />; }
function TableLabel() { return <Code2 size={16} aria-hidden="true" />; }
