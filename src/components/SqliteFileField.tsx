import { useEffect, useState } from 'react';
import { isTauri } from '@tauri-apps/api/core';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { File, FolderOpen } from 'lucide-react';
import { fileName } from '../model';

type Props = {
  path?: string;
  disabled: boolean;
  onChoose: () => void;
  onSelect: (path: string) => void;
  onError: (message: string) => void;
};

export function SqliteFileField({ path, disabled, onChoose, onSelect, onError }: Props) {
  const [dragging, setDragging] = useState(false);

  useEffect(() => {
    if (disabled || !isTauri()) return;
    let active = true;
    const listener = getCurrentWebview().onDragDropEvent(({ payload }) => {
      if (!active) return;
      if (payload.type === 'over') return;
      setDragging(payload.type === 'enter' && payload.paths.length > 0);
      if (payload.type !== 'drop') return;
      if (payload.paths.length === 1) onSelect(payload.paths[0]);
      else onError('Drop one SQLite database file at a time.');
    });
    void listener.catch(() => {
      if (active) onError('Drag and drop is unavailable. Choose the database file instead.');
    });
    return () => {
      active = false;
      void listener.then(unlisten => unlisten()).catch(() => undefined);
    };
  }, [disabled, onError, onSelect]);

  return <div className="sqlite-file-field">
    <div className="field-label">Database file</div>
    <button type="button" className={`sqlite-file${dragging && !disabled ? ' dragging' : ''}`}
      disabled={disabled} onClick={() => { setDragging(false); onChoose(); }} title={path}>
      {path ? <File size={18} aria-hidden="true" /> : <FolderOpen size={18} aria-hidden="true" />}
      <span className="sqlite-file-details">
        <strong>{path ? fileName(path) : 'Choose SQLite file'}</strong>
        <span>{path || 'Drop a file from Finder here'}</span>
      </span>
      {path && <span className="sqlite-file-change">Change file</span>}
    </button>
  </div>;
}
