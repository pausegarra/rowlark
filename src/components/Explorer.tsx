import { useCallback, useEffect, useRef, useState, type CSSProperties, type FocusEvent, type PointerEvent } from 'react';
import { createPortal } from 'react-dom';
import { ChevronRight, Circle, Ellipsis, FolderClosed, FolderOpen, Layers3, LoaderCircle, Plus, Search, Star, Table2, X } from 'lucide-react';
import { engineNames, environmentNames, namespaceKey, objectKey, type ConnectionState, type DbObject, type Namespace, type Profile } from '../model';
import { ResizableSidebar } from './ResizableSidebar';
import { EngineIcon, Tool } from './ui';

export type Catalog = Record<string, { objects?: DbObject[]; loading?: boolean; error?: string }>;

type Props = {
  profiles: Profile[]; connections: Record<string, ConnectionState>; catalog: Catalog;
  activeConnection: string; activeObject?: DbObject; filter: string;
  onFilter: (filter: string) => void; onAdd: () => void; onManage: (profile: Profile) => void;
  onSelect: (id: string) => void; onOpenNamespace: (id: string, namespace: Namespace) => void;
  onOpenObject: (id: string, object: DbObject) => void;
};

export function Explorer(props: Props) {
  const [expandedConnections, setExpandedConnections] = useState<Record<string, boolean>>({});
  const [expandedSchemas, setExpandedSchemas] = useState<Record<string, boolean>>({});
  const [tooltip, setTooltip] = useState<{ name: string; position: CSSProperties }>();
  const tooltipTimer = useRef<number | undefined>(undefined);
  const query = props.filter.trim().toLocaleLowerCase();
  const match = (text: string) => !query || text.toLocaleLowerCase().includes(query);

  const hideTooltip = useCallback(() => {
    window.clearTimeout(tooltipTimer.current);
    setTooltip(undefined);
  }, []);

  useEffect(() => {
    function dismissOnEscape(event: KeyboardEvent) {
      if (event.key === 'Escape') hideTooltip();
    }
    window.addEventListener('keydown', dismissOnEscape);
    window.addEventListener('resize', hideTooltip);
    return () => {
      window.clearTimeout(tooltipTimer.current);
      window.removeEventListener('keydown', dismissOnEscape);
      window.removeEventListener('resize', hideTooltip);
    };
  }, [hideTooltip]);

  function showTooltip(button: HTMLButtonElement, delay: number) {
    hideTooltip();
    const label = button.querySelector<HTMLElement>('[data-explorer-name]');
    if (!label || label.scrollWidth <= label.clientWidth) return;
    tooltipTimer.current = window.setTimeout(() => {
      if (!label.isConnected || label.scrollWidth <= label.clientWidth) return;
      const name = label.textContent;
      if (!name) return;

      const row = button.getBoundingClientRect();
      const gap = 5;
      const inset = 8;
      const left = Math.max(inset, label.getBoundingClientRect().left);
      const spaceAbove = row.top - gap - inset;
      const spaceBelow = window.innerHeight - row.bottom - gap - inset;
      const placeBelow = spaceBelow >= Math.min(110, spaceAbove);
      setTooltip({
        name,
        position: {
          left,
          maxWidth: Math.min(420, window.innerWidth - left - inset),
          maxHeight: placeBelow ? spaceBelow : spaceAbove,
          ...(placeBelow ? { top: row.bottom + gap } : { bottom: window.innerHeight - row.top + gap }),
        },
      });
    }, delay);
  }

  function scheduleTooltipDismissal() {
    window.clearTimeout(tooltipTimer.current);
    tooltipTimer.current = window.setTimeout(hideTooltip, 150);
  }

  const nameTooltipHandlers = {
    onPointerEnter(event: PointerEvent<HTMLButtonElement>) {
      if (event.pointerType !== 'touch') showTooltip(event.currentTarget, 450);
    },
    onPointerLeave(event: PointerEvent<HTMLButtonElement>) {
      if (!event.currentTarget.matches(':focus-visible')) scheduleTooltipDismissal();
    },
    onFocus(event: FocusEvent<HTMLButtonElement>) {
      if (event.currentTarget.matches(':focus-visible')) showTooltip(event.currentTarget, 0);
    },
    onBlur: hideTooltip,
  };

  function tree(id: string, namespaces: Namespace[]) {
    return namespaces.map(namespace => {
      const key = namespaceKey(id, namespace.name);
      const entry = props.catalog[key];
      const namespaceMatch = match(namespace.name);
      const children = (entry?.objects ?? []).filter(object => namespaceMatch || match(object.name));
      const open = expandedSchemas[key] || !!query && children.length > 0;
      if (query && !namespaceMatch && !children.length && entry?.objects) return null;
      const Folder = open ? FolderOpen : FolderClosed;
      return <div key={key} className="namespace">
        <button className="tree-line namespace-line" aria-expanded={!!open} {...nameTooltipHandlers} onClick={() => {
          setExpandedSchemas(current => ({ ...current, [key]: !open }));
          if (!open && (!entry?.objects || entry.error)) props.onOpenNamespace(id, namespace);
        }}>
          <ChevronRight className={open ? 'tree-chevron down' : 'tree-chevron'} size={13} /><Folder size={15} className="folder-icon" />
          <span data-explorer-name>{namespace.name}</span>{namespace.location && <small>{namespace.location}</small>}
          {entry?.loading && <LoaderCircle size={13} className="spin" />}
        </button>
        {open && <div className="branch">
          {entry?.error && <p className="tree-message error-text">{entry.error}</p>}
          {entry?.loading && <p className="tree-message">Loading tables…</p>}
          {entry?.objects && !children.length && <p className="tree-message">{query ? 'No matches' : 'No tables or views'}</p>}
          {children.map(object => {
            const selected = props.activeConnection === id && props.activeObject
              && objectKey(id, props.activeObject) === objectKey(id, object);
            const Icon = object.kind.includes('view') ? Layers3 : Table2;
            return <button key={objectKey(id, object)} className={`tree-line object-line${selected ? ' selected' : ''}`}
              aria-current={selected ? 'page' : undefined} {...nameTooltipHandlers} onClick={() => props.onOpenObject(id, object)}>
              <Icon size={14} /><span data-explorer-name>{object.name}</span>
            </button>;
          })}
        </div>}
      </div>;
    });
  }

  const matchingProfiles = [...props.profiles]
    .sort((a, b) => Number(b.favorite) - Number(a.favorite) || a.name.localeCompare(b.name))
    .flatMap(profile => {
      const state = props.connections[profile.id];
      const connectionMatch = match(profile.name) || match(engineNames[profile.engine]);
      const childrenMatch = state?.namespaces?.some(namespace => match(namespace.name)
        || props.catalog[namespaceKey(profile.id, namespace.name)]?.objects?.some(object => match(object.name)));
      return !query || connectionMatch || childrenMatch ? [{ profile, state, childrenMatch }] : [];
    });
  return <ResizableSidebar name="explorer"><aside className="sidebar" aria-label="Explorer">
    <div className="sidebar-search"><Search size={15} aria-hidden="true" />
      <input id="explorer-search" aria-label="Search objects" placeholder="Search objects…" value={props.filter} onChange={event => {
        hideTooltip();
        props.onFilter(event.target.value);
      }} />
      {query ? <Tool label="Clear search" onClick={() => props.onFilter('')}><X size={13} /></Tool> : <kbd>⌘ K</kbd>}
    </div>
    <div className="sidebar-heading"><h2>Connections</h2><Tool label="New connection" onClick={props.onAdd}><Plus size={16} /></Tool></div>
    <nav className="tree-scroll" aria-label="Connections and tables" onScroll={hideTooltip} onClickCapture={hideTooltip}>
      {matchingProfiles.map(({ profile, state, childrenMatch }) => {
        const expanded = expandedConnections[profile.id] ?? props.activeConnection === profile.id;
        const open = expanded || !!query && !!childrenMatch;
        return <div className="connection-group" key={profile.id}>
          <div className={`connection-line${props.activeConnection === profile.id ? ' current' : ''}`}>
            <button className="connection-trigger" aria-expanded={open} {...nameTooltipHandlers} onClick={() => {
              setExpandedConnections(current => ({ ...current, [profile.id]: !open || state?.phase !== 'online' }));
              props.onSelect(profile.id);
            }}>
              <ChevronRight className={open ? 'tree-chevron down' : 'tree-chevron'} size={13} />
              <span className={`connection-symbol ${profile.engine}`}><EngineIcon engine={profile.engine} size={15} /></span>
              <span className="connection-name"><strong data-explorer-name>{profile.name}</strong><small>{engineNames[profile.engine]} · {environmentNames[profile.environment]}</small></span>
              {profile.favorite && <Star size={12} className="star" />}
              {state?.phase === 'connecting' ? <LoaderCircle className="spin" size={12} /> :
                <Circle size={7} className={`connection-dot ${state?.phase ?? 'offline'}`} fill="currentColor" />}
            </button>
            <Tool label={`Manage ${profile.name}`} onClick={() => props.onManage(profile)}><Ellipsis size={15} /></Tool>
          </div>
          {open && state?.phase === 'error' && <p className="tree-message error-text">{state.message}</p>}
          {open && state?.phase === 'connecting' && <p className="tree-message">Connecting…</p>}
          {open && state?.phase === 'online' && (state.namespaces?.length ? tree(profile.id, state.namespaces) : <p className="tree-message">No schemas visible</p>)}
        </div>;
      })}
      {query && !matchingProfiles.length && <p className="tree-message">No matches</p>}
    </nav>
    <div className="sidebar-footer"><button className="button add-connection" onClick={props.onAdd}><Plus size={16} /> New connection <kbd>⇧ ⌘ N</kbd></button></div>
    {tooltip && createPortal(<div className="explorer-tooltip" style={tooltip.position} role="tooltip"
      onPointerEnter={() => window.clearTimeout(tooltipTimer.current)}
      onPointerLeave={scheduleTooltipDismissal}>{tooltip.name}</div>, document.body)}
  </aside></ResizableSidebar>;
}
