import { useRef, useState, type FormEvent } from 'react';
import { AlertTriangle, ArrowLeft, ChevronRight, LoaderCircle, Plus, X } from 'lucide-react';
import { api, errorCode, errorMessage } from '../api';
import { environmentNames, type ColumnSettings, type DbObject, type DesignColumn, type DesignItem, type Engine,
  type Profile, type SchemaChange, type SchemaPreview, type SchemaSection } from '../model';
import { Dialog, ErrorNotice, Tool } from './ui';

const types: Record<Engine, string[]> = {
  postgres: ['text', 'integer', 'bigint', 'boolean', 'numeric', 'varchar(255)', 'date', 'timestamp', 'timestamptz', 'uuid', 'jsonb'],
  mysql: ['varchar(255)', 'int', 'bigint', 'boolean', 'decimal(10,2)', 'text', 'date', 'datetime', 'timestamp', 'json'],
  sqlite: ['TEXT', 'INTEGER', 'REAL', 'BLOB', 'NUMERIC', 'ANY'],
  bigquery: ['STRING', 'INT64', 'FLOAT64', 'BOOL', 'NUMERIC', 'DATE', 'TIMESTAMP', 'JSON', 'ARRAY<STRING>'],
};

const indexKinds: Record<Engine, string[]> = {
  postgres: ['Index', 'Unique'], mysql: ['Index', 'Unique', 'Full-text', 'Spatial'],
  sqlite: ['Index', 'Unique'], bigquery: ['Search', 'Vector'],
};

function identifier(engine: Engine, name: string) {
  if (engine === 'bigquery') return '`' + name.replaceAll('\\', '\\\\').replaceAll('`', '\\`') + '`';
  const mark = engine === 'mysql' ? '`' : '"';
  return mark + name.replaceAll(mark, mark + mark) + mark;
}

function declaration(settings: ColumnSettings, engine: Engine) {
  const comment = engine === 'mysql' && settings.description
    ? ` COMMENT '${settings.description.replaceAll('\\', '\\\\').replaceAll("'", "''")}'` : '';
  return settings.dataType + (settings.nullable ? '' : ' NOT NULL')
    + (settings.defaultSql ? ` DEFAULT ${settings.defaultSql}` : '')
    + (settings.extra ? ` ${settings.extra}` : '') + comment;
}

type Props = {
  section: SchemaSection; item?: DesignColumn | DesignItem; drop: boolean; columns: DesignColumn[];
  profile: Profile; object: DbObject; revision: string; onClose: () => void; onBusy: (busy: boolean) => void; onApplied: () => void;
};

export function SchemaEditor({ section, item, drop, columns, profile, object, revision, onClose, onBusy, onApplied }: Props) {
  const engine = profile.engine;
  const column = item && 'type' in item ? item : undefined;
  const entry = item && 'id' in item ? item : undefined;
  const rawColumn = engine === 'mysql' || engine === 'sqlite';
  const [name, setName] = useState(item?.name ?? '');
  const [kind, setKind] = useState(entry?.kind ?? (section === 'indexes' ? indexKinds[engine][0] : 'Primary key'));
  const [definition, setDefinition] = useState(item?.definition ?? '');
  const [manual, setManual] = useState(!!entry || !!column && rawColumn);
  const [fields, setFields] = useState<ColumnSettings>({
    dataType: column?.type ?? types[engine][0], nullable: column?.nullable ?? true,
    defaultSql: column?.defaultSql ?? '', description: column?.description ?? '',
    extra: column?.extra ?? '', usingSql: '',
  });
  const [keys, setKeys] = useState<string[]>([]);
  const [key, setKey] = useState('');
  const [reference, setReference] = useState('');
  const [referenceColumns, setReferenceColumns] = useState('');
  const [expression, setExpression] = useState('');
  const [preview, setPreview] = useState<SchemaPreview>();
  const [error, setError] = useState('');
  const [stale, setStale] = useState(false);
  const [busy, setBusy] = useState(false);
  const locked = useRef(false);

  const subject = section === 'columns' ? 'column' : section === 'indexes' ? 'index' : 'constraint';
  const original = entry?.id ?? column?.name;
  const sqlOnly = section !== 'columns' || rawColumn;
  const needsColumns = section === 'indexes' || kind === 'Primary key' || kind === 'Unique' || kind === 'Foreign key';
  const unnamed = section === 'constraints' && (engine === 'sqlite' || engine === 'mysql' && kind === 'Primary key'
    || engine === 'bigquery' && kind === 'Primary key');
  const allowRequired = engine !== 'bigquery' || column?.nullable === false;
  const namespace = `${object.namespace}.${object.name}`;

  function update<K extends keyof ColumnSettings>(key: K, value: ColumnSettings[K]) {
    setFields(current => ({ ...current, [key]: value }));
  }

  function build() {
    const list = keys.map(name => identifier(engine, name)).join(', ');
    if (section === 'columns') return declaration(fields, engine);
    if (section === 'indexes') {
      if (engine === 'bigquery' && kind === 'Vector') return `(${list}) OPTIONS (index_type='IVF', distance_type='COSINE')`;
      return `(${list})`;
    }
    const enforcement = engine === 'bigquery' ? ' NOT ENFORCED' : '';
    switch (kind) {
      case 'Foreign key': return `FOREIGN KEY (${list}) REFERENCES ${reference.trim()} (${referenceColumns.trim()})${enforcement}`;
      case 'Unique': return `UNIQUE (${list})`;
      case 'Check': return `CHECK (${expression})`;
      default: return `PRIMARY KEY (${list})${enforcement}`;
    }
  }

  const missing = !drop && (
    !unnamed && !name.trim()
    || manual && !definition.trim() && !(section === 'columns' && engine === 'sqlite')
    || section === 'columns' && !manual && !fields.dataType.trim()
    || section !== 'columns' && !manual && (needsColumns && keys.length === 0
      || kind === 'Foreign key' && (!reference.trim() || !referenceColumns.trim())
      || kind === 'Check' && !expression.trim())
  );

  function change(): SchemaChange {
    return {
      section, original, name, kind, drop, revision,
      definition: sqlOnly ? manual ? definition : build() : undefined,
      column: section === 'columns' && !rawColumn ? fields : undefined,
    };
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (locked.current || missing || stale) return;
    locked.current = true;
    setBusy(true);
    onBusy(true);
    setError('');
    try {
      if (preview) {
        await api.applySchema(profile.id, object, change(), preview);
        onApplied();
        onClose();
      } else {
        setPreview(await api.previewSchema(profile.id, object, change()));
      }
    } catch (failure) {
      setError(errorMessage(failure));
      if (errorCode(failure) === 'partialSchemaChange' || errorCode(failure) === 'changed') {
        setPreview(undefined);
        setStale(true);
        onApplied();
      }
    } finally {
      locked.current = false;
      setBusy(false);
      onBusy(false);
    }
  }

  const kinds = section === 'indexes' ? indexKinds[engine] : engine === 'bigquery'
    ? ['Primary key', 'Foreign key'] : ['Primary key', 'Foreign key', 'Unique', 'Check'];
  const title = drop ? `Delete ${item?.name || entry?.kind || subject}?` : `${item ? 'Edit' : 'Add'} ${subject}`;

  return <Dialog title={title} className="schema-dialog" busy={busy} onClose={onClose}>
    <form onSubmit={event => void submit(event)}>
      <div className="dialog-body schema-form">
        <p className="schema-target"><strong>{namespace}</strong><span>{profile.name} · {environmentNames[profile.environment]}</span></p>
        {(drop || preview && (profile.environment === 'production' || engine === 'bigquery' && preview.statements.length > 1)) &&
          <div className="notice schema-warning"><AlertTriangle size={16} /><div>
            {drop && <div>{section === 'columns' ? 'Deleting this column removes its data.' :
              `This will remove the selected ${subject} from the table.`}</div>}
            {preview && profile.environment === 'production' && <div>This change runs on a production connection.</div>}
            {preview && engine === 'bigquery' && preview.statements.length > 1 &&
              <div>BigQuery applies these statements separately. If one fails, earlier changes remain.</div>}
          </div></div>}
        {preview ? <div className="schema-review"><h3>SQL to apply</h3>
          <pre tabIndex={0}>{preview.statements.map(sql => sql.trimEnd().endsWith(';') ? sql : sql + ';').join('\n\n')}</pre>
        </div> : !drop && <>
          <div className={section === 'columns' ? 'fields' : 'fields two'}>
            <label>Name <input autoFocus value={name} onChange={event => setName(event.target.value)} placeholder={unnamed ? 'Optional' : undefined} /></label>
            {section !== 'columns' && <label>Type <select value={kind} onChange={event => {
              setKind(event.target.value);
              if (!entry) setDefinition('');
              setKeys([]);
            }}>
              {Array.from(new Set([...kinds, kind])).map(option => <option key={option}>{option}</option>)}
            </select></label>}
          </div>
          {section === 'columns' && !manual && <>
            <div className="fields two">
              <label>Data type <input list="schema-column-types" value={fields.dataType}
                onChange={event => update('dataType', event.target.value)} spellCheck={false} />
                <datalist id="schema-column-types">{types[engine].map(type => <option key={type} value={type} />)}</datalist>
              </label>
              <label>Default expression <input value={fields.defaultSql} placeholder="No default" spellCheck={false}
                disabled={engine === 'postgres' && fields.extra.startsWith('GENERATED')}
                onChange={event => update('defaultSql', event.target.value)} /></label>
            </div>
            <label className="check"><input type="checkbox" checked={fields.nullable} disabled={!allowRequired}
              onChange={event => update('nullable', event.target.checked)} /> Allow NULL</label>
            {engine !== 'sqlite' && <label>Description <input value={fields.description}
              onChange={event => update('description', event.target.value)} /></label>}
            {engine === 'postgres' && <label>Generation clause <input value={fields.extra}
              placeholder="Optional" spellCheck={false} onChange={event => {
                const extra = event.target.value;
                setFields(current => ({ ...current, extra, defaultSql: /^GENERATED\b/i.test(extra.trim()) ? '' : current.defaultSql }));
              }} /></label>}
            {engine === 'postgres' && column && fields.dataType.trim() !== column.type && <label>Conversion expression (USING)
              <input value={fields.usingSql} placeholder={`${identifier(engine, column.name)}::${fields.dataType}`} spellCheck={false}
                onChange={event => update('usingSql', event.target.value)} /></label>}
          </>}
          {section !== 'columns' && !manual && <>
            {needsColumns && <div className="schema-key-fields">
              <div className="schema-picker"><label>Columns <select value={key} onChange={event => setKey(event.target.value)}>
                <option value="">Select a column</option>
                {columns.filter(column => !keys.includes(column.name)).map(column => <option key={column.name}>{column.name}</option>)}
              </select></label>
              <Tool label="Add selected column" disabled={!key || engine === 'bigquery' && kind === 'Vector' && keys.length > 0}
                onClick={() => { setKeys([...keys, key]); setKey(''); }}><Plus size={16} /></Tool></div>
              {keys.length > 0 && <ol className="schema-key-list">{keys.map(name => <li key={name}>
                <code>{name}</code><Tool label={`Remove ${name}`} onClick={() => setKeys(keys.filter(key => key !== name))}><X size={13} /></Tool>
              </li>)}</ol>}
            </div>}
            {kind === 'Foreign key' && <div className="fields two">
              <label>Referenced table <input value={reference} onChange={event => setReference(event.target.value)} placeholder="schema.table" /></label>
              <label>Referenced columns <input value={referenceColumns} onChange={event => setReferenceColumns(event.target.value)} placeholder="id, version" /></label>
            </div>}
            {kind === 'Check' && <label>Check expression <input value={expression} onChange={event => setExpression(event.target.value)} placeholder="amount >= 0" /></label>}
          </>}
          {sqlOnly && (manual ? <label>SQL definition
            <textarea className="schema-definition" rows={4} value={definition} spellCheck={false}
              placeholder={section === 'columns' ? 'TEXT NOT NULL DEFAULT …' : section === 'indexes' ? '(column_name)' : 'CHECK (amount >= 0)'}
              onChange={event => setDefinition(event.target.value)} />
            <span className="schema-help">{section === 'columns' ? 'Include the type and column options.' :
              section === 'indexes' ? 'Include columns, expressions and index options.' :
              entry?.owner ? `Inline constraint on ${entry.owner}.` : 'Enter the constraint clause after its name.'}</span>
          </label> : <button type="button" className="button text schema-advanced"
            onClick={() => { setDefinition(build()); setManual(true); }}>Edit SQL definition <ChevronRight size={14} /></button>)}
        </>}
        {error && <ErrorNotice>{error}</ErrorNotice>}
      </div>
      <div className="dialog-footer">
        {preview && <button type="button" className="button text schema-back" disabled={busy}
          onClick={() => { setPreview(undefined); setError(''); }}><ArrowLeft size={14} /> Back</button>}
        <button type="button" className="button text" disabled={busy} onClick={onClose}>Cancel</button>
        <button type="submit" className={`button ${preview && drop ? 'danger-button' : 'primary'}`} disabled={busy || missing || stale}>
          {busy && <LoaderCircle size={14} className="spin" />}{busy ? (preview ? 'Applying…' : 'Preparing…') :
            preview ? (drop ? `Delete ${subject}` : 'Apply change') : 'Review SQL'}
        </button>
      </div>
    </form>
  </Dialog>;
}
