import { useEffect, useState } from 'react';
import { ChevronRight, Columns3, Database, KeyRound, ListFilter, LoaderCircle, RefreshCw, SquareTerminal, Table2 } from 'lucide-react';
import { api, errorCode, errorMessage } from '../api';
import { nextPageOffset } from '../data';
import { engineNames, environmentNames, panelDomId, tabDomId, type Browse, type DbObject, type Page, type Profile, type Structure, type TableTab } from '../model';
import { FilterControl, Grid, GridActions, Inspector, Pager } from './DataGrid';
import { Empty, EngineIcon, ErrorNotice, Tool } from './ui';

type Props = {
  tab: TableTab; active: boolean; online: boolean; profile: Profile;
  onQuery: (object: DbObject) => void; onConnect: () => void; notify: (text: string) => void;
};

export function TablePane({ tab, active, online, profile, onQuery, onConnect, notify }: Props) {
  const { object } = tab;
  const [mode, setMode] = useState<'data' | 'structure'>('data');
  const [options, setOptions] = useState<Browse>({ offset: 0, descending: false });
  const [offsets, setOffsets] = useState<number[]>([]);
  const [page, setPage] = useState<Page>();
  const [structure, setStructure] = useState<Structure>();
  const [error, setError] = useState<{ code?: string; text: string }>();
  const [loading, setLoading] = useState(false);
  const [revision, setRevision] = useState(0);
  const [showFilter, setShowFilter] = useState(false);
  const [selected, setSelected] = useState<number | null>(null);
  const [inspector, setInspector] = useState(false);
  useEffect(() => {
    if (!online || !active) return;
    let live = true;
    setLoading(true);
    setError(undefined);
    const data = mode === 'structure'
      ? api.structure(tab.connectionId, object)
      : api.browse(tab.connectionId, object, options);
    void data.then(result => {
      if (!live) return;
      if ('rows' in result) setPage(result); else setStructure(result);
    }).catch(error => {
      if (live) setError({ code: errorCode(error), text: errorMessage(error) });
    }).finally(() => { if (live) setLoading(false); });
    return () => { live = false; };
  }, [online, active, object, mode, options, revision, tab.connectionId]);

  function updateOptions(next: Browse) {
    setOptions(next);
    setSelected(null);
    setPage(undefined);
  }
  function showRow(index: number) { setSelected(index); setInspector(true); }

  return <div className="pane table-pane" role="tabpanel" id={panelDomId(tab.id)} aria-labelledby={tabDomId(tab.id)} hidden={!active}>
    <div className="object-header">
      <div className="breadcrumbs">
        <EngineIcon engine={profile.engine} size={14} />
        <span>{profile.name}</span><ChevronRight size={13} /><span>{profile.engine === 'bigquery' ? profile.project : profile.database || object.namespace}</span>
        {(profile.engine === 'bigquery' || profile.database && profile.database !== object.namespace) &&
          <><ChevronRight size={13} /><span>{object.namespace}</span></>}
        {object.location && <><ChevronRight size={13} /><span>{object.location}</span></>}
      </div>
      <div className="object-title-row">
        <div className="object-title"><span className="object-mark"><Table2 size={22} /></span><div><h1>{object.name}</h1>
          <p>{object.kind.includes('view') ? 'View' : 'Table'} <span>·</span> {engineNames[profile.engine]} <span>·</span> {environmentNames[profile.environment]}</p>
        </div></div>
        <button className="button secondary" onClick={() => onQuery(object)}><SquareTerminal size={15} /> Query</button>
      </div>
    </div>
    <div className="object-toolbar">
      <div className="segment" role="group" aria-label="Table contents">
        <button aria-pressed={mode === 'data'} onClick={() => setMode('data')}><Table2 size={15} /> Data</button>
        <button aria-pressed={mode === 'structure'} onClick={() => setMode('structure')}><Columns3 size={15} /> Structure</button>
      </div>
      <div className="spacer" />
      {mode === 'data' && profile.engine !== 'bigquery' && <button className={`button secondary small${options.filterValue ? ' filter-active' : ''}`}
        disabled={!page?.columns.length || !online} aria-expanded={showFilter} onClick={() => setShowFilter(!showFilter)}><ListFilter size={15} /> Filter{options.filterValue && <span className="filter-count">1</span>}</button>}
      <Tool label="Refresh table" disabled={!online || loading} onClick={() => setRevision(value => value + 1)}><RefreshCw size={15} /></Tool>
      {mode === 'data' && online && <GridActions page={error ? undefined : page} name={object.name} selected={selected}
        inspector={inspector} onInspector={() => setInspector(!inspector)} notify={notify} />}
    </div>
    {mode === 'data' && showFilter && (page?.columns ?? structure?.columns)?.length ? <FilterControl columns={page?.columns ?? structure!.columns}
      applied={options.filterColumn && options.filterValue ? { column: options.filterColumn, value: options.filterValue } : undefined}
      onApply={(column, value) => {
        setOffsets([]);
        updateOptions({ ...options, offset: 0, filterColumn: value ? column : undefined, filterValue: value || undefined });
        setShowFilter(false);
      }}
      onClose={() => setShowFilter(false)} /> : null}
    <div className="object-content">
      {!online ? <Empty icon={<Database size={24} />} title="Connection closed" description="Reconnect to refresh this table.">
        <button className="button primary" onClick={onConnect}>Connect</button>
      </Empty> : loading && (mode === 'data' ? !page : !structure) ? <div className="grid-loading" role="status"><LoaderCircle size={16} className="spin" /> Loading {mode === 'data' ? 'rows' : 'columns'}…</div>
      : error ? <div className="content-error">
        <ErrorNotice>{error.text}</ErrorNotice>
        {error.code === 'previewUnavailable' && <button className="button secondary" onClick={() => onQuery(object)}><SquareTerminal size={15} /> Open query</button>}
      </div> : mode === 'structure' && structure ? <div className="structure">
        {structure.description && <p>{structure.description}</p>}
        <table className="schema-grid"><thead><tr><th>Column</th><th>Type</th><th>Nullable</th><th>Description</th></tr></thead>
          <tbody>{structure.columns.map(column => <tr key={column.name}><th scope="row">{column.primary && <KeyRound size={13} />}{column.name}</th>
            <td><code>{column.type}</code></td><td>{column.nullable ? 'Yes' : 'No'}</td><td>{column.description || '—'}</td></tr>)}</tbody>
        </table>
        {!!structure.indexes.length && <div className="indexes"><h3>Indexes</h3><ul>{structure.indexes.map(index => <li key={index}><code>{index}</code></li>)}</ul></div>}
      </div> : page ? <>
        <Grid page={page} offset={options.offset} selected={selected} onSelect={showRow} sorted={options.sort} descending={options.descending}
          onSort={profile.engine === 'bigquery' ? undefined : column => {
            setOffsets([]);
            updateOptions({ ...options, offset: 0, sort: column, descending: options.sort === column && !options.descending });
          }} />
        {inspector && <Inspector key={selected} columns={page.columns} row={selected === null ? undefined : page.rows[selected]}
          rowNumber={selected === null ? undefined : options.offset + selected + 1} notify={notify} onClose={() => setInspector(false)} />}
      </> : null}
    </div>
    {mode === 'data' && online && !error && <Pager page={page} offset={options.offset} loading={loading}
      previous={() => {
        updateOptions({ ...options, offset: offsets.at(-1) ?? 0 });
        setOffsets(offsets.slice(0, -1));
      }}
      next={() => {
        if (!page) return;
        setOffsets([...offsets, options.offset]);
        updateOptions({ ...options, offset: nextPageOffset(options.offset, page.rows.length) });
      }} />}
  </div>;
}
