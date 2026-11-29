import { useEffect, useRef, useState } from 'react';
import { api, inApp, isMobileApp, message, type BackupEvery, type BackupInfo, type BackupStatus } from '../api';
import { Bar, Cut, Icon, Seg } from '../ui';

const NB = ' ';
const MONTHS = ['января', 'февраля', 'марта', 'апреля', 'мая', 'июня', 'июля', 'августа', 'сентября', 'октября', 'ноября', 'декабря'];

const many = (n: number, one: string, few: string, lots: string) => {
  const d = n % 10;
  const h = n % 100;
  return `${n.toLocaleString('ru-RU')}${NB}${d === 1 && h !== 11 ? one : d >= 2 && d <= 4 && (h < 12 || h > 14) ? few : lots}`;
};
const boxes = (n: number) => many(n, 'ящик', 'ящика', 'ящиков');

/** «сегодня в 18:30», «вчера в 9:05», «7 ноября в 18:30», «7 ноября 2025 в 18:30». */
export function whenText(unix: number, now = Date.now()): string {
  const d = new Date(unix * 1000);
  const t = new Date(now);
  const time = `${d.getHours()}:${String(d.getMinutes()).padStart(2, '0')}`;
  const day = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diff = Math.round((day(t) - day(d)) / 86400000);
  if (diff === 0) return `сегодня в ${time}`;
  if (diff === 1) return `вчера в ${time}`;
  const date = `${d.getDate()}${NB}${MONTHS[d.getMonth()]}` + (d.getFullYear() === t.getFullYear() ? '' : ` ${d.getFullYear()}`);
  return `${date} в ${time}`;
}

/** «12,4 МБ», «18 КБ». */
const bytesText = (n: number) => (n >= 1 << 20 ? (n / (1 << 20)).toFixed(1).replace('.', ',') + NB + 'МБ' : Math.max(1, Math.round(n / 1024)) + NB + 'КБ');

/** Последняя копия с любого устройства: «секунды|устройство». */
function sharedLast(v: string | null): { at: number; device: string } | null {
  if (!v) return null;
  const i = v.indexOf('|');
  const at = Number(i < 0 ? v : v.slice(0, i));
  return Number.isFinite(at) && at > 0 ? { at, device: i < 0 ? '' : v.slice(i + 1) } : null;
}

const EVERY: [BackupEvery, string][] = [
  ['day', 'Каждый день'],
  ['week', 'Раз в неделю'],
  ['off', 'Выключены'],
];

/** Загрузка выбранного файла, пароль, что в копии и восстановление — на компьютере и на телефоне. */
function Restore({ first, pick, toast, onRestored, onClose }: { first: File; pick: () => Promise<File | null>; toast: (text: string) => void; onRestored: () => void; onClose: () => void }) {
  const [file, setFile] = useState(first);
  const [step, setStep] = useState<'upload' | 'password' | 'check' | 'preview' | 'restore'>('upload');
  const [id, setId] = useState<string | null>(null);
  const [done, setDone] = useState(0);
  const [password, setPassword] = useState('');
  const [info, setInfo] = useState<BackupInfo | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    setStep('upload');
    setInfo(null);
    setDone(0);
    setError(null);
    api.backupUpload(file, (d) => alive && setDone(d)).then(
      (got) => {
        // Выбрали другой файл, пока этот загружался, — его загрузка не нужна.
        if (!alive) return void api.backupDiscard(got).catch(() => undefined);
        setId(got);
        setStep('password');
      },
      (e) => alive && setError(message(e)),
    );
    return () => {
      alive = false;
    };
  }, [file]);

  const discard = () => {
    if (id) api.backupDiscard(id).catch(() => undefined);
  };
  const cancel = () => {
    discard();
    onClose();
  };
  const another = async () => {
    const f = await pick();
    if (!f) return;
    discard();
    setId(null);
    setFile(f);
  };
  const check = async () => {
    if (!id) return;
    setError(null);
    setStep('check');
    try {
      setInfo(await api.backupInspect(id, password));
      setStep('preview');
    } catch (e) {
      setStep('password');
      setError(message(e));
    }
  };
  const restore = async () => {
    if (!id) return;
    setError(null);
    setStep('restore');
    try {
      const r = await api.backupRestore(id, password);
      onRestored();
      toast(r.events === 0 ? 'Всё из копии уже было на устройстве' : r.accounts > 0 ? `Восстановлено: ${boxes(r.accounts)} и их настройки` : 'Восстановлено: ' + many(r.events, 'изменение', 'изменения', 'изменений'));
      setPassword('');
      onClose();
    } catch (e) {
      setStep('preview');
      setError(message(e));
    }
  };

  return (
    <div className="restore stack-s" role="group" aria-label="Восстановление из копии">
      <div className="restore-head">
        <span className="restore-name">{file.name}</span>
        <button type="button" className="icon-btn" aria-label="Закрыть восстановление" onClick={cancel} disabled={step === 'restore'}>
          <Icon name="x" size={20} stroke={2} />
        </button>
      </div>
      {step === 'upload' && !error && (
        <div className="stack-s">
          <Bar pct={file.size ? Math.round((done / file.size) * 100) : 0} />
          <span className="small muted">
            Загружаю файл: {bytesText(done)} из {bytesText(file.size)}
          </span>
        </div>
      )}
      {(step === 'password' || step === 'check') && (
        <form
          className="key-form"
          onSubmit={(e) => {
            e.preventDefault();
            check();
          }}
        >
          <label className="field">
            <span>Пароль этой копии</span>
            <input type="password" autoComplete="current-password" value={password} onChange={(e) => setPassword(e.target.value)} disabled={step === 'check'} autoFocus />
          </label>
          <div className="key-actions">
            <button type="submit" className="btn line small" disabled={!password || step === 'check'}>
              {step === 'check' ? 'Проверяю копию…' : 'Открыть копию'}
            </button>
          </div>
        </form>
      )}
      {(step === 'preview' || step === 'restore') && info && (
        <div className="stack-s">
          <div className="row block">
            <span>
              Копия от {whenText(info.created)}
              {info.device ? `, «${info.device}»` : ''}
            </span>
            <span className="small muted">
              {[info.accounts ? boxes(info.accounts) : 'без ящиков', bytesText(info.bytes)].join(' · ')}
              {info.app ? ` · «Ящик» ${info.app}` : ''}
            </span>
          </div>
          <p className="small muted">
            Ящики и настройки из копии добавятся к нынешним: ничего не пропадёт и не задвоится. То, что удалили или поправили уже после копии, так и останется. Письма вернувшихся ящиков загрузятся с серверов.
          </p>
          <div className="key-actions">
            <button type="button" className="btn primary small" onClick={restore} disabled={step === 'restore'}>
              {step === 'restore' ? 'Восстанавливаю…' : 'Восстановить'}
            </button>
            <button type="button" className="link-btn" onClick={cancel} disabled={step === 'restore'}>
              Отмена
            </button>
          </div>
        </div>
      )}
      {error && <p className="small warn-text">{error}</p>}
      {(step === 'upload' || step === 'password') && (error || step === 'password') && (
        <button type="button" className="link-btn" onClick={another}>
          Выбрать другой файл
        </button>
      )}
    </div>
  );
}

/** Пароль копий: два поля, не короче восьми символов. */
function PasswordForm({ first, cloud, onSaved, onCancel }: { first: boolean; cloud: boolean; onSaved: (s: BackupStatus) => void; onCancel?: () => void }) {
  const [a, setA] = useState('');
  const [b, setB] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const save = async () => {
    if ([...a].length < 8) return setError('Пароль копий — не короче 8 символов');
    if (a !== b) return setError('Пароли не совпадают');
    setBusy(true);
    setError(null);
    try {
      const s = await api.backupPassword(a);
      setA('');
      setB('');
      onSaved(s);
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <form
      className="key-form"
      aria-label="Пароль копий"
      onSubmit={(e) => {
        e.preventDefault();
        save();
      }}
    >
      <p className="small muted">
        Не короче 8 символов, лучше — фраза из нескольких слов. Пароль нигде не хранится и не восстанавливается: забудете — копию не открыть.
        {first ? '' : ' Прежние копии открываются прежним паролем.'}
        {cloud
          ? ' Этим же паролем зашифровано облако: новый пароль уйдёт туда при ближайшем обмене. Если старый пароль мог узнать кто-то ещё, после смены отключите облако с удалением данных и подключите снова — сменится и ключ облака.'
          : ''}
      </p>
      <label className="field">
        <span>Пароль копий</span>
        <input type="password" autoComplete="new-password" value={a} onChange={(e) => setA(e.target.value)} />
      </label>
      <label className="field">
        <span>Ещё раз</span>
        <input type="password" autoComplete="new-password" value={b} onChange={(e) => setB(e.target.value)} />
      </label>
      {error && <p className="small warn-text">{error}</p>}
      <div className="key-actions">
        <button type="submit" className="btn line small" disabled={busy || !a || !b}>
          {busy ? 'Сохраняю…' : first ? 'Задать пароль' : 'Сменить пароль'}
        </button>
        {onCancel && (
          <button type="button" className="link-btn" onClick={onCancel} disabled={busy}>
            Отмена
          </button>
        )}
      </div>
    </form>
  );
}

/** Настройки → «Резервная копия»: ящики, пароли, ключи, подписи и шаблоны, сроки — файлом. Писем в копии нет. */
export default function BackupSection({ toast, onRestored }: { toast: (text: string) => void; onRestored: () => void }) {
  const [st, setSt] = useState<BackupStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [changing, setChanging] = useState(false);
  const [making, setMaking] = useState(false);
  const [restoring, setRestoring] = useState<File | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const waiting = useRef<((f: File | null) => void) | null>(null);

  const load = () => api.backupStatus().then(setSt, (e) => setError(message(e)));
  useEffect(() => {
    load();
    // Автокопия сделана, не получилась или облако задало пароль копий — перечитать.
    const un = api.onBackup(load).catch(() => () => undefined);
    return () => {
      un.then((f) => f());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Окно выбора файла открывается прямо по нажатию — иначе система его не покажет.
  const pick = () =>
    new Promise<File | null>((resolve) => {
      waiting.current = resolve;
      if (input.current) {
        input.current.value = '';
        input.current.click();
      }
    });
  const startRestore = async () => {
    const f = await pick();
    if (f) setRestoring(f);
  };

  const act = async (p: Promise<BackupStatus>) => {
    setError(null);
    try {
      setSt(await p);
    } catch (e) {
      setError(message(e));
    }
  };
  const now = async () => {
    setMaking(true);
    setError(null);
    try {
      const last = await api.backupNow();
      toast('Копия сохранена и проверена: ' + last.path);
      load();
    } catch (e) {
      setError(message(e));
      load();
    } finally {
      setMaking(false);
    }
  };

  const desktop = st ? st.desktop : !isMobileApp;
  const shared = sharedLast(st?.shared ?? null);
  const lastText = st?.last ? whenText(st.last.at) : shared ? `${whenText(shared.at)}${shared.device ? `, «${shared.device}»` : ''}` : null;
  const hint = !st ? undefined : !desktop ? (lastText ? `копия ${lastText}` : undefined) : !st.password ? 'пароль не задан' : st.every === 'off' ? 'автокопии выключены' : st.every === 'week' ? 'раз в неделю' : 'каждый день';

  return (
    <Cut id="backup" title="Резервная копия" hint={hint}>
      <input
        ref={input}
        type="file"
        hidden
        // Файл копии на телефоне система не знает — показываем все файлы.
        accept={isMobileApp ? undefined : '.yashik'}
        onChange={(e) => {
          const f = e.target.files?.[0] ?? null;
          waiting.current?.(f);
          waiting.current = null;
        }}
      />
      {desktop ? (
        <>
          <p className="small muted">
            Ящики с паролями приложений, ключи шифрования, подписи и шаблоны, сроки «отложить» и «отправить позже» — в одном файле, зашифрованном паролем копий. Файл открывается на любом компьютере или телефоне с «Ящиком» — по паролю.
            Писем в копии нет: они на серверах, а целиком — в «Архиве ящиков».
          </p>
          <div className="row">
            <span>Последняя копия</span>
            <span className="row-val">
              {lastText ?? <span className="warn-text">ещё не было</span>}
              {st?.last && <span className="small muted backup-sub">{(st.last.auto ? 'автокопия' : 'по кнопке') + ', ' + bytesText(st.last.bytes)}</span>}
            </span>
          </div>
          {st?.error && <p className="small warn-text">Автокопия не получилась: {st.error}</p>}

          <div className="row">
            <span className="row-label">
              <span>Пароль копий</span>
              <span className={'small ' + (st && !st.password ? 'warn-text' : 'muted')}>{st ? (st.password ? (st.cloud ? 'Задан, им же зашифровано облако' : 'Задан') : 'Не задан — без него копии не делаются') : '…'}</span>
            </span>
            {st?.password && !changing && (
              <button type="button" className="btn line small" onClick={() => setChanging(true)}>
                Сменить
              </button>
            )}
          </div>
          {st && (!st.password || changing) && (
            <PasswordForm
              first={!st.password}
              cloud={st.cloud}
              onSaved={(s) => {
                setSt(s);
                setChanging(false);
                toast(st.password ? 'Пароль копий сменён' : 'Пароль копий задан: копии будут делаться сами');
              }}
              onCancel={st.password ? () => setChanging(false) : undefined}
            />
          )}

          <div className="row">
            <span className="row-label backup-dir">
              <span>Папка</span>
              <span className="small muted">{st?.dir ?? '…'}</span>
              {st && !st.chosen && <span className="small muted">По умолчанию. Выберите папку Яндекс Диска на компьютере — копии сами уйдут в облако.</span>}
              {st?.chosen && (
                <button type="button" className="link-btn" onClick={() => act(api.backupDir(null))}>
                  Вернуть папку по умолчанию
                </button>
              )}
            </span>
            <button type="button" className="btn line small" onClick={() => act(api.backupPickDir())}>
              Выбрать папку
            </button>
          </div>

          <div className="stack-s">
            <span className="small muted">Автокопии</span>
            <Seg label="Как часто делать автокопию" value={st?.every ?? 'day'} options={EVERY} onChange={(v) => act(api.backupEvery(v))} small />
            <p className="small muted">
              {st?.every === 'off'
                ? 'Только по кнопке «Сделать копию».'
                : `${st?.every === 'week' ? 'Раз в неделю' : 'Раз в день'}, пока «Ящик» работает — и в трее. Хранятся последние ${st?.keep ?? 14}, старые удаляются сами.`}
            </p>
          </div>

          <div className="key-actions">
            <button type="button" className="btn primary small" disabled={!st?.password || making || st?.running} onClick={now}>
              {making || st?.running ? 'Делаю копию…' : 'Сделать копию'}
            </button>
            {!restoring && (
              <button type="button" className="btn line small" onClick={startRestore}>
                Восстановить из копии
              </button>
            )}
          </div>
        </>
      ) : (
        <>
          <p className="small muted">
            Копии делает «Ящик» на компьютере: задайте там пароль копий. Ящики и настройки телефона попадают в копию после обмена по Wi-Fi или через облако, а новый телефон получит всё обратно от компьютера, из облака или из файла копии.
          </p>
          <div className="row">
            <span>Последняя копия</span>
            <span className="row-val">{lastText ?? <span className="warn-text">ещё не было</span>}</span>
          </div>
          {!restoring && (
            <div className="row">
              <span className="row-label">
                <span>Восстановить из файла</span>
                <span className="small muted">Если компьютера нет под рукой: скачайте файл копии на телефон</span>
              </span>
              <button type="button" className="btn line small" onClick={startRestore}>
                Выбрать файл
              </button>
            </div>
          )}
        </>
      )}
      {restoring && <Restore key={restoring.name + restoring.size + restoring.lastModified} first={restoring} pick={pick} toast={toast} onRestored={onRestored} onClose={() => setRestoring(null)} />}
      {error && <p className="small warn-text">{error}</p>}
      {!inApp && <p className="small muted">В демо копия делается понарошку, а восстановление не работает.</p>}
    </Cut>
  );
}
