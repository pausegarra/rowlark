import { useState } from 'react';
import { Columns3, KeyRound, ListTree, Lock, Pencil, Plus, Trash2 } from 'lucide-react';
import type { DbObject, DesignColumn, DesignItem, Profile, SchemaSection, Structure } from '../model';
import { ResizableSidebar } from './ResizableSidebar';
import { SchemaEditor } from './SchemaEditor';
import { Empty, ErrorNotice } from './ui';

const sections = [
  { id: 'columns', label: 'Columns', singular: 'column', icon: Columns3 },
  { id: 'indexes', label: 'Indexes', singular: 'index', icon: ListTree },
  { id: 'constraints', label: 'Keys & constraints', singular: 'constraint', icon: KeyRound },
] as const;

type Editor = { item?: DesignColumn | DesignItem; drop?: boolean; revision: string };
type Props = {
  structure: Structure; object: DbObject; profile: Profile; active: boolean; loading: boolean;
  onBusy: (busy: boolean) => void; onApplied: () => void;
};

export function StructurePane({ structure, object, profile, active, loading, onBusy, onApplied }: Props) {
  const [section, setSection] = useState<SchemaSection>('columns');
  const [selected, setSelected] = useState<string>();
  const [editor, setEditor] = useState<Editor>();
  const [editVersion, setEditVersion] = useState(0);
  const current = sections.find(item => item.id === section)!;
  const isColumns = section === 'columns';
  const columns = structure.columns;
  const items = section === 'indexes' ? structure.indexes : structure.constraints;
  const column = isColumns ? columns.find(item => item.name === selected) : undefined;
  const item = isColumns ? undefined : items.find(item => item.id === selected);
  const choice = column ?? item;
  const indexError = section === 'indexes' ? structure.indexError : undefined;
  const editable = structure.editable && !loading && !indexError;
  const canEditChoice = editable && !!choice && (item ? item.editable : true);
  const details = choice && ('type' in choice ? [
    ['Type', choice.type || '—'], ['Nullable', choice.nullable ? 'Yes' : 'No'],
    ['Default', choice.defaultSql ?? '—'], ['Extra', choice.extra || '—'],
    ['Description', choice.description || '—'],
  ] : [['Type', choice.kind], ...(choice.owner ? [['Column', choice.owner]] : [])]);

  function open(next: Omit<Editor, 'revision'>) {
    setEditVersion(value => value + 1);
    setEditor({ ...next, revision: structure.revision });
  }

  return <section className="structure" aria-label="Table structure">
    <div className="schema-toolbar">
      <div className="segment schema-sections" role="group" aria-label="Schema objects">
        {sections.map(({ id, label, icon: Icon }) => <button key={id} type="button" aria-pressed={section === id}
          onClick={() => { setSection(id); setSelected(undefined); setEditor(undefined); }}>
          <Icon size={14} />{label}{(id !== 'indexes' || !structure.indexError) && <span className="schema-count">{structure[id].length}</span>}
        </button>)}
      </div>
      {!structure.editable && <span className="schema-readonly"><Lock size={13} /> Read only</span>}
      {structure.editable && <div className="schema-actions">
        <button type="button" className="button secondary small" disabled={!canEditChoice}
          onClick={() => open({ item: choice })}><Pencil size={14} /> Edit</button>
        <button type="button" className="button secondary small" disabled={!canEditChoice}
          onClick={() => open({ item: choice, drop: true })}><Trash2 size={14} /> Delete</button>
        <button type="button" className="button primary small" disabled={!editable} onClick={() => open({})}>
          <Plus size={14} /> Add {current.singular}
        </button>
      </div>}
    </div>
    {structure.description && <p className="schema-description">{structure.description}</p>}
    <div className="schema-workspace">
      {indexError ? <div className="content-error"><ErrorNotice>{indexError}</ErrorNotice></div>
        : (isColumns ? columns : items).length === 0 ? <Empty icon={<current.icon size={22} />}
          title={`No ${section === 'constraints' ? 'keys or constraints' : section}`} />
        : <div className="schema-scroll">
          <table className={`schema-grid schema-grid-${section}`} aria-label={current.label}>
            <thead>{isColumns
              ? <tr><th scope="col">Name</th><th scope="col">Type</th><th scope="col">Nullable</th><th scope="col">Default</th><th scope="col">Extra</th><th scope="col">Description</th></tr>
              : <tr><th scope="col">Name</th><th scope="col">Type</th><th scope="col">Definition</th></tr>}</thead>
            <tbody>{isColumns ? columns.map(column => <tr key={column.name} className={selected === column.name ? 'selected' : ''}>
              <th scope="row"><button type="button" className="schema-row-name" aria-pressed={selected === column.name}
                onClick={() => setSelected(column.name)} onDoubleClick={() => { if (editable) open({ item: column }); }}>
                {column.primary && <KeyRound size={13} aria-label="Primary key" />}<span>{column.name}</span>
              </button></th>
              <td title={column.type}><code>{column.type || '—'}</code></td><td>{column.nullable ? 'Yes' : 'No'}</td>
              <td title={column.defaultSql ?? undefined}><code>{column.defaultSql ?? '—'}</code></td><td title={column.extra ?? undefined}>{column.extra ?? '—'}</td>
              <td title={column.description ?? undefined}>{column.description || '—'}</td>
            </tr>) : items.map(item => <tr key={item.id} className={selected === item.id ? 'selected' : ''}>
              <th scope="row"><button type="button" className="schema-row-name" aria-pressed={selected === item.id}
                onClick={() => setSelected(item.id)} onDoubleClick={() => { if (editable && item.editable) open({ item }); }}>
                {item.kind === 'Primary key' && <KeyRound size={13} />}<span>{item.name || item.kind}</span>
              </button></th>
              <td>{item.kind}</td><td title={item.definition}><code>{item.definition}</code></td>
            </tr>)}</tbody>
          </table>
        </div>}
      {choice && <ResizableSidebar name="schema-details"><aside key={selected} className="schema-details" aria-label="Selected definition">
        <h2>{choice.name || ('kind' in choice ? choice.kind : current.singular)}</h2>
        <dl>{details?.map(([label, value]) => <div key={label}><dt>{label}</dt><dd>{value}</dd></div>)}</dl>
        {choice.definition && <><h3>Definition</h3><pre>{choice.definition}</pre></>}
        {item && !item.editable && <p className="schema-readonly"><Lock size={13} /> {section === 'indexes' && structure.editable ? 'Managed by a constraint' : 'Read only'}</p>}
      </aside></ResizableSidebar>}
    </div>
    {active && editor && <SchemaEditor key={editVersion} section={section} item={editor.item} drop={!!editor.drop}
      columns={columns} profile={profile} object={object} revision={editor.revision} onClose={() => setEditor(undefined)}
      onBusy={onBusy} onApplied={() => { setSelected(undefined); onApplied(); }} />}
  </section>;
}
