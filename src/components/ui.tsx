import { useEffect, useRef, type ButtonHTMLAttributes, type ReactNode } from 'react';
import { AlertCircle, Cloud, Database, Server, X } from 'lucide-react';
import type { Engine } from '../model';

export function Tool({ label, className = '', children, ...props }: ButtonHTMLAttributes<HTMLButtonElement> & { label: string }) {
  return <button type="button" className={`tool ${className}`} aria-label={label} title={label} {...props}>{children}</button>;
}

export function EngineIcon({ engine, size = 17 }: { engine: Engine; size?: number }) {
  const Icon = engine === 'bigquery' ? Cloud : engine === 'mysql' ? Server : Database;
  return <Icon size={size} className={`engine-icon ${engine}`} aria-hidden="true" />;
}

export function ErrorNotice({ children }: { children: ReactNode }) {
  return <div className="notice error" role="alert"><AlertCircle size={16} aria-hidden="true" /><div>{children}</div></div>;
}

export function Empty({ icon, title, description, children }: { icon: ReactNode; title: string; description?: string; children?: ReactNode }) {
  return <div className="empty">
    <div className="empty-icon">{icon}</div>
    <h2>{title}</h2>
    {description && <p>{description}</p>}
    {children && <div className="empty-actions">{children}</div>}
  </div>;
}

export function Dialog({ title, children, onClose, busy = false, className = '' }: {
  title: string; children: ReactNode; onClose: () => void; busy?: boolean; className?: string;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const node = dialog.current;
    node?.showModal();
    return () => node?.close();
  }, []);
  return <dialog ref={dialog} className={`dialog ${className}`} aria-label={title} onCancel={event => {
    event.preventDefault();
    if (!busy) onClose();
  }}>
    <div className="dialog-heading"><h2>{title}</h2><Tool label="Close" onClick={onClose} disabled={busy}><X size={17} /></Tool></div>
    {children}
  </dialog>;
}
