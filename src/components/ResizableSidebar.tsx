import { createContext, useContext, useId, useLayoutEffect, useRef, useState, type CSSProperties, type PointerEvent, type ReactNode } from 'react';
import { useStored } from '../useStored';

const sidebars = {
  explorer: { label: 'Explorer', side: 'left', minimum: 175, contentMinimum: 500, share: 0.6 },
  inspector: { label: 'Row inspector', side: 'right', minimum: 160, contentMinimum: 0, share: 0.55 },
  'schema-details': { label: 'Selected definition', side: 'right', minimum: 160, contentMinimum: 0, share: 0.55 },
} as const;
type Sidebar = keyof typeof sidebars;
type Widths = Partial<Record<Sidebar, number>>;

const SidebarWidths = createContext<ReturnType<typeof useStored<Widths>> | null>(null);

export function SidebarWidthProvider({ children }: { children: ReactNode }) {
  const widths = useStored<Widths>('rowlark.sidebar-widths.v1', {});
  return <SidebarWidths.Provider value={widths}>{children}</SidebarWidths.Provider>;
}

export function ResizableSidebar({ name, children }: { name: Sidebar; children: ReactNode }) {
  const preferences = useContext(SidebarWidths);
  const { label, side, minimum, contentMinimum, share } = sidebars[name];
  const id = useId();
  const panel = useRef<HTMLDivElement>(null);
  const drag = useRef<{ pointerId: number; x: number; width: number }>(undefined);
  const [available, setAvailable] = useState(0);
  const [width, setWidth] = useState(0);
  const [draft, setDraft] = useState<number>();
  const saved = preferences?.[0]?.[name];
  const preferred = draft ?? (Number.isFinite(saved) ? saved : undefined);
  const maximum = Math.floor(Math.min(640, available * share, Math.max(minimum, available - contentMinimum)));
  const lowerBound = Math.min(minimum, maximum);
  const direction = side === 'left' ? 1 : -1;

  useLayoutEffect(() => {
    const element = panel.current;
    const parent = element?.parentElement;
    if (!element || !parent) return;
    const measure = () => {
      setAvailable(parent.clientWidth);
      setWidth(Math.round(element.getBoundingClientRect().width));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(parent);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  function clamp(value: number) {
    return Math.max(lowerBound, Math.min(maximum, value));
  }

  function save(value: number | undefined) {
    preferences?.[1](current => ({ ...current, [name]: value }));
  }

  function dragWidth(event: PointerEvent<HTMLDivElement>) {
    const start = drag.current;
    if (start?.pointerId === event.pointerId) return clamp(start.width + direction * (event.clientX - start.x));
  }

  function stopDrag(event: PointerEvent<HTMLDivElement>) {
    if (drag.current?.pointerId !== event.pointerId) return;
    drag.current = undefined;
    setDraft(undefined);
  }

  const handle = <div className="sidebar-resizer" role="separator" aria-label={`Resize ${label}`}
    aria-orientation="vertical" aria-controls={id} aria-valuemin={lowerBound} aria-valuemax={maximum}
    aria-valuenow={clamp(width)} tabIndex={0}
    onPointerDown={event => {
      if (!event.isPrimary || event.button !== 0 || drag.current) return;
      event.preventDefault();
      event.currentTarget.focus();
      event.currentTarget.setPointerCapture(event.pointerId);
      drag.current = { pointerId: event.pointerId, x: event.clientX, width };
      setDraft(width);
    }}
    onPointerMove={event => {
      const next = dragWidth(event);
      if (next !== undefined) setDraft(next);
    }}
    onPointerUp={event => {
      const next = dragWidth(event);
      if (next !== undefined && next !== drag.current?.width) save(next);
      stopDrag(event);
    }}
    onLostPointerCapture={stopDrag}
    onDoubleClick={() => save(undefined)}
    onKeyDown={event => {
      const next = event.key === 'ArrowLeft' ? width - direction * 16
        : event.key === 'ArrowRight' ? width + direction * 16
        : event.key === 'Home' ? lowerBound
        : event.key === 'End' ? maximum : undefined;
      if (next === undefined) return;
      event.preventDefault();
      save(clamp(next));
    }} />;

  return <div ref={panel} id={id} className={`resizable-sidebar ${name}-sidebar ${side}${draft !== undefined ? ' resizing' : ''}`}
    style={{
      '--sidebar-width': preferred === undefined ? undefined : `${preferred}px`,
      '--sidebar-min-width': available ? `${lowerBound}px` : undefined,
      '--sidebar-max-width': available ? `${maximum}px` : undefined,
    } as CSSProperties}>
    {side === 'right' && handle}
    {children}
    {side === 'left' && handle}
  </div>;
}
