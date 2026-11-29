import { useEffect, useState } from 'react';
import { api, message, type Background } from '../api';
import { Cut } from '../ui';

/** Уведомления о новых письмах и — на компьютере — работа в фоне (значок в трее). У каждого устройства свои. */
export default function BackgroundSection({ toast }: { toast: (text: string) => void }) {
  const [b, setB] = useState<Background | null>(null);

  useEffect(() => {
    api.backgroundGet().then(setB, (e) => toast(message(e)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const set = (change: { notify?: boolean; tray?: boolean; autostart?: boolean }) => api.backgroundSet(change).then(setB, (e) => toast(message(e)));

  return (
    <Cut id="background" title="Уведомления" hint={b ? (b.notify ? 'включены' : 'выключены') : undefined}>
      <label className="cloud-check">
        <input type="checkbox" role="switch" aria-label="О новых письмах" checked={b?.notify ?? true} disabled={!b} onChange={(e) => set({ notify: e.target.checked })} />
        <span className="row-label">
          <span>О новых письмах</span>
          <span className="small muted">
            Когда «Ящик» не на экране: от кого письмо и тема. Яндекс, Gmail, Mail.ru и большинство серверов сообщают о новом письме сразу — уведомление приходит через несколько секунд.
          </span>
        </span>
      </label>
      {b?.tray != null && (
        <label className="cloud-check">
          <input type="checkbox" role="switch" aria-label="Работать в фоне" checked={b.tray} onChange={(e) => set({ tray: e.target.checked })} />
          <span className="row-label">
            <span>Работать в фоне</span>
            <span className="small muted">Закрытое окно остаётся значком рядом с часами: почта проверяется, уведомления приходят. Выйти — из меню значка.</span>
          </span>
        </label>
      )}
      {b?.autostart != null && b.tray && (
        <label className="cloud-check">
          <input type="checkbox" role="switch" aria-label="Запускаться вместе с компьютером" checked={b.autostart} onChange={(e) => set({ autostart: e.target.checked })} />
          <span className="row-label">
            <span>Запускаться вместе с компьютером</span>
            <span className="small muted">Сразу значком в трее, без окна: почта проверяется с самого включения.</span>
          </span>
        </label>
      )}
      {b?.tray == null && <p className="small muted">На телефоне уведомления приходят, пока «Ящик» открыт или работает свёрнутым; мгновенные уведомления в фоне — в следующей версии.</p>}
    </Cut>
  );
}
