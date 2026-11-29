import { useEffect, useState } from 'react';

/** Время по-русски: «сегодня в 18:00», «завтра в 09:00», «1 декабря в 09:00». */
export function whenText(ts: number): string {
  const d = new Date(ts * 1000);
  const now = new Date();
  const time = d.toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit' });
  const tomorrow = new Date(now);
  tomorrow.setDate(now.getDate() + 1);
  if (d.toDateString() === now.toDateString()) return `сегодня в ${time}`;
  if (d.toDateString() === tomorrow.toDateString()) return `завтра в ${time}`;
  const day = d.toLocaleDateString('ru-RU', { day: 'numeric', month: 'long', ...(d.getFullYear() === now.getFullYear() ? {} : { year: 'numeric' }) });
  return `${day} в ${time}`;
}

/** Готовые сроки: вечером (если ещё не вечер), завтра утром, в понедельник, через неделю. */
function presets(): [string, number][] {
  const now = new Date();
  const at = (d: Date, h: number) => {
    const x = new Date(d);
    x.setHours(h, 0, 0, 0);
    return Math.floor(x.getTime() / 1000);
  };
  const plus = (days: number) => {
    const x = new Date(now);
    x.setDate(now.getDate() + days);
    return x;
  };
  const out: [string, number][] = [];
  if (now.getHours() < 17) out.push(['Сегодня вечером', at(now, 18)]);
  out.push(['Завтра утром', at(plus(1), 9)]);
  const toMonday = (8 - now.getDay()) % 7 || 7;
  if (toMonday > 1) out.push(['В понедельник утром', at(plus(toMonday), 9)]);
  out.push(['Через неделю', at(plus(7), 9)]);
  return out;
}

/** Строка для поля «дата и время»: 2026-12-01T09:00 в местном времени. */
const local = (ts: number) => {
  const d = new Date(ts * 1000);
  const p = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}`;
};

/** Выбор срока: готовые варианты и своё время. */
export default function When({ title, onPick, onCancel, busy }: { title: string; onPick: (ts: number) => void; onCancel: () => void; busy?: boolean }) {
  const list = presets();
  const [custom, setCustom] = useState(local(list[0][1]));
  // Esc — как «Отмена».
  useEffect(() => {
    const key = (e: KeyboardEvent) => e.key === 'Escape' && !busy && onCancel();
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  }, [busy, onCancel]);
  const customTs = Math.floor(new Date(custom).getTime() / 1000);
  return (
    <div className="paircard stack-s when" role="group" aria-label={title}>
      <p className="small">{title}</p>
      <div className="when-list">
        {list.map(([label, ts]) => (
          <button key={label} type="button" className="when-item" disabled={busy} onClick={() => onPick(ts)}>
            <span>{label}</span>
            <span className="muted">{whenText(ts)}</span>
          </button>
        ))}
      </div>
      <label className="field">
        <span>Своё время</span>
        <input className="input" type="datetime-local" value={custom} min={local(Math.floor(Date.now() / 1000))} onChange={(e) => setCustom(e.target.value)} disabled={busy} />
      </label>
      <div className="key-actions">
        <button type="button" className="btn primary small" disabled={busy || !custom || !(customTs > Date.now() / 1000)} onClick={() => onPick(customTs)}>
          {customTs > Date.now() / 1000 ? `На ${whenText(customTs)}` : 'Выберите время в будущем'}
        </button>
        <button type="button" className="link-btn" disabled={busy} onClick={onCancel}>
          Отмена
        </button>
      </div>
    </div>
  );
}
