export type Value = string | number | boolean | null | Value[] | { [key: string]: Value };

export function displayCell(value: Value | undefined): string {
  if (value == null) return 'NULL';
  return typeof value === 'object' ? JSON.stringify(value) : String(value);
}

export function nextPageOffset(offset: number, rowCount: number) {
  return offset + rowCount;
}

export function bytesLabel(value: string) {
  const size = Number(value);
  if (!Number.isFinite(size) || size < 1024) return `${value} B`;
  const power = Math.min(Math.floor(Math.log(size) / Math.log(1024)), 4);
  return `${new Intl.NumberFormat('en-US', { maximumFractionDigits: 2 }).format(size / 1024 ** power)} ${['B', 'KiB', 'MiB', 'GiB', 'TiB'][power]}`;
}
