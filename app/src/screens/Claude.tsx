import { useEffect, useState } from 'react';
import { api, isMobileApp, message, type ClaudeStatus } from '../api';
import { Cut } from '../ui';

const time = (ts: number) => new Date(ts * 1000).toLocaleString('ru-RU', { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });

/** Настройки → «Claude»: коннектор для приложения Claude на компьютере — искать и читать письма, готовить черновики. */
export default function ClaudeSection({ toast, synced }: { toast: (text: string) => void; synced: number }) {
  const [c, setC] = useState<ClaudeStatus | null>(null);
  // Журнал хранится на этом компьютере: сначала последние 10, дальше — «Показать ещё».
  const [shown, setShown] = useState(10);
  const [ended, setEnded] = useState(false);

  useEffect(() => {
    api.claudeStatus().then(setC, () => undefined);
  }, [synced]);

  // Новое обращение Claude — сразу в «Что делал Claude».
  useEffect(() => {
    let off: (() => void) | undefined;
    api.onClaude((a) => setC((s) => s && { ...s, actions: [a, ...s.actions] })).then((f) => (off = f));
    return () => off?.();
  }, []);

  const set = (on: boolean, write: boolean, boxes: string[]) => api.claudeSet(on, write, boxes).then(setC, (e) => toast(message(e)));
  const visible = c?.boxes.filter((b) => b.visible).map((b) => b.account) ?? [];

  if (isMobileApp || (c && !c.desktop))
    return (
      <Cut id="claude" title="Claude">
        <p className="small muted">Подключение для приложения Claude — на компьютере: там Claude может искать и читать письма «Ящика» и готовить черновики.</p>
      </Cut>
    );

  return (
    <Cut id="claude" title="Claude" hint={c ? (c.on ? 'подключён' : 'выключен') : undefined}>
      <p className="small muted">Приложение Claude на этом компьютере может искать и читать письма и готовить черновики. Отправлять и удалять письма Claude не может — черновик отправите вы.</p>
      <label className="cloud-check">
        <input type="checkbox" role="switch" aria-label="Подключение для Claude" checked={c?.on ?? false} disabled={!c} onChange={(e) => c && set(e.target.checked, c.write, visible)} />
        <span className="row-label">
          <span>Подключение для Claude</span>
          <span className="small muted">Поиск, письма, переписка — только ящиков, отмеченных ниже. Если «Ящик» заблокирован, Claude попросит войти.</span>
        </span>
      </label>
      {c?.on && (
        <>
          <label className="cloud-check">
            <input type="checkbox" role="switch" aria-label="Разрешить черновики" checked={c.write} onChange={(e) => set(true, e.target.checked, visible)} />
            <span className="row-label">
              <span>Разрешить черновики</span>
              <span className="small muted">Claude кладёт письмо в «Черновики», вы проверяете и отправляете сами.</span>
            </span>
          </label>
          <p className="small muted">Какие ящики видит Claude:</p>
          {c.boxes.map((b) => (
            <label key={b.account} className="cloud-check">
              <input type="checkbox" checked={b.visible} onChange={(e) => set(true, c.write, e.target.checked ? [...visible, b.account] : visible.filter((v) => v !== b.account))} />
              <span className="row-label">
                <span>{b.email}</span>
              </span>
            </label>
          ))}
          <div className="key-actions">
            <button type="button" className="btn line small" onClick={() => api.claudeBundle().then((path) => toast(`Сохранено: ${path} — откройте файл, приложение Claude установит расширение`), (e) => toast(message(e)))}>
              Сохранить расширение для Claude
            </button>
          </div>
          <p className="small muted">Расширение открывают двойным щелчком: приложение Claude спросит, установить ли его. «Ящик» при этом должен быть запущен — хоть значком в трее.</p>
          {c.actions.length > 0 && (
            <div className="stack-s">
              <p className="small muted">Что делал Claude (журнал хранится на этом компьютере, последние 500 обращений):</p>
              <div className="folder-list">
                {c.actions.slice(0, shown).map((a) => (
                  <div key={a.id} className="row">
                    <span className="small">{a.text}</span>
                    <span className="small muted">{time(a.at)}</span>
                  </div>
                ))}
              </div>
              <div className="key-actions">
                {!ended && (
                  <button
                    type="button"
                    className="link-btn"
                    onClick={() => {
                      const have = c.actions.length;
                      if (shown < have) return setShown(shown + 20);
                      const last = c.actions[have - 1];
                      api.claudeLog(last.id).then((more) => {
                        if (more.length === 0) return setEnded(true);
                        setC({ ...c, actions: [...c.actions, ...more] });
                        setShown(shown + 20);
                      }, (e) => toast(message(e)));
                    }}
                  >
                    Показать ещё
                  </button>
                )}
                <button
                  type="button"
                  className="link-btn warn-text"
                  onClick={() =>
                    api.claudeLogClear().then(() => {
                      setC({ ...c, actions: [] });
                      toast('Журнал очищен');
                    }, (e) => toast(message(e)))
                  }
                >
                  Очистить журнал
                </button>
              </div>
            </div>
          )}
        </>
      )}
    </Cut>
  );
}
