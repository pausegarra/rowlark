import { useEffect, useRef, useState, type CSSProperties } from 'react';
import { ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Braces, Copy, Download, Hash, KeyRound, ListFilter, PanelRight, Pencil, Rows3, Table2, X } from 'lucide-react';
import { api, errorMessage } from '../api';
import { displayCell, nextPageOffset, type Value } from '../data';
import type { Column, Page } from '../model';
import { ResizableSidebar } from './ResizableSidebar';
import { Empty, ErrorNotice, Tool } from './ui';

const numeric = /^(U?INT|TINYINT|SMALLINT|MEDIUMINT|BIGINT|FLOAT|DOUBLE|NUMERIC|BIGNUMERIC|DECIMAL|REAL|NUMBER)/i;

function cellValue(value: Value | undefined) {
  if (value == null) return <span className="null-value">NULL</span>;
  if (typeof value === 'object') return <span className="json-value"><Braces size={13} /> {displayCell(value)}</span>;
  return displayCell(value);
}

export function Inspector({ columns, row, rowNumber, onClose, notify, canEdit, onEdit }: {
  columns: Column[]; row?: Value[]; rowNumber?: number; onClose: () => void; notify: (message: string) => void;
  canEdit?: (column: string) => boolean; onEdit?: (column: string) => void;
}) {
  const [copied, setCopied] = useState<number>();
  const [error, setError] = useState('');
  async function copy(value: Value | undefined, index: number) {
    try {
      await api.copy(typeof value === 'object' && value !== null ? JSON.stringify(value, null, 2) : displayCell(value));
      setCopied(index);
      setError('');
      notify('Value copied.');
    } catch (failure) { setError(errorMessage(failure)); }
  }
  return <ResizableSidebar name="inspector"><aside className="inspector" aria-label="Row inspector">
    <div className="inspector-title"><h3>{rowNumber ? `Row ${rowNumber}` : 'Inspector'}</h3><Tool label="Close inspector" onClick={onClose}><X size={15} /></Tool></div>
    {!row ? <p className="inspector-empty">Select a row to inspect its values.</p> :
      <dl className="inspector-fields">{columns.map((column, index) => {
        const value = row[index];
        return <div key={index} className="inspect-field">
          <dt><span>{column.name}</span><small>{column.type}</small>
            {canEdit?.(column.name) && <Tool label={`Edit ${column.name}`} onClick={() => onEdit?.(column.name)}><Pencil size={13} /></Tool>}
            <Tool label={`Copy ${column.name}`} onClick={() => void copy(value, index)}><Copy size={13} /></Tool></dt>
          <dd className={value == null ? 'null-value' : ''}>
            {typeof value === 'object' && value !== null ? <pre>{JSON.stringify(value, null, 2)}</pre> : displayCell(value)}
            {copied === index && <span className="sr-only">Copied</span>}
          </dd>
        </div>;
      })}</dl>}
    {error && <ErrorNotice>{error}</ErrorNotice>}
  </aside></ResizableSidebar>;
}

type GridProps = {
  page: Page; offset: number; selected: number | null; onSelect: (index: number) => void;
  sorted?: string; descending?: boolean; onSort?: (column: string) => void;
  sortDisabled?: boolean; canEdit?: (row: number, column: string) => boolean;
  onEdit?: (row: number, column: string) => void;
  editing?: { row: number; column: string };
};

function columnWidth(column: Column) {
  if (column.primary) return 126;
  if (numeric.test(column.type)) return 108;
  if (/date|time/i.test(column.type)) return 170;
  if (/json|record|struct|array/i.test(column.type)) return 170;
  return 132;
}

export function Grid({ page, offset, selected, onSelect, sorted, descending, onSort, sortDisabled, canEdit, onEdit, editing }: GridProps) {
  if (!page.columns.length) return <Empty icon={<Rows3 size={22} />} title={page.affected != null ? 'Statement completed' : 'No results'}
    description={page.affected == null ? undefined : `${page.affected.toLocaleString('en-US')} ${page.affected === 1 ? 'row' : 'rows'} affected`} />;
  return <div className="grid-scroll" tabIndex={0} aria-label="Results">
    <table className="data-grid" style={{ '--grid-min': `${46 + page.columns.reduce((total, column) => total + columnWidth(column), 0)}px` } as CSSProperties}>
      <colgroup><col style={{ width: 46 }} />{page.columns.map((column, index) =>
        <col key={index} style={{ width: columnWidth(column) }} />)}
      </colgroup>
      <thead><tr><th className="row-index" scope="col" aria-label="Row number"><Hash size={12} /></th>
        {page.columns.map((column, index) =>
          <th key={index} scope="col" aria-sort={sorted === column.name ? descending ? 'descending' : 'ascending' : undefined}>
            {onSort ? <button className="column-heading" disabled={sortDisabled} onClick={() => onSort(column.name)} title={`Sort by ${column.name}`}>
              {column.primary && <KeyRound size={12} className="column-key" />}
              <span>{column.name}</span><small>{column.type}</small>
              {sorted === column.name && (descending ? <ArrowDown size={13} /> : <ArrowUp size={13} />)}
            </button> : <div className="column-heading">{column.primary && <KeyRound size={12} className="column-key" />}<span>{column.name}</span><small>{column.type}</small></div>}
          </th>)}
      </tr></thead>
      <tbody>{page.rows.map((row, index) =>
        <tr key={offset + index} className={selected === index ? 'selected-row' : ''} onClick={() => onSelect(index)}>
          <th className="row-index" scope="row"><button aria-label={`Inspect row ${offset + index + 1}`}
            tabIndex={(selected ?? 0) === index ? 0 : -1} onClick={event => { event.stopPropagation(); onSelect(index); }}
            onKeyDown={event => {
              const next = index + (event.key === 'ArrowDown' ? 1 : event.key === 'ArrowUp' ? -1 : 0);
              if (next === index || next < 0 || next >= page.rows.length) return;
              event.preventDefault();
              onSelect(next);
              const row = event.currentTarget.closest('tr');
              const sibling = next > index ? row?.nextElementSibling : row?.previousElementSibling;
              sibling?.querySelector('button')?.focus();
            }}>{offset + index + 1}</button></th>
          {page.columns.map((column, field) => {
            const editable = canEdit?.(index, column.name);
            const focused = editing?.row === index && editing.column === column.name;
            const title = displayCell(row[field]);
            return <td key={field}
              className={`${column.primary ? 'key-cell ' : ''}${numeric.test(column.type) ? 'number ' : ''}${focused ? 'editing-cell' : ''}`}
              onDoubleClick={editable ? () => onEdit?.(index, column.name) : undefined}
              title={editable ? `${title}\nDouble-click to edit` : title}>{cellValue(row[field])}</td>;
          })}
        </tr>)}</tbody>
    </table>
    {!page.rows.length && <Empty icon={<Table2 size={22} />} title="No rows" description="No data matches this selection." />}
  </div>;
}

export function GridActions({ page, name, selected, inspector, onInspector, notify }: {
  page: Page | undefined; name: string; selected: number | null; inspector: boolean; onInspector: () => void; notify: (message: string) => void;
}) {
  const [exportOpen, setExportOpen] = useState(false);
  const menu = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!exportOpen) return;
    function closeOutside(event: PointerEvent) {
      if (event.target instanceof Node && !menu.current?.contains(event.target)) setExportOpen(false);
    }
    document.addEventListener('pointerdown', closeOutside);
    return () => document.removeEventListener('pointerdown', closeOutside);
  }, [exportOpen]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const canExport = !!page?.columns.length;
  const selectedRow = selected === null ? undefined : page?.rows[selected];

  async function exportAs(format: 'csv' | 'json') {
    if (!page) return;
    setExportOpen(false);
    setBusy(true);
    setError('');
    try {
      if (await api.export(format, name, page.columns.map(column => column.name), page.rows)) notify(`Exported to ${format.toUpperCase()}.`);
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setBusy(false); }
  }

  return <div className="grid-actions">
    {error && <span className="action-error" role="alert">{error}</span>}
    <Tool label="Copy selected row" disabled={!selectedRow} onClick={() => {
      if (!selectedRow) return;
      void api.copy(selectedRow.map(displayCell).join('\t')).then(() => notify('Row copied.'), failure => setError(errorMessage(failure)));
    }}><Copy size={15} /></Tool>
    <div className="menu-anchor" ref={menu}>
      <button className="button secondary small export-button" disabled={!canExport || busy} aria-expanded={exportOpen} onClick={() => setExportOpen(!exportOpen)}><Download size={15} /> Export</button>
      {exportOpen && <div className="small-menu" onKeyDown={event => { if (event.key === 'Escape') setExportOpen(false); }}>
        <button onClick={() => void exportAs('csv')}>Export rows as CSV</button>
        <button onClick={() => void exportAs('json')}>Export rows as JSON</button>
      </div>}
    </div>
    <Tool label={inspector ? 'Hide inspector' : 'Show inspector'} aria-pressed={inspector} onClick={onInspector}><PanelRight size={16} /></Tool>
  </div>;
}

export function Pager({ page, offset, previous, next, loading, reportedTotal }: {
  page?: Page; offset: number; previous: () => void; next: () => void; loading?: boolean; reportedTotal?: number | null;
}) {
  const rows = page?.rows.length ?? 0;
  const total = reportedTotal ?? page?.total;
  return <div className="pager">
    <span><Rows3 size={14} /> {total != null ? `${total.toLocaleString('en-US')} ${total === 1 ? 'row' : 'rows'}` : rows ? `${rows} ${rows === 1 ? 'row' : 'rows'} on this page` : '0 rows'}</span>
    <div className="pager-right">
      {page?.elapsedMs ? <span className="query-time">{page.elapsedMs} ms</span> : null}
      <span className="range">{rows ? `${offset + 1}–${nextPageOffset(offset, rows)}` : '0'}{total != null ? ` of ${total.toLocaleString('en-US')}` : ''}</span>
      <Tool label="Previous page" onClick={previous} disabled={loading || offset === 0}><ArrowLeft size={15} /></Tool>
      <Tool label="Next page" onClick={next} disabled={loading || !page?.hasMore}><ArrowRight size={15} /></Tool>
    </div>
  </div>;
}

export function FilterControl({ columns, applied, onApply, onClose }: {
  columns: Column[]; applied?: { column: string; value: string }; onApply: (column: string, value: string) => void; onClose: () => void;
}) {
  const [column, setColumn] = useState(applied?.column ?? columns[0]?.name ?? '');
  const [value, setValue] = useState(applied?.value ?? '');
  return <form className="filter-control" onSubmit={event => { event.preventDefault(); onApply(column, value); }}>
    <ListFilter size={16} />
    <select aria-label="Filter column" value={column} onChange={event => setColumn(event.target.value)}>{columns.map(column => <option key={column.name}>{column.name}</option>)}</select>
    <label className="sr-only" htmlFor="filter-value">Contains</label>
    <input id="filter-value" placeholder="Contains…" value={value} onChange={event => setValue(event.target.value)} autoFocus />
    <button className="button secondary small" type="submit">Apply</button>
    {applied && <button className="button text small" type="button" onClick={() => onApply('', '')}>Remove filter</button>}
    <Tool label="Close filters" onClick={onClose}><X size={15} /></Tool>
  </form>;
}
