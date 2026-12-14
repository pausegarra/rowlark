import type { Value } from './data';

export type Engine = 'postgres' | 'mysql' | 'bigquery' | 'sqlite';
export type Tls = 'disabled' | 'preferred' | 'required' | 'verified';
export type Environment = 'local' | 'development' | 'staging' | 'production';

export type Ssh = { host: string; port: number; user: string; identityFile: string };
export type ConnectionHooks = { beforeConnect: string; afterDisconnect: string; keepRunning: boolean };
export type Profile = {
  id: string;
  name: string;
  engine: Engine;
  environment: Environment;
  favorite: boolean;
  host: string;
  port: number;
  database: string;
  user: string;
  tls: Tls;
  caFile: string;
  ssh: Ssh | null;
  project: string;
  billingProject: string;
  location: string;
  maxBytesBilled: string;
  sqlitePath?: string;
  hooks?: ConnectionHooks;
};

export const engineNames: Record<Engine, string> = { postgres: 'PostgreSQL', mysql: 'MySQL', bigquery: 'BigQuery', sqlite: 'SQLite' };

export const fileName = (path: string) => path.slice(path.lastIndexOf('/') + 1);

export const environmentNames: Record<Environment, string> = {
  local: 'Local', development: 'Development', staging: 'Staging', production: 'Production',
};

export function makeId() {
  if (typeof crypto.randomUUID === 'function') return crypto.randomUUID();
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 15) | 64;
  bytes[8] = (bytes[8] & 63) | 128;
  const hex = Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('');
  return [hex.slice(0, 8), hex.slice(8, 12), hex.slice(12, 16), hex.slice(16, 20), hex.slice(20)].join('-');
}

export function newProfile(engine: Engine = 'postgres'): Profile {
  return {
    id: makeId(), name: '', engine, environment: 'local', favorite: false,
    host: 'localhost', port: engine === 'mysql' ? 3306 : 5432,
    database: engine === 'postgres' ? 'postgres' : '',
    user: engine === 'mysql' ? 'root' : 'postgres',
    tls: 'preferred', caFile: '', ssh: null,
    project: '', billingProject: '', location: 'EU', maxBytesBilled: '',
  };
}

export type Namespace = { name: string; location?: string | null };
export type DbObject = { namespace: string; name: string; kind: string; location?: string | null };
export type Column = { name: string; type: string; nullable: boolean; primary: boolean; description?: string | null };
export type DesignColumn = Column & { defaultSql?: string | null; definition?: string | null; extra?: string | null };
export type DesignItem = { id: string; name: string; kind: string; definition: string; editable: boolean; owner?: string };
export type Structure = { columns: DesignColumn[]; indexes: DesignItem[]; constraints: DesignItem[];
  description?: string | null; indexError?: string | null; editable: boolean; revision: string };
export type SchemaSection = 'columns' | 'indexes' | 'constraints';
export type ColumnSettings = { dataType: string; nullable: boolean; defaultSql: string; description: string; extra: string; usingSql: string };
export type SchemaChange = { section: SchemaSection; original?: string; name: string; definition?: string; kind?: string; drop?: boolean; column?: ColumnSettings; revision: string };
export type SchemaPreview = { statements: string[]; revision: string };
export type Page = {
  columns: Column[];
  rows: Value[][];
  rowWrites?: { columns: string[]; keys: (string[] | null)[]; values: (string | null)[][] };
  hasMore: boolean;
  total?: number | null;
  affected?: number | null;
  elapsedMs: number;
  bytesProcessed?: string | null;
  bytesBilled?: string | null;
  jobId?: string | null;
};
export type RowChange = { kind: 'update'; column: string; value: string | null } | { kind: 'delete' };
export type Browse = { offset: number; sort?: string; descending: boolean; filterColumn?: string; filterValue?: string };
export type Estimate = { bytes: string | null; exceedsLimit: boolean };
export type TableTab = { kind: 'table'; id: string; connectionId: string; object: DbObject };
export type QueryTab = { kind: 'query'; id: string; connectionId: string; title: string; sql: string; location?: string };
export type Tab = TableTab | QueryTab;
export type QueryRecord = { id: string; connectionId: string; sql: string; title: string; date: number };
export type ConnectionState = { phase: 'connecting' | 'online' | 'error'; namespaces?: Namespace[]; message?: string };

export const tabDomId = (id: string) => `rowlark-tab-${encodeURIComponent(id)}`;
export const panelDomId = (id: string) => `rowlark-panel-${encodeURIComponent(id)}`;

export const objectKey = (id: string, object: DbObject) => JSON.stringify([id, object.namespace, object.name]);
export const namespaceKey = (id: string, namespace: string) => JSON.stringify([id, namespace]);

export function objectSql(profile: Profile, object: DbObject) {
  const quote = (part: string, char: string) => char + part.replaceAll(char, char + char) + char;
  if (profile.engine === 'bigquery') {
    // BigQuery escapes backticks with a backslash inside quoted identifiers.
    const path = [profile.project, object.namespace, object.name].join('.').replaceAll('`', '\\`');
    return `SELECT *\nFROM \`${path}\`\nLIMIT 100;`;
  }
  const char = profile.engine === 'mysql' ? '`' : '"';
  return `SELECT *\nFROM ${quote(object.namespace, char)}.${quote(object.name, char)}\nLIMIT 100;`;
}
