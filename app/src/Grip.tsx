import { useRef, type KeyboardEvent, type PointerEvent } from 'react';

type Props = {
  /** Что меняет — для чтения с экрана и подсказки. */
  label: string;
  /** CSS-переменная на `.app`, которая задаёт ширину колонки. */
  cssVar: string;
  /** Ширина, которую выбрали (точки); null — по умолчанию. */
  value: number | null;
  /** Ширина колонки сейчас, на экране. */
  measure: () => number;
  min: number;
  /** Сколько можно — зависит от окна: остальным колонкам нужно место. */
  max: () => number;
  /** Новая ширина; null — вернуть как было по умолчанию. */
  onSet: (px: number | null) => void;
};

/**
 * Граница колонок, которую можно тянуть мышью или пальцем: ширина меняется сразу, запоминается, когда отпустили.
 * Двойной щелчок — ширина по умолчанию. С клавиатуры: стрелки влево и вправо (с Shift — шагом крупнее),
 * Home и End — меньше и больше некуда, Enter — по умолчанию.
 */
export default function Grip({ label, cssVar, value, measure, min, max, onSet }: Props) {
  const drag = useRef<{ x: number; width: number; app: HTMLElement; was: string } | null>(null);
  const clamp = (px: number) => Math.round(Math.min(Math.max(px, min), Math.max(min, max())));
  const end = (el: HTMLElement) => {
    el.classList.remove('dragging');
    document.body.classList.remove('resizing');
  };
  const down = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    const app = e.currentTarget.closest<HTMLElement>('.app');
    if (!app) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    e.currentTarget.classList.add('dragging');
    document.body.classList.add('resizing');
    drag.current = { x: e.clientX, width: measure(), app, was: app.style.getPropertyValue(cssVar) };
  };
  const move = (e: PointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (d) d.app.style.setProperty(cssVar, `${clamp(d.width + e.clientX - d.x)}px`);
  };
  const up = (e: PointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d) return;
    drag.current = null;
    end(e.currentTarget);
    // Просто нажали, не сдвинув, — ширина как была.
    if (Math.abs(e.clientX - d.x) < 2) return restore(d);
    onSet(clamp(d.width + e.clientX - d.x));
  };
  const restore = (d: { app: HTMLElement; was: string }) => {
    if (d.was) d.app.style.setProperty(cssVar, d.was);
    else d.app.style.removeProperty(cssVar);
  };
  // Перетаскивание сорвалось (окно потеряло фокус, касание отменено) — ширина как была.
  const cancel = (e: PointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d) return;
    drag.current = null;
    end(e.currentTarget);
    restore(d);
  };
  const key = (e: KeyboardEvent<HTMLDivElement>) => {
    const step = e.shiftKey ? 64 : 16;
    const now = measure();
    const next = e.key === 'ArrowLeft' ? now - step : e.key === 'ArrowRight' ? now + step : e.key === 'Home' ? min : e.key === 'End' ? max() : null;
    if (e.key === 'Enter') {
      e.preventDefault();
      return onSet(null);
    }
    if (next === null) return;
    e.preventDefault();
    e.stopPropagation();
    onSet(clamp(next));
  };
  return (
    <div
      className="col-grip"
      role="separator"
      aria-orientation="vertical"
      aria-label={label}
      aria-valuenow={value ?? undefined}
      aria-valuemin={min}
      tabIndex={0}
      title={`${label}: потяните. Двойной щелчок — как было`}
      onPointerDown={down}
      onPointerMove={move}
      onPointerUp={up}
      onPointerCancel={cancel}
      onLostPointerCapture={cancel}
      onDoubleClick={() => onSet(null)}
      onKeyDown={key}
    />
  );
}
