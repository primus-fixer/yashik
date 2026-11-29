import { useEffect, useState } from 'react';
import { api, isMobileApp, message, scanQr, type CryptStatus, type OwnQr, type Scanned } from '../api';
import { Cut, Icon } from '../ui';

const day = (ts: number) => new Date(ts * 1000).toLocaleDateString('ru-RU', { day: 'numeric', month: 'long', year: 'numeric' });

/** Отпечаток коротко: последние четыре группы. */
const short = (fingerprint: string) => fingerprint.split(/\s+/).filter(Boolean).slice(-4).join(' ');

type Mode = { account: string; kind: 'import' | 'secret' | 'delete' | 'qr' | 'setup' } | null;

/** Код установки группами — по три в строке, чтобы было удобно переписать. */
function SetupCode({ code }: { code: string }) {
  const groups = code.split('-');
  return (
    <p className="setup-code" aria-label={`Код установки: ${groups.join(' ')}`}>
      {[0, 3, 6].map((i) => (
        <span key={i}>{groups.slice(i, i + 3).join(' – ')}</span>
      ))}
    </p>
  );
}

/** Что сказать после QR-кода собеседника. */
function scannedText(r: Scanned): { ok: boolean; text: string } {
  switch (r.kind) {
    case 'verified':
      return { ok: true, text: `Ключ ${r.addr} подтверждён: отпечаток совпал` };
    case 'already':
      return { ok: true, text: `Ключ ${r.addr} уже подтверждён` };
    case 'own':
      return { ok: true, text: `Это QR-код вашего ключа (${r.email})` };
    case 'mismatch':
      return { ok: false, text: `Отпечаток в QR-коде не совпадает с ключом ${r.addr} из писем. Собеседник мог сменить программу — или ключ подменили. Пока не выясните, не доверяйте шифрованию с ним.` };
    case 'no_key':
      return {
        ok: false,
        text: r.addr
          ? `Ключа ${r.addr} ещё нет: он появится, когда от собеседника придёт письмо из программы с Autocrypt. Тогда отсканируйте QR-код снова.`
          : 'Такого ключа среди ключей собеседников нет: он появится, когда от собеседника придёт письмо из программы с Autocrypt.',
      };
  }
}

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
  const [qr, setQr] = useState<OwnQr | null>(null);
  const [sent, setSent] = useState<{ code: string; queued: boolean; email: string } | null>(null);
  const [checking, setChecking] = useState<string | null>(null);
  const [peerError, setPeerError] = useState<string | null>(null);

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
    setQr(null);
    setSent(null);
    if (m?.kind === 'qr') api.cryptQr(m.account).then(setQr, (e) => setError(message(e)));
  };
  /** Ключ собеседника: проверить, снять подтверждение, отсканировать QR-код. */
  const peerAct = (f: () => Promise<unknown>, done: string) => {
    setPeerError(null);
    f().then(
      () => {
        toast(done);
        setChecking(null);
        return load();
      },
      (e) => setPeerError(message(e)),
    );
  };
  const scan = async () => {
    setPeerError(null);
    try {
      const r = scannedText(await api.cryptScan(await scanQr()));
      if (r.ok) {
        toast(r.text);
        setChecking(null);
        load();
      } else setPeerError(r.text);
    } catch (e) {
      setPeerError(message(e));
    }
  };
  const sendSetup = (account: string, email: string) => {
    setBusy(true);
    setError(null);
    api
      .cryptSetupSend(account)
      .then((r) => setSent({ ...r, email }), (e) => setError(message(e)))
      .finally(() => setBusy(false));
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
                  <button type="button" className="btn line small" disabled={busy} onClick={() => open({ account: b.account, kind: 'qr' })}>
                    Мой отпечаток и QR
                  </button>
                  <button type="button" className="btn line small" disabled={busy} onClick={() => act(() => api.cryptExport(b.account, false, ''), (p) => `Открытый ключ сохранён: ${p as string}`)}>
                    Сохранить открытый ключ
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
          {mode?.account !== b.account && b.key && (
            <div className="key-actions key-links">
              <button type="button" className="link-btn" disabled={busy} onClick={() => open({ account: b.account, kind: 'setup' })}>
                Перенести в другую программу письмом
              </button>
              <button type="button" className="link-btn" disabled={busy} onClick={() => open({ account: b.account, kind: 'secret' })}>
                Закрытый ключ файлом
              </button>
              <button type="button" className="link-btn warn-text" disabled={busy} onClick={() => open({ account: b.account, kind: 'delete' })}>
                Удалить ключ
              </button>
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
          {mode?.account === b.account && mode.kind === 'qr' && (
            <div className="stack-s key-form">
              <p className="small muted">
                Покажите собеседнику — при встрече или по видеосвязи. Он сверит отпечаток со своим экраном или отсканирует QR-код телефоном: в «Ящике», Delta Chat или OpenKeychain. Так он убедится, что ключ —
                ваш, а не подменённый по дороге.
              </p>
              {qr ? (
                <>
                  <div className="qr" dangerouslySetInnerHTML={{ __html: qr.svg }} aria-label={`QR-код ключа ${qr.email}`} role="img" />
                  <p className="fingerprint" aria-label="Отпечаток ключа">
                    {qr.fingerprint}
                  </p>
                </>
              ) : (
                !error && <p className="small muted">Рисую QR-код…</p>
              )}
              {error && <p className="small warn-text">{error}</p>}
              <div className="key-actions">
                <button type="button" className="link-btn" onClick={() => setMode(null)}>
                  Закрыть
                </button>
              </div>
            </div>
          )}
          {mode?.account === b.account && mode.kind === 'setup' && (
            <div className="stack-s key-form">
              {sent ? (
                <>
                  <p className="small">
                    {sent.queued ? `Письмо с ключом уйдёт на ${sent.email}, когда появится связь.` : `Письмо с ключом ушло на ${sent.email}.`} Откройте его в другой программе и введите код установки:
                  </p>
                  <SetupCode code={sent.code} />
                  <p className="small warn-text">Код нигде не сохраняется — запишите его сейчас. Без кода письмо не открыть; кто знает код и видит вашу почту, получит ключ.</p>
                  <div className="key-actions">
                    <button type="button" className="btn primary small" onClick={() => setMode(null)}>
                      Код записан
                    </button>
                  </div>
                </>
              ) : (
                <>
                  <p className="small muted">
                    «Ящик» отправит вам письмо с закрытым ключом, зашифрованным кодом установки (Autocrypt Setup Message). Откройте письмо в другой программе — Delta Chat, K-9 Mail и других с Autocrypt — и введите
                    код: ключ станет и её ключом. Код покажется здесь, в письме его нет.
                  </p>
                  {error && <p className="small warn-text">{error}</p>}
                  <div className="key-actions">
                    <button type="button" className="btn primary small" disabled={busy} onClick={() => sendSetup(b.account, b.email)}>
                      {busy ? 'Отправляю…' : 'Отправить письмо себе'}
                    </button>
                    <button type="button" className="link-btn" disabled={busy} onClick={() => setMode(null)}>
                      Отмена
                    </button>
                  </div>
                </>
              )}
            </div>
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
        <>
          <p className="small muted">Ключ из писем можно подтвердить при встрече: сверить отпечатки или отсканировать QR-код собеседника. Подтверждённый ключ сменится — «Ящик» предупредит.</p>
          {isMobileApp && (
            <div className="key-actions">
              <button type="button" className="btn line small" onClick={scan}>
                Сканировать QR-код собеседника
              </button>
            </div>
          )}
          {peerError && !checking && <p className="small warn-text">{peerError}</p>}
          <div className="folder-list">
            {shownPeers.map((p) => (
              <div key={p.addr} className="peer-item">
                <div className="folder-row peer-row">
                  <span className="lines">
                    <span className="title">{p.addr}</span>
                    <span className="sub">
                      … {short(p.fingerprint)}
                      {p.mutual ? ' · просит шифровать' : ''}
                    </span>
                    {p.verified && (
                      <span className="sub peer-ok">
                        <Icon name="check" size={14} stroke={2.25} /> подтверждён при встрече
                      </span>
                    )}
                    {p.changed && <span className="sub warn-text">ключ сменился после проверки</span>}
                  </span>
                  <span className="peer-actions">
                    <button
                      type="button"
                      className="link-btn"
                      onClick={() => {
                        setPeerError(null);
                        setChecking(checking === p.addr ? null : p.addr);
                      }}
                    >
                      Проверить
                    </button>
                    <button type="button" className="link-btn" onClick={() => api.cryptForget(p.addr).then(load, (e) => toast(message(e)))}>
                      Забыть
                    </button>
                  </span>
                </div>
                {checking === p.addr && (
                  <div className="stack-s key-form">
                    <p className="small muted">
                      Сравните отпечаток с тем, что видит собеседник в своей программе (в «Ящике» — Настройки → Шифрование → «Мой отпечаток и QR»), — при встрече или по телефону. Совпали все группы — ключ его, а не
                      подменённый.
                    </p>
                    {p.changed && <p className="small warn-text">После прошлой проверки ключ сменился: собеседник мог поставить новую программу — или ключ подменили. Сверьте заново.</p>}
                    <p className="fingerprint" aria-label={`Отпечаток ключа ${p.addr}`}>
                      {p.fingerprint}
                    </p>
                    {peerError && <p className="small warn-text">{peerError}</p>}
                    <div className="key-actions">
                      {!p.verified && (
                        <button type="button" className="btn primary small" onClick={() => peerAct(() => api.cryptVerify(p.addr, p.fingerprint), `Ключ ${p.addr} подтверждён`)}>
                          Отпечатки совпадают
                        </button>
                      )}
                      {isMobileApp && (
                        <button type="button" className="btn line small" onClick={scan}>
                          Сканировать QR-код
                        </button>
                      )}
                      {(p.verified || p.changed) && (
                        <button type="button" className="link-btn" onClick={() => peerAct(() => api.cryptUnverify(p.addr), `Подтверждение ключа ${p.addr} снято`)}>
                          Снять подтверждение
                        </button>
                      )}
                      <button type="button" className="link-btn" onClick={() => setChecking(null)}>
                        Закрыть
                      </button>
                    </div>
                  </div>
                )}
              </div>
            ))}
          </div>
        </>
      )}
      {peers.length > shownPeers.length && (
        <button type="button" className="link-btn" onClick={() => setAllPeers(true)}>
          Показать все ({peers.length})
        </button>
      )}
    </Cut>
  );
}
