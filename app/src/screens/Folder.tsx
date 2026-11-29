import { useEffect, useRef, useState } from 'react';
import { api, message, type Filter, type MailStatus, type MessageRow, type Plans, type ServerFound } from '../api';
import { folder, roleLabel, type FolderId } from '../folders';
import { Header, Icon } from '../ui';
import { whenText } from './When';

/** Сколько писем в одной странице списка (столько же отдаёт команда `messages`). */
const PAGE = 50;

const connected = (n: number) => (n === 1 ? 'Ящик подключён' : `${n} ${[2, 3, 4].includes(n % 10) && ![12, 13, 14].includes(n % 100) ? 'ящика' : 'ящиков'} подключено`);

/** Когда: сегодня — время, в этом году — день и месяц, раньше — дата. */
function when(ts: number): string {
  const d = new Date(ts * 1000);
  const now = new Date();
  if (d.toDateString() === now.toDateString()) return d.toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit' });
  if (d.getFullYear() === now.getFullYear()) return d.toLocaleDateString('ru-RU', { day: 'numeric', month: 'short' }).replace('.', '');
  return d.toLocaleDateString('ru-RU');
}

/** «3 письма», «1 действие». */
const count = (n: number, one: string, few: string, many: string) => {
  const d = n % 10;
  const h = n % 100;
  return `${n} ${d === 1 && h !== 11 ? one : d >= 2 && d <= 4 && (h < 12 || h > 14) ? few : many}`;
};

/** Название папки письма: общие — по-русски (рассылки, если они отдельно, — «Рассылки»), свои — как на сервере. */
const placeLabel = (r: MessageRow, apart: boolean) => (apart && r.role === 'inbox' && r.list ? 'Рассылки' : (roleLabel(r.role) ?? r.place));

/** Срок для фильтра «за неделю, месяц, год». */
type Period = 'all' | 'week' | 'month' | 'year';
const PERIODS: [Period, string, number][] = [
  ['all', 'За всё время', 0],
  ['week', 'За неделю', 7],
  ['month', 'За месяц', 31],
  ['year', 'За год', 366],
];

type Filters = { everywhere: boolean; unread: boolean; flagged: boolean; attachments: boolean; period: Period };
const NO_FILTERS: Filters = { everywhere: false, unread: false, flagged: false, attachments: false, period: 'all' };

/** Фильтры для команды: срок — от сейчас; рассылки — только они, без них или все (поиск «везде» — все). */
const toFilter = (f: Filters, lists: boolean | null): Filter => {
  const days = PERIODS.find(([p]) => p === f.period)?.[2] ?? 0;
  return {
    everywhere: f.everywhere,
    unread: f.unread,
    flagged: f.flagged,
    attachments: f.attachments,
    since: days ? Math.floor(Date.now() / 1000) - days * 86400 : null,
    lists: f.everywhere ? null : lists,
  };
};

type Props = {
  id: FolderId;
  /** Своя папка ящика вместо общей: номер ящика, имя на сервере, название. */
  box?: { account: string; name: string; title: string };
  /** Рассылки отдельно: во «Входящих» — только личные письма, сверху — строка «Рассылки». */
  apart: boolean;
  /** Сколько непрочитанных рассылок — для строки «Рассылки» во «Входящих». */
  newsUnread?: number;
  /** Открыть другую общую папку (из строки «Рассылки»). */
  onFolder?: (id: FolderId) => void;
  /** Пришли записи с другого устройства. */
  synced: number;
  /** Сколько ящиков подключено. */
  accounts: number;
  /** Загрузка писем; mailRev меняется с каждым её событием — список перечитывается. */
  mail: MailStatus | null;
  mailRev: number;
  onConnect: () => void;
  /** Папка открыта из списка «Папки» на телефоне: сверху «Назад». */
  onBack?: () => void;
  /** Открыть письмо (черновик — продолжить). */
  onOpen: (row: MessageRow, role: string) => void;
  toast: (text: string) => void;
};

/** Строка списка: кто, тема, начало текста; когда, «важное», вложения. В поиске «везде» — ещё и папка. */
function Row({ r, onOpen, showPlace, plan, apart }: { r: MessageRow; onOpen: () => void; showPlace: boolean; plan?: string; apart: boolean }) {
  return (
    <button type="button" className={`mail-row${r.flags.seen ? '' : ' unread'}`} onClick={onOpen}>
      <span className="mail-dot" aria-label={r.flags.seen ? undefined : 'не прочитано'} />
      <span className="lines">
        <span className="title">
          {r.who || 'без адреса'}
          {r.count > 1 && (
            <span className="mail-count" aria-label={`писем в цепочке: ${r.count}`}>
              {r.count}
            </span>
          )}
          {showPlace && <span className="mail-place">{placeLabel(r, apart)}</span>}
        </span>
        <span className="sub">{r.subject || '(без темы)'}</span>
        {r.snippet && <span className="sub mail-snippet">{r.snippet}</span>}
        {plan && (
          <span className="sub mail-plan">
            <Icon name="clock" size={13} /> {plan}
          </span>
        )}
      </span>
      <span className="mail-meta">
        <span>{when(r.date)}</span>
        <span className="mail-icons">
          {r.encrypted && <Icon name="lock" size={14} />}
          {r.flags.flagged && <Icon name="star" size={14} />}
          {r.attachments && <Icon name="clip" size={14} />}
        </span>
      </span>
    </button>
  );
}

/** Папка: заголовок, под ним поиск по почте с фильтрами, ниже письма всех ящиков, новые сверху. */
export default function Folder({ id, box, apart, newsUnread = 0, onFolder, synced, accounts, mail, mailRev, onConnect, onBack, onOpen, toast }: Props) {
  const f = box ? { ...folder('inbox'), role: '', label: box.title, icon: box.title === 'Отложенные' ? 'clock' : 'folder', nothing: 'В этой папке писем нет.' } : folder(id);
  const [plans, setPlans] = useState<Plans | null>(null);
  const [query, setQuery] = useState('');
  const [q, setQ] = useState('');
  const [filters, setFilters] = useState<Filters>(NO_FILTERS);
  const [focused, setFocused] = useState(false);
  const [rows, setRows] = useState<MessageRow[] | null>(null);
  const [switched, setSwitched] = useState<string | null>(null);
  const [more, setMore] = useState(false);
  // Поиск на сервере: null — не искали; 'busy' — ищем; иначе — что нашлось.
  const [server, setServer] = useState<ServerFound | 'busy' | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const shown = useRef(0);
  shown.current = rows?.length ?? 0;

  // Поиск — когда перестали печатать.
  useEffect(() => {
    const t = window.setTimeout(() => setQ(query.trim()), 250);
    return () => window.clearTimeout(t);
  }, [query]);

  // Новый запрос или фильтры — прежний поиск на сервере больше не про то.
  useEffect(() => setServer(null), [q, filters, id]);

  const place = box ? { kind: 'folder' as const, account: box.account, name: box.name } : { kind: 'role' as const, role: f.role };

  // Отложенные и письма на потом — отметить в списке, когда вернутся или уйдут.
  useEffect(() => {
    if (accounts) api.plans().then(setPlans, () => undefined);
  }, [accounts, synced, mailRev]);
  const planOf = (r: MessageRow) => {
    if (!r.message_id || !plans) return undefined;
    const z = plans.snoozes.find((x) => x.message_id === r.message_id);
    if (z) return `вернётся ${whenText(z.until)}`;
    const l = plans.laters.find((x) => x.message_id === r.message_id);
    return l ? `отправится ${whenText(l.at)}` : undefined;
  };
  // Рассылки: в их папке — только они; во «Входящих», пока они отдельно, — без них (а поиск находит и их).
  const lists = box ? null : f.lists ? true : id === 'inbox' && apart && !q ? false : null;
  const filter = toFilter(filters, lists);
  // Строка «Рассылки» во «Входящих»: какие рассылки пришли (непрочитанные).
  const [news, setNews] = useState<string[]>([]);
  const bundle = !box && id === 'inbox' && apart && newsUnread > 0;
  useEffect(() => {
    if (!bundle) return setNews([]);
    let live = true;
    api.messages({ kind: 'role', role: 'inbox' }, '', null, { unread: true, lists: true }).then(
      (p) => live && setNews([...new Set(p.rows.map((r) => r.list ?? r.who))]),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [bundle, synced, mailRev, newsUnread]);
  const filtered = filters.everywhere || filters.unread || filters.flagged || filters.attachments || filters.period !== 'all';
  useEffect(() => {
    if (!accounts) {
      setRows([]);
      return;
    }
    // Пока идёт загрузка, первая страница перечитывается с каждой пачкой; если листали дальше — не сбиваем.
    if (shown.current > PAGE) return;
    let live = true;
    api.messages(place, q, null, filter).then(
      (p) => {
        if (!live) return;
        setRows(p.rows);
        setSwitched(p.switched);
        setMore(p.rows.length === PAGE);
      },
      (e) => toast(message(e)),
    );
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id, q, filters, accounts, synced, mailRev, apart]);

  const loadMore = () => {
    const last = rows?.[rows.length - 1];
    if (!last) return;
    api.messages(place, q, [last.date, last.id], filter).then(
      (p) => {
        setRows([...(rows ?? []), ...p.rows]);
        setMore(p.rows.length === PAGE);
      },
      (e) => toast(message(e)),
    );
  };

  const searchServer = () => {
    setServer('busy');
    api.messagesServer(place, q, filter).then(
      (found) => setServer({ ...found, rows: found.rows.filter((r) => !rows?.some((x) => x.id === r.id)) }),
      (e) => {
        setServer(null);
        toast(message(e));
      },
    );
  };

  const toggle = (key: 'everywhere' | 'unread' | 'flagged' | 'attachments') => setFilters({ ...filters, [key]: !filters[key] });
  const searching = q !== '';
  const showChips = accounts > 0 && (query !== '' || filtered || focused);
  const progress = mail?.running ? mail.progress : null;
  // Без связи письма и действия ждут в очереди — показать, сколько.
  const w = mail?.waiting;
  const waiting =
    w && (w.letters || w.actions)
      ? `ждут связи: ${[w.letters && count(w.letters, 'письмо', 'письма', 'писем'), w.actions && count(w.actions, 'действие', 'действия', 'действий')].filter(Boolean).join(' и ')}`
      : '';
  const checked = mail?.last ? `Проверено в ${new Date(mail.last * 1000).toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit' })}` : '';
  const role = (r: MessageRow) => (filters.everywhere || box ? r.role : f.role);
  // Строка «Рассылки» — первой в списке «Входящих», пока не ищут и не фильтруют.
  const bundleRow =
    bundle && !searching && !filtered && onFolder ? (
      <button type="button" className="mail-row unread bundle" onClick={() => onFolder('newsletters')}>
        <Icon name="news" />
        <span className="lines">
          <span className="title">Рассылки</span>
          <span className="sub mail-snippet">{news.slice(0, 4).join(', ') + (news.length > 4 ? ' и другие' : '')}</span>
        </span>
        <span className="mail-meta">
          <span className="navcount num">{count(newsUnread, 'новое', 'новых', 'новых')}</span>
        </span>
      </button>
    ) : null;
  return (
    <div className="stack" data-synced={synced}>
      {onBack ? <Header title={f.label} onBack={onBack} /> : <h1 className="screen-title">{f.label}</h1>}
      <div className="stack-s">
        <label className="search-field">
          <Icon name="search" />
          <input
            ref={input}
            type="search"
            enterKeyHint="search"
            placeholder={filters.everywhere ? 'Поиск по всей почте' : 'Поиск по почте'}
            aria-label="Поиск по почте"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => e.key === 'Escape' && setQuery('')}
            onFocus={() => setFocused(true)}
            onBlur={() => window.setTimeout(() => setFocused(false), 200)}
          />
          {query && (
            <button
              type="button"
              className="clear"
              aria-label="Очистить поиск"
              onClick={() => {
                setQuery('');
                input.current?.focus();
              }}
            >
              <Icon name="x" size={18} />
            </button>
          )}
        </label>
        {showChips && (
          <div className="chips" role="group" aria-label="Фильтры" onMouseDown={(e) => e.preventDefault()}>
            {(
              [
                ['everywhere', 'Везде'],
                ['unread', 'Непрочитанные'],
                ['flagged', 'Важные'],
                ['attachments', 'С вложениями'],
              ] as const
            ).map(([key, label]) => (
              <button key={key} type="button" className={`chip${filters[key] ? ' sel' : ''}`} aria-pressed={filters[key]} onClick={() => toggle(key)}>
                {label}
              </button>
            ))}
            <select className={`chip${filters.period !== 'all' ? ' sel' : ''}`} aria-label="Срок" value={filters.period} onChange={(e) => setFilters({ ...filters, period: e.target.value as Period })}>
              {PERIODS.map(([p, label]) => (
                <option key={p} value={p}>
                  {label}
                </option>
              ))}
            </select>
            {filtered && (
              <button type="button" className="link-btn" onClick={() => setFilters(NO_FILTERS)}>
                Сбросить
              </button>
            )}
          </div>
        )}
        {accounts > 0 && (
          <p className="small muted mail-status" aria-live="polite">
            <span>
              {mail?.running
                ? progress
                  ? progress.bodies
                    ? `Загружаю письма для чтения без сети — ${progress.done} из ${progress.total}`
                    : `Загружаю письма: ${progress.folder} — ${progress.done} из ${progress.total}`
                  : 'Проверяю почту…'
                : checked}
              {waiting && ` · ${waiting}`}
            </span>
            {!mail?.running && (
              <button type="button" className="link-btn" onClick={() => api.mailSyncNow().catch((e) => toast(message(e)))}>
                Проверить
              </button>
            )}
          </p>
        )}
        {mail?.errors.map(([email, text]) => (
          <p key={email} className="small warn-text">
            {email}: {text}
          </p>
        ))}
        {mail?.refused.map((text, i) => (
          <p key={i} className="small warn-text">
            {text}
          </p>
        ))}
      </div>

      {rows && rows.length > 0 ? (
        <>
          {switched && (
            <p className="small muted">
              По «{q}» ничего нет — показаны письма по «{switched}»: похоже, запрос набран в другой раскладке.
            </p>
          )}
          <div className="mail-list">
            {bundleRow}
            {rows.map((r) => (
              <Row key={r.id} r={r} showPlace={filters.everywhere || (id === 'inbox' && apart && searching && !!r.list)} plan={planOf(r)} apart={apart} onOpen={() => onOpen(r, role(r))} />
            ))}
          </div>
          {more && (
            <div className="key-actions">
              <button type="button" className="btn line small" onClick={loadMore}>
                Показать ещё
              </button>
            </div>
          )}
        </>
      ) : (
        <>
          {bundleRow && <div className="mail-list">{bundleRow}</div>}
          <div className="empty">
            <div className="empty-icon">
              <Icon name={searching || filtered ? 'search' : f.icon} size={32} />
            </div>
            <p className="muted">
              {searching
                ? `${accounts ? 'На устройстве ничего не нашлось.' : 'Искать пока негде — подключите ящик.'} Поиск понимает словоформы, транслит и другую раскладку: «отчёт» найдёт «отчёты» и «otchet», «ghbdtn» — «привет».`
                : filtered
                  ? 'С такими фильтрами писем нет.'
                  : !accounts
                    ? f.empty
                    : mail?.running
                      ? 'Загружаю письма…'
                      : rows === null
                        ? ''
                        : mail?.last
                          ? f.nothing
                          : `${connected(accounts)} — письма появятся после первой проверки почты.`}
            </p>
            {!accounts && (
              <button type="button" className="btn primary" onClick={onConnect}>
                Подключить ящик
              </button>
            )}
          </div>
        </>
      )}

      {searching && accounts > 0 && (
        <div className="stack-s server-search">
          {server === null && (
            <>
              <p className="small muted">Старые письма хранятся на устройстве без текста — их текст можно поискать на сервере.</p>
              <div className="key-actions">
                <button type="button" className="btn line small" onClick={searchServer}>
                  Искать в тексте писем на сервере
                </button>
              </div>
            </>
          )}
          {server === 'busy' && <p className="small muted">Ищу на сервере…</p>}
          {server && server !== 'busy' && (
            <>
              <p className="small muted">{server.rows.length ? `На сервере нашлось ещё ${count(server.rows.length, 'письмо', 'письма', 'писем')}:` : 'На сервере больше ничего не нашлось.'}</p>
              {server.rows.length > 0 && (
                <div className="mail-list">
                  {server.rows.map((r) => (
                    <Row key={r.id} r={r} showPlace apart={apart} onOpen={() => onOpen(r, r.role)} />
                  ))}
                </div>
              )}
              {server.failed.map(([email, text]) => (
                <p key={email} className="small warn-text">
                  {email}: {text}
                </p>
              ))}
            </>
          )}
        </div>
      )}
    </div>
  );
}
