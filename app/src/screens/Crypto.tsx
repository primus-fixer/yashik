import { useEffect, useState } from 'react';
import { api, isMobileApp, message, type CryptStatus } from '../api';
import { Cut } from '../ui';

const day = (ts: number) => new Date(ts * 1000).toLocaleDateString('ru-RU', { day: 'numeric', month: 'long', year: 'numeric' });

/** Отпечаток коротко: последние четыре группы. */
const short = (fingerprint: string) => fingerprint.split(/\s+/).filter(Boolean).slice(-4).join(' ');

type Mode = { account: string; kind: 'import' | 'secret' | 'delete' } | null;

/** Шифрование OpenPGP: свой ключ у каждого ящика и ключи собеседников из их писем (Autocrypt). */
export default function CryptoSection({ toast, synced, accounts }: { toast: (text: string) => void; synced: number; accounts: number }) {
  const [st, setSt] = useState<CryptStatus | null>(null);
  const [mode, setMode] = useState<Mode>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [path, setPath] = useState<string | null>(null);
  const [text, setText] = useState('');
  const [password, setPassword] = useState('');
  const [repeat, setRepeat] = useState('');
  const [allPeers, setAllPeers] = useState(false);

  const load = () => api.cryptStatus().then(setSt, (e) => toast(message(e)));
  // Ключи и ящики могли поменяться на другом устройстве; ящик могли подключить или отключить.
  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [synced, accounts]);

  const open = (m: Mode) => {
    setMode(m);
    setError(null);
    setPath(null);
    setText('');
    setPassword('');
    setRepeat('');
  };
  const act = (f: () => Promise<unknown>, done: string | ((r: unknown) => string)) => {
    setBusy(true);
    setError(null);
    f()
      .then((r) => {
        toast(typeof done === 'string' ? done : done(r));
        setMode(null);
        return load();
      })
      .catch((e) => setError(message(e)))
      .finally(() => setBusy(false));
  };

  const withKeys = st?.boxes.filter((b) => b.key).length ?? 0;
  const peers = st?.peers ?? [];
  const shownPeers = allPeers ? peers : peers.slice(0, 8);
  return (
    <Cut id="crypt" title="Шифрование" hint={st ? (withKeys ? `ключей: ${withKeys}` : 'нет ключей') : undefined}>
      <p className="small muted">
        Зашифрованное письмо прочитают только получатели — ни почтовый сервис, ни кто-то по дороге. Свой открытый ключ «Ящик» кладёт в каждое ваше письмо (Autocrypt), а ключи собеседников берёт из их
        писем: шифрование становится доступным само, когда обе стороны его умеют, — Thunderbird, Delta Chat, K-9 Mail, FairEmail.
      </p>
      {st?.boxes.length === 0 && <p className="small muted">Ключи появятся у ящиков, когда вы их подключите.</p>}
      {st?.boxes.map((b) => (
        <div key={b.account} className="key-box stack-s">
          <div className="key-head">
            <span className="row-label">
              <span>{b.email}</span>
              <span className="small muted">{b.key ? `Ключ … ${short(b.key.fingerprint)}, с ${day(b.key.created)}` : 'Ключа нет: письма из этого ящика не шифруются'}</span>
            </span>
          </div>
          {mode?.account !== b.account && (
            <div className="key-actions">
              {b.key ? (
                <>
                  <button type="button" className="btn line small" disabled={busy} onClick={() => act(() => api.cryptExport(b.account, false, ''), (p) => `Открытый ключ сохранён: ${p as string}`)}>
                    Сохранить открытый ключ
                  </button>
                  <button type="button" className="link-btn" disabled={busy} onClick={() => open({ account: b.account, kind: 'secret' })}>
                    Закрытый ключ — для другой программы
                  </button>
                  <button type="button" className="link-btn warn-text" disabled={busy} onClick={() => open({ account: b.account, kind: 'delete' })}>
                    Удалить ключ
                  </button>
                </>
              ) : (
                <>
                  <button type="button" className="btn primary small" disabled={busy} onClick={() => act(() => api.cryptGenerate(b.account), `Ключ для ${b.email} создан`)}>
                    {busy ? 'Создаю…' : 'Создать ключ'}
                  </button>
                  <button type="button" className="btn line small" disabled={busy} onClick={() => open({ account: b.account, kind: 'import' })}>
                    Добавить свой
                  </button>
                </>
              )}
            </div>
          )}
          {mode?.account === b.account && mode.kind === 'import' && (
            <form
              className="stack-s key-form"
              onSubmit={(e) => {
                e.preventDefault();
                act(() => api.cryptImport(b.account, path, path ? null : text, password), `Ключ для ${b.email} добавлен`);
              }}
            >
              <p className="small muted">Закрытый ключ из GnuPG, Thunderbird или другой программы — файлом .asc или текстом «-----BEGIN PGP PRIVATE KEY BLOCK-----». Пароль ключа «Ящик» снимет: ключ защищает база.</p>
              {!isMobileApp && (
                <div className="key-actions">
                  <button type="button" className="btn line small" disabled={busy} onClick={() => api.cryptPick().then((p) => p && setPath(p), (e) => setError(message(e)))}>
                    Выбрать файл
                  </button>
                  {path && <span className="small muted">{path}</span>}
                </div>
              )}
              {!path && (
                <label className="field">
                  <span>{isMobileApp ? 'Ключ текстом' : 'Или вставьте ключ текстом'}</span>
                  <textarea className="input key-text" rows={4} spellCheck={false} value={text} onChange={(e) => setText(e.target.value)} />
                </label>
              )}
              <label className="field">
                <span>Пароль ключа (если есть)</span>
                <input type="password" autoComplete="off" value={password} onChange={(e) => setPassword(e.target.value)} />
              </label>
              {error && <p className="small warn-text">{error}</p>}
              <div className="key-actions">
                <button type="submit" className="btn primary small" disabled={busy || (!path && !text.trim())}>
                  {busy ? 'Добавляю…' : 'Добавить ключ'}
                </button>
                <button type="button" className="link-btn" disabled={busy} onClick={() => setMode(null)}>
                  Отмена
                </button>
              </div>
            </form>
          )}
          {mode?.account === b.account && mode.kind === 'secret' && (
            <form
              className="stack-s key-form"
              onSubmit={(e) => {
                e.preventDefault();
                if (password !== repeat) return setError('Пароли не совпадают');
                act(() => api.cryptExport(b.account, true, password), (p) => `Закрытый ключ сохранён: ${p as string}`);
              }}
            >
              <p className="small muted">Закрытым ключом читаются все письма, зашифрованные этому ящику, — файл сохранится только с паролем. Его спросит программа, куда вы перенесёте ключ.</p>
              <label className="field">
                <span>Пароль файла (не короче 8 знаков)</span>
                <input type="password" autoComplete="new-password" value={password} onChange={(e) => setPassword(e.target.value)} />
              </label>
              <label className="field">
                <span>Ещё раз</span>
                <input type="password" autoComplete="new-password" value={repeat} onChange={(e) => setRepeat(e.target.value)} />
              </label>
              {error && <p className="small warn-text">{error}</p>}
              <div className="key-actions">
                <button type="submit" className="btn primary small" disabled={busy || password.length < 8}>
                  Сохранить закрытый ключ
                </button>
                <button type="button" className="link-btn" disabled={busy} onClick={() => setMode(null)}>
                  Отмена
                </button>
              </div>
            </form>
          )}
          {mode?.account === b.account && mode.kind === 'delete' && (
            <div className="stack-s key-form">
              <p className="small">
                Письма, зашифрованные этому ключу, перестанут открываться — на всех ваших устройствах. Если ключ нужен в другой программе, сначала сохраните закрытый ключ.
              </p>
              {error && <p className="small warn-text">{error}</p>}
              <div className="key-actions">
                <button type="button" className="btn warn small" disabled={busy} onClick={() => act(() => api.cryptDelete(b.account), 'Ключ удалён')}>
                  Удалить ключ
                </button>
                <button type="button" className="link-btn" disabled={busy} onClick={() => setMode(null)}>
                  Отмена
                </button>
              </div>
            </div>
          )}
        </div>
      ))}
      {error && !mode && <p className="small warn-text">{error}</p>}
      <h3 className="sec">Ключи собеседников</h3>
      {peers.length === 0 ? (
        <p className="small muted">Пока нет: они появятся, когда придут письма из программ с Autocrypt.</p>
      ) : (
        <div className="folder-list">
          {shownPeers.map((p) => (
            <div key={p.addr} className="folder-row peer-row">
              <span className="lines">
                <span className="title">{p.addr}</span>
                <span className="sub">
                  … {short(p.fingerprint)}
                  {p.mutual ? ' · просит шифровать' : ''}
                </span>
              </span>
              <button type="button" className="link-btn" onClick={() => api.cryptForget(p.addr).then(load, (e) => toast(message(e)))}>
                Забыть
              </button>
            </div>
          ))}
        </div>
      )}
      {peers.length > shownPeers.length && (
        <button type="button" className="link-btn" onClick={() => setAllPeers(true)}>
          Показать все ({peers.length})
        </button>
      )}
    </Cut>
  );
}
