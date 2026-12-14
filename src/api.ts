import { invoke, isTauri } from '@tauri-apps/api/core';
import type { Browse, DbObject, Estimate, Namespace, Page, Profile, RowChange, SchemaChange, SchemaPreview, Structure } from './model';
import type { Value } from './data';

type AppError = { code?: string; message?: string };

export function errorMessage(failure: unknown) {
  if (typeof failure === 'string') return failure;
  return (failure as AppError | null)?.message || 'Could not complete the operation.';
}

export function errorCode(failure: unknown) {
  return (failure as AppError | null)?.code;
}

function command<T>(name: string, args?: Record<string, unknown>) {
  if (!isTauri()) return Promise.reject({ message: 'Open the Rowlark desktop app to connect to your database.' });
  return invoke<T>(name, args);
}

export const api = {
  loginGoogle: () => command<void>('login_adc'),
  pickSqliteFile: () => command<string | null>('pick_sqlite_file'),
  profiles: () => isTauri() ? command<Profile[]>('profiles') : Promise.resolve([]),
  save: (profile: Profile, password?: string) => command<string | null>('save_profile', { profile, password }),
  remove: (id: string) => command<string | null>('delete_profile', { id }),
  test: (profile: Profile, password?: string) => command<boolean>('test_profile', { profile, password }),
  connect: (id: string) => command<Namespace[]>('connect', { id }),
  disconnect: (id: string) => command<void>('disconnect', { id }),
  objects: (id: string, namespace: Namespace) => command<DbObject[]>('objects', { id, namespace }),
  structure: (id: string, object: DbObject) => command<Structure>('design', { id, object }),
  previewSchema: (id: string, object: DbObject, change: SchemaChange) =>
    command<SchemaPreview>('preview_schema', { id, object, change }),
  applySchema: (id: string, object: DbObject, change: SchemaChange, preview: SchemaPreview) =>
    command<void>('apply_schema', { id, object, change, preview, confirmed: true }),
  browse: (id: string, object: DbObject, options: Browse) => command<Page>('browse', { id, object, options }),
  mutateRow: (id: string, object: DbObject, key: string[], change: RowChange, confirmed: boolean) =>
    command<void>('mutate_row', { id, object, key, change, confirmed }),
  run: (id: string, operationId: string, sql: string, location: string | undefined, confirmed: boolean) =>
    command<Page>('run', { id, operationId, sql, location, confirmed }),
  cancel: (operationId: string) => command<void>('cancel', { operationId }),
  estimate: (id: string, sql: string, location?: string) => command<Estimate>('estimate', { id, sql, location }),
  export: (format: 'csv' | 'json', name: string, columns: string[], rows: Value[][]) =>
    command<boolean>('export_data', { format, name, columns, rows }),
  copy: (content: string) => isTauri() ? command<void>('copy_text', { content }) : navigator.clipboard.writeText(content),
};
