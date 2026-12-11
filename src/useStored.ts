import { useEffect, useState } from 'react';

export function useStored<T>(key: string, initial: T) {
  const [value, setValue] = useState<T>(() => {
    try {
      const current = localStorage.getItem(key);
      return current === null ? initial : JSON.parse(current) as T;
    } catch { return initial; }
  });
  useEffect(() => {
    try { localStorage.setItem(key, JSON.stringify(value)); }
    catch { /* The workspace remains usable if local storage is unavailable. */ }
  }, [key, value]);
  return [value, setValue] as const;
}
