import { useEffect, useState } from 'react';
import { api, isMobileApp, message, type AccountView, type ArchiveChecked, type ArchiveDone, type ArchiveInfo, type Progress, type Restored } from '../api';
import { Cut } from '../ui';

const bytes = (n: number) => (n < 1024 * 1024 ? `${Math.max(1, Math.round(n / 1024))} КБ` : n < 1024 ** 3 ? `${Math.round(n / 1024 / 1024)} МБ` : `${(n / 1024 ** 3).toFixed(1).replace('.', ',')} ГБ`);
const day = (ts: number) => new Date(ts * 1000).toLocaleDateString('ru-RU', { day: 'numeric', month: 'long', year: 'numeric' });
const many = (n: number, one: string, few: string, lots: string) => {
  const d = n % 10;
  const h = n % 100;
  return `${n.toLocaleString('ru-RU')} ${d === 1 && h !== 11 ? one : d >= 2 && d <= 4 && (h < 12 || h > 14) ? few : lots}`;
};
const letters = (n: number) => many(n, 'письмо', 'письма', 'писем');

/** Что делаем с выбранным архивом. */
type Picked = { path: string; mode: 'check' | 'restore'; password: string; needPassword: boolean; info?: ArchiveInfo; checked?: ArchiveChecked; restored?: Restored; target?: string };

/** Настройки → «Архив ящиков»: все письма ящика — в файл ZIP, проверка архива и восстановление писем в ящик. */
export default function ArchiveSection({ toast, synced }: { toast: (text: string) => void; synced: number }) {
  const [list, setList] = useState<AccountView[]>([]);
  const [making, setMaking] = useState<string | null>(null);
  const [password, setPassword] = useState('');
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<Progress | null>(null);
  const [done, setDone] = useState<ArchiveDone | null>(null);
  const [picked, setPicked] = useState<Picked | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api.accounts().then(setList, () => undefined);
  }, [synced]);

  useEffect(() => {
    let off: (() => void) | undefined;
    api.onArchive(setProgress).then((f) => (off = f));
    return () => off?.();
  }, []);

  const make = (account: string) => {
    setBusy(true);
    setError(null);
    setDone(null);
    setProgress(null);
    api
      .archiveMake(account, password)
      .then((d) => {
        setDone(d);
        setMaking(null);
        setPassword('');
      })
      .catch((e) => setError(message(e)))
      .finally(() => {
        setBusy(false);
        setProgress(null);
      });
  };

  /** Выбрать архив и прочитать опись; с паролем — сначала спросить пароль. */
  const pick = (mode: 'check' | 'restore') => {
    setError(null);
    setDone(null);
    api.archivePick().then((path) => {
      if (!path) return;
      const p: Picked = { path, mode, password: '', needPassword: false };
      setPicked(p);
      open(p);
    }, (e) => setError(message(e)));
  };

  const open = (p: Picked) => {
    setBusy(true);
    setError(null);
    const run = p.mode === 'check' ? api.archiveCheck(p.path, p.password).then((checked) => setPicked({ ...p, checked, needPassword: false })) : api.archiveInfo(p.path, p.password).then((info) => setPicked({ ...p, info, needPassword: false, target: list.find((a) => a.email.toLowerCase() === info.account.toLowerCase())?.id ?? list[0]?.id }));
    run
      .catch((e) => {
        const text = message(e);
        if (/парол/i.test(text)) setPicked({ ...p, needPassword: true });
        setError(p.password || !/парол/i.test(text) ? text : null);
      })
      .finally(() => setBusy(false));
  };

  const restore = (p: Picked) => {
    if (!p.target) return;
    setBusy(true);
    setError(null);
    setProgress(null);
    api
      .archiveRestore(p.target, p.path, p.password)
      .then((restored) => setPicked({ ...p, restored }))
      .catch((e) => setError(message(e)))
      .finally(() => {
        setBusy(false);
        setProgress(null);
      });
  };

  if (isMobileApp)
    return (
      <Cut id="archive" title="Архив ящиков">
        <p className="small muted">Архив всех писем ящика делается и восстанавливается на компьютере: там ему место.</p>
      </Cut>
    );

  return (
    <Cut id="archive" title="Архив ящиков" hint="по кнопке">
      <p className="small muted">
        Все письма всех папок — в один файл ZIP в «Загрузках»: письмо — файл .eml, их открывает любая почтовая программа. Пароль — по желанию: такой архив откроют «Ящик» и 7-Zip.
      </p>
      {list.length === 0 && <p className="small muted">Сначала подключите ящик.</p>}
      {list.map((a) => (
        <div key={a.id} className="stack-s">
          <div className="row">
            <span className="lines">
              <span className="title">{a.email}</span>
              <span className="sub">{a.title}</span>
            </span>
            {making !== a.id && (
              <button type="button" className="link-btn" disabled={busy} onClick={() => setMaking(a.id)}>
                Сделать архив
              </button>
            )}
          </div>
          {making === a.id && (
            <form
              className="key-form"
              onSubmit={(e) => {
                e.preventDefault();
                make(a.id);
              }}
            >
              <label className="field">
                <span>Пароль архива — необязательно</span>
                <input type="password" autoComplete="new-password" value={password} onChange={(e) => setPassword(e.target.value)} disabled={busy} />
              </label>
              <p className="small muted">{password ? 'Пароль не восстановить: без него архив не откроет никто, и «Ящик» тоже.' : 'Без пароля архив читается любым, у кого окажется файл: храните его в надёжном месте.'}</p>
              <div className="key-actions">
                <button type="submit" className="btn primary small" disabled={busy}>
                  {busy ? 'Делаю архив…' : 'Сделать архив'}
                </button>
                <button type="button" className="link-btn" disabled={busy} onClick={() => setMaking(null)}>
                  Отмена
                </button>
              </div>
            </form>
          )}
        </div>
      ))}

      {busy && progress && (
        <p className="small muted" aria-live="polite">
          {progress.folder} — {progress.done.toLocaleString('ru-RU')} из {progress.total.toLocaleString('ru-RU')}
        </p>
      )}
      {done && (
        <div className="letter-images">
          <span className="small">
            Архив готов: {letters(done.letters)}, {many(done.folders, 'папка', 'папки', 'папок')}, {bytes(done.bytes)}.
          </span>
          <button type="button" className="link-btn" onClick={() => api.archiveReveal(done.path).catch((e) => toast(message(e)))}>
            Показать в папке
          </button>
        </div>
      )}

      <div className="key-actions">
        <button type="button" className="btn line small" disabled={busy} onClick={() => pick('check')}>
          Проверить архив…
        </button>
        <button type="button" className="btn line small" disabled={busy || list.length === 0} onClick={() => pick('restore')}>
          Восстановить из архива…
        </button>
      </div>

      {picked && (
        <div className="paircard stack-s">
          <p className="small muted">{picked.path}</p>
          {picked.needPassword && (
            <form
              className="key-form"
              onSubmit={(e) => {
                e.preventDefault();
                open(picked);
              }}
            >
              <label className="field">
                <span>Пароль архива</span>
                <input type="password" autoFocus value={picked.password} onChange={(e) => setPicked({ ...picked, password: e.target.value })} disabled={busy} />
              </label>
              <div className="key-actions">
                <button type="submit" className="btn primary small" disabled={busy || !picked.password}>
                  Открыть
                </button>
              </div>
            </form>
          )}
          {picked.checked &&
            (picked.checked.bad.length === 0 ? (
              <p className="small">
                Все {letters(picked.checked.letters)} на месте и совпадают с описью — архив ящика {picked.checked.account} от {day(picked.checked.made)}.
              </p>
            ) : (
              <p className="small warn-text">
                Не сходятся с описью {many(picked.checked.bad.length, 'файл', 'файла', 'файлов')} из {picked.checked.letters.toLocaleString('ru-RU')}: архив повреждён. Первые: {picked.checked.bad.slice(0, 3).join(', ')}.
              </p>
            ))}
          {picked.info && !picked.restored && (
            <>
              <p className="small">
                Архив ящика {picked.info.account} от {day(picked.info.made)}: {letters(picked.info.letters)}, {many(picked.info.folders, 'папка', 'папки', 'папок')}. Письма вернутся в свои папки; те, что уже есть в ящике, пропускаются — восстанавливать можно повторно.
              </p>
              {list.length > 1 && (
                <label className="field">
                  <span>В ящик</span>
                  <select className="input" value={picked.target} onChange={(e) => setPicked({ ...picked, target: e.target.value })} disabled={busy}>
                    {list.map((a) => (
                      <option key={a.id} value={a.id}>
                        {a.email}
                      </option>
                    ))}
                  </select>
                </label>
              )}
              <div className="key-actions">
                <button type="button" className="btn primary small" disabled={busy || !picked.target} onClick={() => restore(picked)}>
                  {busy ? 'Восстанавливаю…' : 'Восстановить'}
                </button>
                <button type="button" className="link-btn" disabled={busy} onClick={() => setPicked(null)}>
                  Отмена
                </button>
              </div>
            </>
          )}
          {picked.restored && (
            <p className="small">
              Вернул {letters(picked.restored.added)}; {letters(picked.restored.skipped)} уже были в ящике.
            </p>
          )}
        </div>
      )}
      {error && <p className="small warn-text">{error}</p>}
    </Cut>
  );
}
