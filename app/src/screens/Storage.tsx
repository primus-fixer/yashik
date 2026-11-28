import { useEffect, useState } from 'react';
import { api, message, type Keep, type Storage } from '../api';
import { Cut, Seg } from '../ui';

const KEEP: [Keep, string][] = [
  ['month', 'Месяц'],
  ['half', 'Полгода'],
  ['year', 'Год'],
  ['all', 'Всё'],
];

/** Байты — по-человечески: «48 МБ», «1,2 ГБ». */
const bytes = (n: number) => {
  if (n < 1024 * 1024) return `${Math.max(1, Math.round(n / 1024))} КБ`;
  if (n < 1024 * 1024 * 1024) return `${Math.round(n / 1024 / 1024)} МБ`;
  return `${(n / 1024 / 1024 / 1024).toFixed(1).replace('.', ',')} ГБ`;
};

/** Место на устройстве: сколько писем хранить целиком (у каждого устройства своя настройка) и сколько это занимает. */
export default function StorageSection({ toast, synced }: { toast: (text: string) => void; synced: number }) {
  const [s, setS] = useState<Storage | null>(null);

  useEffect(() => {
    api.storageGet().then(setS, (e) => toast(message(e)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [synced]);

  const set = (keep: Keep) =>
    api.storageSet(keep).then(
      () => s && setS({ ...s, keep }),
      (e) => toast(message(e)),
    );

  return (
    <Cut id="storage" title="Место на устройстве" hint={s ? bytes(s.db_bytes) : undefined}>
      <span className="small muted">Письма целиком хранятся за</span>
      <Seg cols small label="Письма целиком хранятся за" value={s?.keep ?? 'month'} options={KEEP} onChange={set} />
      <p className="small muted">
        Заголовки всех писем есть на устройстве всегда. Письма целиком — чтобы читать без сети и искать по тексту; более старые и письма больше 10 МБ загрузятся, когда их откроют. Отмеченные «важное» хранятся всегда.
      </p>
      {s && (
        <p className="small muted">
          Писем на устройстве: {s.letters.toLocaleString('ru-RU')}, из них целиком — {s.bodies.toLocaleString('ru-RU')} ({bytes(s.body_bytes)}). Вся база — {bytes(s.db_bytes)}.
        </p>
      )}
    </Cut>
  );
}
