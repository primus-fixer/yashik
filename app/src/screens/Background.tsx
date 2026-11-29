import { useEffect, useState } from 'react';
import { api, message, type Background, type BgMode } from '../api';
import { Cut, Seg } from '../ui';

/** Что значит каждый режим проверки почты в фоне на телефоне. */
const MODE_HINT: Record<BgMode, string> = {
  open: 'Новые письма — пока «Ящик» открыт или свёрнут недавно. Батарея не тратится.',
  every15:
    'Раз в 15 минут «Ящик» сам проверяет «Входящие» и сообщает о новых письмах. Во сне телефона Android откладывает проверки — бывает, на час-другой.',
  instant:
    '«Ящик» держит связь с почтой и сообщает о письме через несколько секунд. Android требует для этого значок в шторке «Ящик ждёт новые письма» — его можно скрыть в настройках уведомлений Android. Связь почти не тратит батарею; если телефон закрывает «Ящик» в фоне, разрешите ему работать без ограничений в настройках батареи.',
};

/** Уведомления о новых письмах и — на компьютере — работа в фоне (значок в трее). У каждого устройства свои. */
export default function BackgroundSection({ toast }: { toast: (text: string) => void }) {
  const [b, setB] = useState<Background | null>(null);

  useEffect(() => {
    api.backgroundGet().then(setB, (e) => toast(message(e)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const set = (change: { notify?: boolean; tray?: boolean; autostart?: boolean; mode?: BgMode }) => api.backgroundSet(change).then(setB, (e) => toast(message(e)));

  return (
    <Cut id="background" title="Уведомления" hint={b ? (b.notify ? 'включены' : 'выключены') : undefined}>
      <label className="cloud-check">
        <input type="checkbox" role="switch" aria-label="О новых письмах" checked={b?.notify ?? true} disabled={!b} onChange={(e) => set({ notify: e.target.checked })} />
        <span className="row-label">
          <span>О новых письмах</span>
          <span className="small muted">
            Когда «Ящик» не на экране: от кого письмо и тема. Яндекс, Gmail, Mail.ru и большинство серверов сообщают о новом письме сразу — уведомление приходит через несколько секунд. Пока «Ящик» заблокирован PIN-кодом, почта проверяется, а в уведомлении — только «Новое письмо», без отправителя и темы.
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
      {b?.mode != null && (
        <div className="stack-s">
          <span className="label">Проверять почту, когда «Ящик» закрыт</span>
          <Seg
            cols
            small
            label="Проверять почту, когда «Ящик» закрыт"
            value={b.mode}
            options={[
              ['open', 'Нет'],
              ['every15', 'Раз в 15 минут'],
              ['instant', 'Сразу'],
            ]}
            onChange={(mode: BgMode) => set({ mode })}
          />
          <p className="small muted">{MODE_HINT[b.mode]}</p>
        </div>
      )}
    </Cut>
  );
}
