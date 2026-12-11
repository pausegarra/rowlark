import { useState } from 'react';
import type { Column } from '../model';
import { ErrorNotice } from './ui';

export function CellEditor({ column, rowNumber, initial, production, busy, error, onSave, onCancel }: {
  column: Column; rowNumber: number; initial: string | null; production: boolean;
  busy: boolean; error: string; onSave: (value: string | null) => void; onCancel: () => void;
}) {
  const [text, setText] = useState(initial ?? '');
  const [isNull, setIsNull] = useState(initial === null);
  const value = isNull ? null : text;
  const canSave = !busy && value !== initial;

  return <form className="cell-editor" aria-label="Edit cell" onSubmit={event => {
    event.preventDefault();
    if (canSave) onSave(value);
  }} onKeyDown={event => {
    if (event.key === 'Escape' && !busy) {
      event.preventDefault();
      event.stopPropagation();
      onCancel();
    }
  }}>
    <label className="cell-editor-field">
      <span><strong>{column.name}</strong> <small>{column.type} · Row {rowNumber}</small></span>
      <textarea className="cell-editor-value" rows={2} autoFocus={!isNull}
        disabled={isNull || busy} value={text} placeholder={isNull ? 'NULL' : undefined}
        onChange={event => setText(event.target.value)} onKeyDown={event => {
          if (!production && event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
            event.preventDefault();
            if (canSave) onSave(value);
          }
        }} />
    </label>
    <div className="cell-editor-actions">
      {column.nullable && <label className="check"><input type="checkbox" checked={isNull}
        autoFocus={initial === null} disabled={busy} onChange={event => setIsNull(event.target.checked)} /> Set NULL</label>}
      <button className="button text small" type="button" disabled={busy} onClick={onCancel}>Cancel</button>
      <button className="button primary small" disabled={!canSave}>
        {busy ? 'Saving…' : production ? 'Save in production' : 'Save cell'}
      </button>
    </div>
    {error && <ErrorNotice>{error}</ErrorNotice>}
  </form>;
}
