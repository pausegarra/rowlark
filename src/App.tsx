import { lazy, Suspense, useCallback, useEffect, useEffectEvent, useMemo, useRef, useState } from 'react';
import { isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import {
  Bookmark, ChevronRight, Circle, Database, History, Layers3, LoaderCircle, PanelLeft, Plus, Settings2, SquareTerminal, Table2, X,
} from 'lucide-react';
import { api, errorCode, errorMessage } from './api';
import icon from './assets/generated/rowlark-icon.png';
import { ConnectionDialog } from './components/ConnectionDialog';
import { Explorer, type Catalog } from './components/Explorer';
import { TablePane } from './components/TablePane';
import { Dialog, Empty, EngineIcon, ErrorNotice, Tool } from './components/ui';
import {
  engineNames, environmentNames, makeId, namespaceKey, objectKey, objectSql, panelDomId, tabDomId,
  type ConnectionState, type DbObject, type Namespace, type Profile, type QueryRecord, type QueryTab, type Tab,
} from './model';
import { useStored } from './useStored';

const QueryPane = lazy(() => import('./components/QueryPane').then(module => ({ default: module.QueryPane })));

const native = isTauri();

function tabLabel(tab: Tab) { return tab.kind === 'table' ? tab.object.name : tab.title; }

export function App() {
  const [profiles, setProfiles] = useState<Profile[]>([]);
  const [connections, setConnections] = useState<Record<string, ConnectionState>>({});
  const [catalog, setCatalog] = useState<Catalog>({});
  const [storedTabs, setTabData] = useStored<Tab[]>('rowlark.tabs.v1', []);
  const [activeId, setActiveId] = useStored('rowlark.active.v1', '');
  const [focusId, setFocusId] = useState('');
  const [showSidebar, setShowSidebar] = useStored('rowlark.explorer.v1', true);
  const [theme, setTheme] = useStored<'system' | 'light' | 'dark'>('rowlark.theme.v1', 'system');
  const [systemDark, setSystemDark] = useState(() => matchMedia('(prefers-color-scheme: dark)').matches);
  const [historyEnabled, setHistoryEnabled] = useStored('rowlark.history.enabled.v1', true);
  const [history, setHistory] = useStored<QueryRecord[]>('rowlark.history.v1', []);
  const [saved, setSaved] = useStored<QueryRecord[]>('rowlark.saved.v1', []);
  const [filter, setFilter] = useState('');
  const [dialog, setDialog] = useState<{ kind: 'connection'; existing: boolean; profile?: Profile }
    | { kind: 'manage'; profile: Profile } | { kind: 'delete'; profile: Profile } | { kind: 'settings' }
    | { kind: 'library'; section: 'saved' | 'history' } | { kind: 'saveQuery'; tab: QueryTab }>();
  const [dialogError, setDialogError] = useState('');
  const [savingTitle, setSavingTitle] = useState('');
  const [dialogBusy, setDialogBusy] = useState(false);
  const [busyTabs, setBusyTabs] = useState<Record<string, boolean>>({});
  const [toast, setToast] = useState('');
  const toastTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const inFlight = useRef(new Set<string>());
  const [loadError, setLoadError] = useState('');
  const loaded = useRef(false);

  const tabData = useMemo(() => storedTabs.filter(tab =>
    profiles.some(profile => profile.id === tab.connectionId)), [storedTabs, profiles]);
  const active = tabData.find(tab => tab.id === activeId);
  const activeProfile = profiles.find(profile => profile.id === active?.connectionId);
  const focusProfile = profiles.find(profile => profile.id === focusId);
  const dark = theme === 'system' ? systemDark : theme === 'dark';
  const notify = useCallback((message: string) => {
    clearTimeout(toastTimer.current);
    setToast(message);
    toastTimer.current = setTimeout(() => setToast(''), 3500);
  }, []);

  useEffect(() => {
    let live = true;
    void api.profiles().then(profiles => {
      if (!live) return;
      loaded.current = true;
      setProfiles(profiles);
      const known = new Set(profiles.map(profile => profile.id));
      setTabData(tabs => tabs.filter(tab => known.has(tab.connectionId)));
    }).catch(error => { if (live) setLoadError(errorMessage(error)); });
    return () => { live = false; clearTimeout(toastTimer.current); };
  }, [setTabData]);

  useEffect(() => {
    const media = matchMedia('(prefers-color-scheme: dark)');
    const onTheme = (event: MediaQueryListEvent) => setSystemDark(event.matches);
    media.addEventListener('change', onTheme);
    return () => media.removeEventListener('change', onTheme);
  }, []);

  useEffect(() => {
    document.documentElement.dataset.theme = dark ? 'dark' : 'light';
  }, [dark]);

  const openNew = useCallback(() => setDialog({ kind: 'connection', existing: false }), []);
  const activate = useCallback((tab: Tab) => {
    setActiveId(tab.id);
    setFocusId(tab.connectionId);
  }, [setActiveId]);

  function openTable(id: string, object: DbObject) {
    const tab: Tab = { id: objectKey(id, object), kind: 'table', connectionId: id, object };
    setTabData(current => current.some(item => item.id === tab.id) ? current : [...current, tab]);
    activate(tab);
  }

  const openQuery = useCallback((profile: Profile, object?: DbObject, record?: QueryRecord) => {
    const tab: QueryTab = {
      id: makeId(), kind: 'query', connectionId: profile.id,
      title: record?.title ?? 'SQL query', sql: record?.sql ?? (object ? objectSql(profile, object) : ''),
      location: object?.location ?? undefined,
    };
    setTabData(current => [...current, tab]);
    activate(tab);
  }, [setTabData, activate]);

  function newQuery() {
    const profile = focusProfile ?? activeProfile ?? profiles[0];
    if (profile) openQuery(profile); else openNew();
  }

  function closeTab(id: string) {
    if (busyTabs[id]) return;
    const position = tabData.findIndex(tab => tab.id === id);
    const remaining = tabData.filter(tab => tab.id !== id);
    setTabData(remaining);
    if (id !== activeId) return;
    const next = remaining[Math.min(position, remaining.length - 1)];
    if (next) activate(next);
    else setActiveId('');
  }

  const closeFromMenu = useEffectEvent(() => {
    if (dialog || document.querySelector('dialog[open]') || (!loaded.current && !loadError)) return;
    if (active) {
      closeTab(active.id);
    } else if (tabData.length === 0) {
      void getCurrentWindow().close().catch(error => notify(errorMessage(error)));
    }
  });

  useEffect(() => {
    if (!native) return;
    let disposed = false;
    const subscription = listen('rowlark-close', () => {
      if (!disposed) closeFromMenu();
    }, { target: { kind: 'Any' } }).catch(error => {
      if (!disposed) setLoadError(errorMessage(error));
    });
    return () => {
      disposed = true;
      void subscription.then(unlisten => unlisten?.());
    };
  }, []);

  useEffect(() => {
    if (!loaded.current) return;
    if (!active) {
      if (tabData[0]) activate(tabData[0]);
      else if (activeId) setActiveId('');
    } else if (!focusId) {
      setFocusId(active.connectionId);
    }
  }, [active, activeId, activate, focusId, setActiveId, tabData]);

  useEffect(() => {
    const keyboard = (event: KeyboardEvent) => {
      if (!(event.metaKey || event.ctrlKey) || dialog || document.querySelector('dialog[open]')) return;
      const key = event.key.toLowerCase();
      if (key === 'k') {
        event.preventDefault();
        setShowSidebar(true);
        requestAnimationFrame(() => document.getElementById('explorer-search')?.focus());
      } else if (key === 'n' && event.shiftKey) {
        event.preventDefault();
        openNew();
      } else if (key === 't') {
        event.preventDefault();
        const profile = focusProfile ?? activeProfile ?? profiles[0];
        if (profile) openQuery(profile);
        else openNew();
      }
    };
    window.addEventListener('keydown', keyboard);
    return () => window.removeEventListener('keydown', keyboard);
  }, [activeProfile, dialog, focusProfile, openNew, openQuery, profiles, setShowSidebar]);

  async function connect(id: string) {
    if (inFlight.current.has(id)) return;
    inFlight.current.add(id);
    setConnections(current => ({ ...current, [id]: { phase: 'connecting' } }));
    try {
      const namespaces = await api.connect(id);
      setConnections(current => ({ ...current, [id]: { phase: 'online', namespaces } }));
    } catch (error) {
      setConnections(current => ({ ...current, [id]: { phase: 'error', message: errorMessage(error) } }));
    } finally { inFlight.current.delete(id); }
  }

  function selectConnection(id: string) {
    setFocusId(id);
    if (connections[id]?.phase !== 'online') void connect(id);
  }

  async function openNamespace(id: string, namespace: Namespace) {
    const key = namespaceKey(id, namespace.name);
    if (catalog[key]?.loading) return;
    setCatalog(current => ({ ...current, [key]: { loading: true } }));
    try {
      const objects = await api.objects(id, namespace);
      setCatalog(current => ({ ...current, [key]: { objects } }));
    } catch (error) {
      setCatalog(current => ({ ...current, [key]: { error: errorMessage(error) } }));
    }
  }

  function clearConnection(id: string) {
    setConnections(current => Object.fromEntries(Object.entries(current).filter(([key]) => key !== id)));
    setCatalog(current => Object.fromEntries(Object.entries(current).filter(([key]) => JSON.parse(key)[0] !== id)));
  }

  function profileSaved(profile: Profile, cleanupWarning: string | null) {
    setProfiles(current => [...current.filter(item => item.id !== profile.id), profile]);
    clearConnection(profile.id);
    setFocusId(profile.id);
    setShowSidebar(true);
    setDialog(undefined);
    notify(cleanupWarning ?? 'Connection saved.');
    void connect(profile.id);
  }

  async function deleteProfile(profile: Profile) {
    setDialogBusy(true);
    setDialogError('');
    try {
      const cleanupWarning = await api.remove(profile.id);
      setProfiles(current => current.filter(item => item.id !== profile.id));
      clearConnection(profile.id);
      setTabData(current => current.filter(tab => tab.connectionId !== profile.id));
      setSaved(current => current.filter(query => query.connectionId !== profile.id));
      setHistory(current => current.filter(query => query.connectionId !== profile.id));
      if (focusId === profile.id) setFocusId('');
      setDialog(undefined);
      notify(cleanupWarning ?? 'Connection deleted.');
    } catch (error) { setDialogError(errorMessage(error)); }
    finally { setDialogBusy(false); }
  }

  function writeQuery(tab: QueryTab, change: Partial<Pick<QueryTab, 'sql' | 'location' | 'title'>>) {
    setTabData(current => current.map(item => item.id === tab.id ? { ...tab, ...change } : item));
  }

  const schema = useMemo(() => {
    const metadata: Record<string, Record<string, string[]>> = {};
    for (const [key, entry] of Object.entries(catalog)) {
      const [id] = JSON.parse(key) as [string];
      const tables = metadata[id] ??= {};
      for (const object of entry.objects ?? []) tables[`${object.namespace}.${object.name}`] = [];
    }
    return metadata;
  }, [catalog]);

  function closeDialog() { setDialog(undefined); setDialogError(''); }

  const shownRecords = dialog?.kind === 'library' ? (dialog.section === 'history' ? history : saved) : [];
  const pageProfile = activeProfile ?? focusProfile;
  const managedBusy = dialog?.kind === 'manage' && tabData.some(tab => tab.connectionId === dialog.profile.id && busyTabs[tab.id]);
  const onlineCount = Object.values(connections).filter(connection => connection.phase === 'online').length;

  return <div className={native ? 'shell native' : 'shell'}>
    <header className="titlebar" data-tauri-drag-region>
      {!native && <div className="traffic-preview" aria-hidden="true"><i /><i /><i /></div>}
      <div className="titlebar-main" data-tauri-drag-region>
        <div className="brand" data-tauri-drag-region><img src={icon} width="29" height="29" alt="" data-tauri-drag-region /><span data-tauri-drag-region>Rowlark</span></div>
        <span className="top-divider" />
        <Tool label={showSidebar ? 'Hide explorer' : 'Show explorer'} aria-pressed={showSidebar} onClick={() => setShowSidebar(!showSidebar)}><PanelLeft size={17} /></Tool>
      </div>
      <div className="titlebar-actions">
        <Tool label="Saved queries" onClick={() => setDialog({ kind: 'library', section: 'saved' })}><Bookmark size={16} /></Tool>
        <Tool label="SQL history" onClick={() => setDialog({ kind: 'library', section: 'history' })}><History size={17} /></Tool>
        <Tool label="Settings" onClick={() => setDialog({ kind: 'settings' })}><Settings2 size={17} /></Tool>
        <span className="top-divider" />
        <button className="button top-query" onClick={newQuery}><SquareTerminal size={15} /> <span>New query</span><kbd>⌘ T</kbd></button>
      </div>
    </header>
    <div className="workspace">
      {showSidebar && <Explorer profiles={profiles} connections={connections} catalog={catalog} activeConnection={focusId}
        activeObject={active?.kind === 'table' && active.connectionId === focusId ? active.object : undefined}
        onFilter={setFilter} filter={filter} onAdd={openNew}
        onSelect={selectConnection} onManage={profile => { setDialogError(''); setDialog({ kind: 'manage', profile }); }}
        onOpenNamespace={(id, namespace) => void openNamespace(id, namespace)} onOpenObject={openTable} />}
      <main className="main-workspace">
        <div className="tabs" role="tablist" aria-label="Open tabs">
          {tabData.map(tab => {
            const Icon = tab.kind === 'query' ? SquareTerminal : tab.object.kind.includes('view') ? Layers3 : Table2;
            return <div className={`tab ${activeId === tab.id ? 'active' : ''}`} key={tab.id}>
              <button type="button" className="tab-hit" role="tab" id={tabDomId(tab.id)}
                aria-controls={panelDomId(tab.id)} aria-selected={tab.id === activeId} tabIndex={tab.id === activeId ? 0 : -1} title={tabLabel(tab)}
                onClick={() => activate(tab)} onKeyDown={event => {
                  const current = tabData.indexOf(tab);
                  const index = event.key === 'ArrowRight' ? (current + 1) % tabData.length
                    : event.key === 'ArrowLeft' ? (current + tabData.length - 1) % tabData.length
                    : event.key === 'Home' ? 0 : event.key === 'End' ? tabData.length - 1 : -1;
                  if (index >= 0) {
                    event.preventDefault();
                    const next = tabData[index];
                    activate(next);
                    document.getElementById(tabDomId(next.id))?.focus();
                  }
                }}><Icon size={15} /><span>{tabLabel(tab)}</span></button>
              <Tool label={busyTabs[tab.id] ? tab.kind === 'table' ? 'Saving row change' : 'Query running' : `Close ${tabLabel(tab)}`}
                disabled={!!busyTabs[tab.id]} onClick={() => closeTab(tab.id)}>
                {busyTabs[tab.id] ? <LoaderCircle size={12} className="spin" /> : <X size={13} />}
              </Tool>
            </div>;
          })}
          <Tool className="tab-plus" label="Open SQL editor" onClick={newQuery}><Plus size={17} /></Tool>
        </div>
        {loadError && <ErrorNotice>{loadError}</ErrorNotice>}
        {!active && (profiles.length ? <Empty icon={<Database size={26} />} title="Open a table"
          description="Select a connection in the explorer and open a table or view.">
          {!showSidebar && <button className="button primary" onClick={() => setShowSidebar(true)}><PanelLeft size={16} /> Show explorer</button>}
        </Empty> : <Empty icon={<Database size={26} />} title="Connect a database"
          description="Browse PostgreSQL, MySQL, BigQuery, or SQLite.">
          <button className="button primary" onClick={openNew}><Plus size={16} /> New connection</button>
        </Empty>)}
        {tabData.map(tab => {
          const profile = profiles.find(profile => profile.id === tab.connectionId);
          if (!profile) return null;
          const online = connections[tab.connectionId]?.phase === 'online';
          const onBusy = (busy: boolean) => setBusyTabs(current => ({ ...current, [tab.id]: busy }));
          if (tab.kind === 'table') return <TablePane key={tab.id} tab={tab} active={activeId === tab.id} online={online}
            profile={profile} onConnect={() => void connect(tab.connectionId)} onQuery={object => openQuery(profile, object)} notify={notify} onBusy={onBusy} />;
          return <Suspense key={tab.id} fallback={activeId === tab.id ? <div className="grid-loading"><LoaderCircle size={16} className="spin" /> Opening editor…</div> : null}><QueryPane tab={tab} active={activeId === tab.id} online={online} profile={profile} dark={dark} schema={schema[profile.id] ?? {}}
            onChange={sql => writeQuery(tab, { sql })} onLocation={location => writeQuery(tab, { location })}
            onSave={() => { setSavingTitle(tab.title === 'SQL query' ? '' : tab.title); setDialog({ kind: 'saveQuery', tab }); }}
            onConnect={() => void connect(profile.id)} notify={notify} onBusy={onBusy}
            onRun={sql => {
              if (historyEnabled) setHistory(current => [{ id: makeId(), connectionId: profile.id, title: tab.title, sql, date: Date.now() }, ...current].slice(0, 100));
            }} /></Suspense>;
        })}
      </main>
    </div>
    <footer className="statusbar">
      {pageProfile && connections[pageProfile.id]?.phase === 'connecting' ? <><LoaderCircle size={12} className="spin" /> Connecting {pageProfile.name}…</>
        : pageProfile ? <><Circle size={7} fill="currentColor" className={`connection-dot ${connections[pageProfile.id]?.phase ?? 'offline'}`} /> {pageProfile.name} <span>·</span> {engineNames[pageProfile.engine]}</>
        : <><Circle size={7} fill="currentColor" className="connection-dot" /> No active connection</>}
      <div className="spacer" />
      {toast ? <span className="toast-text" role="status">{toast}</span> : <span>{onlineCount} {onlineCount === 1 ? 'active connection' : 'active connections'}</span>}
    </footer>
    {dialog?.kind === 'connection' && <ConnectionDialog key={dialog.profile?.id || 'new'} profile={dialog.profile} existing={dialog.existing} onClose={closeDialog} onSave={profileSaved} />}
    {dialog?.kind === 'manage' && <Dialog title={dialog.profile.name} onClose={closeDialog} busy={dialogBusy}>
      <div className="dialog-body manage-body">
        <div className="notice"><EngineIcon engine={dialog.profile.engine} /><div>{engineNames[dialog.profile.engine]} · {environmentNames[dialog.profile.environment]}</div></div>
        {dialogError && <ErrorNotice>{dialogError}</ErrorNotice>}
        <button className="manage-action" disabled={dialogBusy || managedBusy} onClick={() => setDialog({ kind: 'connection', profile: dialog.profile, existing: true })}>Edit connection <ChevronRight size={16} /></button>
        <button className="manage-action" disabled={dialogBusy} onClick={() => setDialog({ kind: 'connection', existing: false,
          profile: { ...dialog.profile, id: makeId(), name: `${dialog.profile.name} (copy)`, favorite: false } })}>Duplicate profile <ChevronRight size={16} /></button>
        {connections[dialog.profile.id]?.phase === 'online' && <button className="manage-action" disabled={dialogBusy || managedBusy} onClick={() => {
          const { id } = dialog.profile;
          setDialogBusy(true);
          void api.disconnect(id).then(() => { clearConnection(id); closeDialog(); }, error => {
            if (errorCode(error) === 'afterDisconnect') clearConnection(id);
            setDialogError(errorMessage(error));
          }).finally(() => setDialogBusy(false));
        }}>{dialogBusy ? 'Disconnecting…' : 'Disconnect'} {dialogBusy
          ? <LoaderCircle size={16} className="spin" /> : <ChevronRight size={16} />}</button>}
        <button className="manage-action destructive" disabled={dialogBusy || managedBusy} onClick={() => setDialog({ kind: 'delete', profile: dialog.profile })}>Delete profile <ChevronRight size={16} /></button>
      </div>
    </Dialog>}
    {dialog?.kind === 'delete' && <Dialog title="Delete connection" onClose={closeDialog} busy={dialogBusy}>
      <div className="dialog-body"><p>{dialog.profile.engine === 'sqlite'
        ? <>This will delete the “{dialog.profile.name}” profile and its local queries.</>
        : <>This will delete the “{dialog.profile.name}” profile, its Keychain password, and its local queries.</>}</p>{dialogError && <ErrorNotice>{dialogError}</ErrorNotice>}</div>
      <div className="dialog-footer"><div className="spacer" /><button className="button text" onClick={closeDialog} disabled={dialogBusy}>Cancel</button>
        <button className="button danger-button" disabled={dialogBusy} onClick={() => void deleteProfile(dialog.profile)}>Delete profile</button></div>
    </Dialog>}
    {dialog?.kind === 'settings' && <Dialog title="Settings" onClose={closeDialog}>
      <div className="dialog-body settings-body">
        <label>Theme<select value={theme} onChange={event => setTheme(event.target.value as typeof theme)}>
          <option value="system">System</option><option value="light">Light</option><option value="dark">Dark</option>
        </select></label>
        <div className="settings-history"><label className="check"><input type="checkbox" checked={historyEnabled} onChange={event => setHistoryEnabled(event.target.checked)} /> Keep local SQL history</label>
          <button className="button text" disabled={!history.length} onClick={() => { setHistory([]); notify('History cleared.'); }}>Clear history</button></div>
      </div>
    </Dialog>}
    {dialog?.kind === 'saveQuery' && <Dialog title="Save query" onClose={closeDialog}>
      <form onSubmit={event => {
        event.preventDefault();
        const title = savingTitle.trim();
        if (!title) return;
        const { tab } = dialog;
        setSaved(current => [{ id: tab.id, connectionId: tab.connectionId, title, sql: tab.sql, date: Date.now() }, ...current.filter(item => item.id !== tab.id)]);
        writeQuery(tab, { title });
        closeDialog();
        notify('Query saved.');
      }}>
        <div className="dialog-body"><label>Name<input autoFocus required value={savingTitle} onChange={event => setSavingTitle(event.target.value)} placeholder="Query name" /></label></div>
        <div className="dialog-footer"><div className="spacer" /><button type="button" className="button text" onClick={closeDialog}>Cancel</button><button type="submit" className="button primary" disabled={!savingTitle.trim()}>Save query</button></div>
      </form>
    </Dialog>}
    {dialog?.kind === 'library' && <Dialog title={dialog.section === 'history' ? 'SQL history' : 'Saved queries'} onClose={closeDialog} className="library-dialog">
      <div className="dialog-body">
        {!shownRecords.length ? <Empty icon={dialog.section === 'history' ? <History size={22} /> : <Bookmark size={22} />}
          title={dialog.section === 'history' ? 'No query history yet' : 'No saved queries yet'} />
          : <ul className="record-list">{shownRecords.map(record => {
            const profile = profiles.find(profile => profile.id === record.connectionId);
            return <li key={record.id}>
              <button className="record" disabled={!profile} onClick={() => {
                if (profile) { openQuery(profile, undefined, record); closeDialog(); }
              }}><strong>{record.title}</strong><code>{record.sql}</code>
                <small>{profile?.name} · {new Date(record.date).toLocaleString('en-US')}</small></button>
              {dialog.section === 'saved' && <Tool label={`Remove ${record.title}`} onClick={() => setSaved(current => current.filter(query => query.id !== record.id))}><X size={15} /></Tool>}
            </li>;
          })}</ul>}
      </div>
    </Dialog>}
  </div>;
}
