import { useEffect, useRef, useState, type MouseEvent as ReactMouseEvent } from 'react';
import { api, message, type Filter, type LetterAction, type MailStatus, type MessageRow, type Plans, type ServerFound } from '../api';
import MovePicker from './MovePicker';
import { useKeys } from '../keys';
import { folder, roleLabel, type FolderId } from '../folders';
import { openMenu, type MenuItem } from '../menu';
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

/** Фильтры для команды: срок — от сейчас; рассылки — только они, без них или все (поиск «везде» — все);
 *  account — показан один ящик. */
const toFilter = (f: Filters, lists: boolean | null, account: string | null): Filter => {
  const days = PERIODS.find(([p]) => p === f.period)?.[2] ?? 0;
  return {
    everywhere: f.everywhere,
    unread: f.unread,
    flagged: f.flagged,
    attachments: f.attachments,
    since: days ? Math.floor(Date.now() / 1000) - days * 86400 : null,
    lists: f.everywhere ? null : lists,
    account,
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
  /** Ответить, ответить всем, переслать — из контекстного меню письма. */
  onCompose?: (mode: 'reply' | 'all' | 'forward', id: number) => void;
  /** Подсказка внизу; `undo` — номера действий для «Отменить». */
  toast: (text: string, undo?: number[]) => void;
  /** Письмо открыто рядом со списком — его строка подсвечена; клавиши действий без выбора работают и с ним. */
  openId?: number | null;
  /** Меняется — список перечитывается столько, сколько уже показано (письмо рядом прочитали, отметили, убрали). */
  changed?: number;
  /** С письмами что-то сделали из списка — для счётчиков непрочитанных и письма, открытого рядом. */
  onActed?: (ids: number[], action: LetterAction) => void;
  /** Показан один ящик (переключатель ящиков): номер ящика; null — все вместе. */
  scope?: string | null;
};

/** Строка списка: кто, тема, начало текста; когда, «важное», вложения. В поиске «везде» — ещё и папка. */
type RowProps = {
  r: MessageRow;
  onOpen: () => void;
  showPlace: boolean;
  plan?: string;
  apart: boolean;
  /** Это письмо открыто рядом со списком. */
  open?: boolean;
  /** Выбор писем: выбрано ли, переключить; пока что-то выбрано, нажатие на строку выбирает, а не открывает. */
  selected?: boolean;
  selecting?: boolean;
  onSelect?: () => void;
  /** Правая кнопка мыши — контекстное меню письма. */
  onMenu?: (e: ReactMouseEvent) => void;
};

function Row({ r, onOpen, showPlace, plan, apart, open, selected, selecting, onSelect, onMenu }: RowProps) {
  // Долгое нажатие на телефоне — выбрать письмо (и начать выбор). Android на долгое нажатие присылает ещё и
  // contextmenu: выбор — один раз, что бы ни пришло первым. Правая кнопка мыши — контекстное меню письма.
  const timer = useRef<number | null>(null);
  const pressed = useRef(false);
  const touch = useRef(false);
  const stop = () => {
    if (timer.current) window.clearTimeout(timer.current);
    timer.current = null;
  };
  const longPress = () => {
    stop();
    if (pressed.current) return;
    pressed.current = true;
    onSelect?.();
  };
  return (
    <button
      type="button"
      className={`mail-row${r.flags.seen ? '' : ' unread'}${onSelect ? ' checkable' : ''}${selected ? ' selected' : ''}${selecting ? ' selecting' : ''}${open ? ' open' : ''}`}
      aria-pressed={selecting ? !!selected : undefined}
      aria-current={open ? 'true' : undefined}
      data-id={r.id}
      onClick={() => {
        if (pressed.current) return void (pressed.current = false);
        if (selecting && onSelect) onSelect();
        else onOpen();
      }}
      onPointerDown={(e) => {
        touch.current = e.pointerType === 'touch';
        pressed.current = false;
        if (!touch.current || !onSelect) return;
        timer.current = window.setTimeout(longPress, 500);
      }}
      onPointerUp={stop}
      onPointerLeave={stop}
      onPointerCancel={stop}
      onContextMenu={(e) => {
        if (touch.current && onSelect) {
          e.preventDefault();
          return longPress();
        }
        if (onMenu) return onMenu(e);
        if (!onSelect) return;
        e.preventDefault();
        onSelect();
      }}
    >
      {onSelect ? (
        <span
          className="mail-check"
          role="checkbox"
          aria-checked={!!selected}
          aria-label={selected ? 'Снять выбор' : 'Выбрать письмо'}
          onClick={(e) => {
            e.stopPropagation();
            onSelect();
          }}
        >
          <span className="mail-dot" aria-label={r.flags.seen ? undefined : 'не прочитано'} />
          <span className="mail-box">{selected && <Icon name="check" size={14} stroke={3} />}</span>
        </span>
      ) : (
        <span className="mail-dot" aria-label={r.flags.seen ? undefined : 'не прочитано'} />
      )}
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
export default function Folder({ id, box, apart, newsUnread = 0, onFolder, synced, accounts, mail, mailRev, onConnect, onBack, onOpen, onCompose, toast, openId, changed, onActed, scope = null }: Props) {
  const f = box ? { ...folder('inbox'), role: '', label: box.title, icon: box.title === 'Отложенные' ? 'clock' : 'folder', nothing: 'В этой папке писем нет.' } : folder(id);
  const [plans, setPlans] = useState<Plans | null>(null);
  const [query, setQuery] = useState('');
  const [q, setQ] = useState('');
  // «Важное» — письма со звёздочкой отовсюду: «везде» и «важные» у него всегда, их кнопок нет.
  const flaggedOnly = !box && !!f.flagged;
  const [filters, setFilters] = useState<Filters>(flaggedOnly ? { ...NO_FILTERS, everywhere: true, flagged: true } : NO_FILTERS);
  const [focused, setFocused] = useState(false);
  const [rows, setRows] = useState<MessageRow[] | null>(null);
  const [switched, setSwitched] = useState<string | null>(null);
  const [more, setMore] = useState(false);
  // Поиск на сервере: null — не искали; 'busy' — ищем; иначе — что нашлось.
  const [server, setServer] = useState<ServerFound | 'busy' | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const shown = useRef(0);
  shown.current = rows?.length ?? 0;
  // Выбранные письма (строки списка) и действие с ними; reload — перечитать список после действия.
  const [selected, setSelected] = useState<number[]>([]);
  const [acting, setActing] = useState(false);
  const [movingSel, setMovingSel] = useState(false);
  const [reload, setReload] = useState(0);
  // Другая папка, запрос или фильтры — выбор снимается; письма, которых в списке больше нет, из выбора уходят.
  useEffect(() => setSelected([]), [id, q, filters, apart, scope]);
  useEffect(() => {
    if (rows) setSelected((s) => (s.some((x) => !rows.some((r) => r.id === x)) ? s.filter((x) => rows.some((r) => r.id === x)) : s));
  }, [rows]);
  useEffect(() => {
    if (!selected.length) return;
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && setSelected([]);
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [selected.length]);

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
  const filter = toFilter(filters, lists, box ? null : scope);
  // Строка «Рассылки» во «Входящих»: какие рассылки пришли (непрочитанные).
  const [news, setNews] = useState<string[]>([]);
  const bundle = !box && id === 'inbox' && apart && newsUnread > 0;
  useEffect(() => {
    if (!bundle) return setNews([]);
    let live = true;
    api.messages({ kind: 'role', role: 'inbox' }, '', null, { unread: true, lists: true, account: scope }).then(
      (p) => live && setNews([...new Set(p.rows.map((r) => r.list ?? r.who))]),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [bundle, synced, mailRev, newsUnread, scope]);
  const filtered = flaggedOnly ? filters.unread || filters.attachments || filters.period !== 'all' : filters.everywhere || filters.unread || filters.flagged || filters.attachments || filters.period !== 'all';
  useEffect(() => {
    if (!accounts) {
      setRows([]);
      return;
    }
    // Другая папка, запрос, фильтры, ящик или действие со списком — первая страница заново.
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
  }, [id, q, filters, accounts, apart, reload, scope]);

  // Другой ящик в переключателе — список с начала.
  useEffect(() => {
    shown.current = 0;
  }, [scope]);

  // Пришли письма (проверка почты, сервер сообщил о новом, действия дошли до сервера), записи с другого
  // устройства или письмо рядом со списком прочитали, отметили, убрали: перечитать столько писем, сколько уже
  // показано (страницами), — новое видно сразу, а список не сворачивается к первой странице и не прыгает.
  const changes = `${changed ?? 0}|${mailRev}|${synced}`;
  const lastChanged = useRef(changes);
  useEffect(() => {
    if (changes === lastChanged.current) return;
    lastChanged.current = changes;
    if (!accounts || rows === null) return;
    let live = true;
    (async () => {
      const want = Math.max(shown.current, PAGE);
      let all: MessageRow[] = [];
      let before: [number, number] | null = null;
      let full = false;
      do {
        const p = await api.messages(place, q, before, filter);
        all = all.concat(p.rows);
        full = p.rows.length === PAGE;
        const last = p.rows[p.rows.length - 1];
        before = last ? [last.date, last.id] : null;
      } while (full && all.length < want);
      if (!live) return;
      setRows(all);
      setMore(full);
    })().catch((e) => live && toast(message(e)));
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [changes]);

  // Вернулись к списку (после ответа), а письмо открыто рядом, — его строка на виду.
  const placed = useRef(false);
  useEffect(() => {
    if (placed.current || !rows) return;
    placed.current = true;
    if (openId != null) document.querySelector(`.mail-row[data-id="${openId}"]`)?.scrollIntoView({ block: 'nearest' });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rows]);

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
  // Строка в списке папки — вся цепочка в этом месте; в поиске и «везде» — само письмо.
  const grouped = !q && !filters.everywhere && f.role !== 'drafts';
  const toggleSel = (rid: number) => setSelected((s) => (s.includes(rid) ? s.filter((x) => x !== rid) : [...s, rid]));
  const selRows = (rows ?? []).filter((r) => selected.includes(r.id));
  const selAccounts = [...new Set(selRows.map((r) => r.account))];
  // Папка, где лежат все выбранные письма (если одна), — её «В папку…» не предлагает.
  const selFolder = selRows.length && selRows.every((r) => r.folder === selRows[0].folder) ? selRows[0].folder : undefined;
  const doActOn = (ids: number[], action: LetterAction, done: (n: number) => string, folder?: string) => {
    if (!ids.length || acting) return;
    setActing(true);
    api
      .lettersAct(ids, grouped ? place : null, action, folder)
      .then(({ n, undo }) => {
        toast(done(n), undo);
        setSelected([]);
        setMovingSel(false);
        shown.current = 0;
        setReload((x) => x + 1);
        onActed?.(ids, action);
      })
      .catch((e) => toast(message(e)))
      .finally(() => setActing(false));
  };
  const doAct = (action: LetterAction, done: (n: number) => string, folder?: string) => doActOn(selected, action, done, folder);
  const letters = (n: number) => count(n, 'письмо', 'письма', 'писем');
  // «Все прочитаны» — у обычной папки; у «Важного» (письма из разных папок) — нет.
  const unreadHere = !flaggedOnly && !searching && !filtered && (rows ?? []).some((r) => !r.flags.seen);
  const readAll = () =>
    api.folderReadAll(place, lists, box ? null : scope).then(
      (n) => {
        toast(n ? `Прочитано: ${letters(n)}` : 'Непрочитанных нет');
        shown.current = 0;
        setReload((x) => x + 1);
        onActed?.([], 'read');
      },
      (e) => toast(message(e)),
    );
  // Клавиши списка на компьютере: ходить по письмам, открыть, выбрать и действия — с выбранными, а если ничего
  // не выбрано — с письмом, на котором стоят (рядом со списком — иначе с открытым письмом). После действия фокус
  // остаётся на том же месте списка.
  const refocus = useRef<number | null>(null);
  const rowEls = () => [...document.querySelectorAll<HTMLElement>('.mail-row[data-id]')];
  const current = () => (document.activeElement as HTMLElement | null)?.closest<HTMLElement>('.mail-row[data-id]') ?? null;
  const opened = () => (openId != null ? document.querySelector<HTMLElement>('.mail-row.open[data-id]') : null);
  const step = (delta: number) => {
    const all = rowEls();
    if (!all.length) return false;
    const at = all.indexOf((current() ?? opened()) as HTMLElement);
    const next = at < 0 ? (delta > 0 ? 0 : all.length - 1) : Math.min(all.length - 1, Math.max(0, at + delta));
    all[next].focus();
    all[next].scrollIntoView({ block: 'nearest' });
  };
  const targets = () => {
    if (selected.length) return selected;
    const el = current() ?? opened();
    if (!el) return [];
    refocus.current = rowEls().indexOf(el);
    return [Number(el.dataset.id)];
  };
  const keyAct = (action: LetterAction, done: (n: number) => string) => doActOn(targets(), action, done);
  // Стрелки, пока фокус в письме рядом со списком, листают письмо; J и K ходят по списку всегда.
  const inPane = () => !!(document.activeElement as HTMLElement | null)?.closest('.split-letter');
  useKeys(
    {
      ArrowDown: () => (inPane() ? false : step(1)),
      KeyJ: () => step(1),
      ArrowUp: () => (inPane() ? false : step(-1)),
      KeyK: () => step(-1),
      KeyO: () => void current()?.click(),
      KeyX: () => {
        const el = current();
        if (!el) return false;
        toggleSel(Number(el.dataset.id));
      },
      'Shift+KeyI': () => keyAct('read', (n) => (n ? `Прочитано: ${letters(n)}` : 'Уже прочитаны')),
      'Shift+KeyU': () => keyAct('unread', (n) => (n ? `Не прочитано: ${letters(n)}` : 'Уже не прочитаны')),
      KeyS: () => {
        const ids = targets();
        const all = (rows ?? []).filter((r) => ids.includes(r.id));
        const off = all.length > 0 && all.every((r) => r.flags.flagged);
        doActOn(ids, off ? 'unflag' : 'flag', (n) => (off ? `Не важное: ${letters(n)}` : n ? `Важное: ${letters(n)}` : 'Уже важные'));
      },
      KeyV: () => {
        if (f.role === 'drafts') return false;
        const ids = targets();
        if (!ids.length) return false;
        if (!selected.length) setSelected(ids);
        setMovingSel(true);
      },
      'Shift+Digit1': () => {
        if (['drafts', 'sent', 'trash'].includes(f.role)) return false;
        if (f.role === 'junk') keyAct('notspam', (n) => `Во «Входящие»: ${letters(n)}`);
        else keyAct('spam', (n) => `В «Спам»: ${letters(n)}`);
      },
      Delete: () => keyAct('delete', (n) => `Удалено: ${letters(n)}`),
      'Shift+Digit3': () => keyAct('delete', (n) => `Удалено: ${letters(n)}`),
      Slash: () => input.current?.focus(),
    },
    !!rows && !acting,
  );
  useEffect(() => {
    if (refocus.current === null || !rows) return;
    const all = rowEls();
    const el = all[Math.min(refocus.current, all.length - 1)];
    refocus.current = null;
    el?.focus();
  }, [rows]);

  // Контекстное меню письма (правая кнопка мыши): по выбранному письму — действия со всеми выбранными, по
  // другому — с ним одним: ответить, отметить, перенести, удалить; и «Выбрать». Клавиши — подсказкой справа.
  const replies = (r: MessageRow): MenuItem[] =>
    onCompose
      ? [
          { label: 'Ответить', icon: 'reply', run: () => onCompose('reply', r.id) },
          { label: 'Ответить всем', icon: 'replyall', run: () => onCompose('all', r.id) },
          { label: 'Переслать', icon: 'forward', run: () => onCompose('forward', r.id) },
        ]
      : [];
  const rowMenu = (r: MessageRow, e: ReactMouseEvent) => {
    const rr = role(r);
    const many = selected.length > 1 && selected.includes(r.id);
    const ids = many ? selected : [r.id];
    const all = (rows ?? []).filter((x) => ids.includes(x.id));
    const accountsOf = new Set(all.map((x) => x.account));
    const read = (on: boolean): MenuItem =>
      on
        ? { label: many ? 'Отметить прочитанными' : 'Отметить прочитанным', icon: 'mailread', keys: 'Shift+I', run: () => doActOn(ids, 'read', (n) => (n ? `Прочитано: ${letters(n)}` : 'Уже прочитаны')) }
        : { label: many ? 'Отметить непрочитанными' : 'Отметить непрочитанным', icon: 'mailunread', keys: 'Shift+U', run: () => doActOn(ids, 'unread', (n) => (n ? `Не прочитано: ${letters(n)}` : 'Уже не прочитаны')) };
    const flagged = all.length > 0 && all.every((x) => x.flags.flagged);
    const items: MenuItem[] = [];
    if (!many) {
      if (rr === 'drafts') items.push({ label: 'Продолжить писать', icon: 'pen', run: () => onOpen(r, rr) });
      else items.push({ label: 'Открыть', icon: 'mailread', run: () => onOpen(r, rr) }, ...replies(r));
      items.push('sep');
    }
    if (rr !== 'drafts') {
      if (many) items.push(read(true), read(false));
      else items.push(read(!r.flags.seen));
    }
    items.push({
      label: flagged ? 'Снять «Важное»' : many ? 'Отметить важными' : 'Отметить важным',
      icon: 'star',
      keys: 'S',
      run: () => doActOn(ids, flagged ? 'unflag' : 'flag', (n) => (flagged ? `Не важное: ${letters(n)}` : n ? `Важное: ${letters(n)}` : 'Уже важные')),
    });
    if (rr !== 'drafts')
      items.push({
        label: 'В папку…',
        icon: 'move',
        keys: 'V',
        off: accountsOf.size !== 1,
        run: () => {
          setSelected(ids);
          setMovingSel(true);
        },
      });
    if (rr === 'junk') items.push({ label: 'Не спам', icon: 'inbox', keys: '!', run: () => doActOn(ids, 'notspam', (n) => `Во «Входящие»: ${letters(n)}`) });
    else if (!['drafts', 'sent', 'trash'].includes(rr)) items.push({ label: 'Это спам', icon: 'spam', keys: '!', run: () => doActOn(ids, 'spam', (n) => `В «Спам»: ${letters(n)}`) });
    items.push({ label: rr === 'trash' ? 'Удалить насовсем' : 'Удалить', icon: 'trash', keys: 'Delete', danger: true, run: () => doActOn(ids, 'delete', (n) => `Удалено: ${letters(n)}`) });
    items.push('sep');
    if (many) items.push({ label: 'Снять выбор', icon: 'x', keys: 'Esc', run: () => setSelected([]) });
    else items.push({ label: selected.includes(r.id) ? 'Снять выбор' : 'Выбрать', icon: 'select', keys: 'X', run: () => toggleSel(r.id) });
    openMenu(e, many ? `Выбрано: ${letters(selected.length)}` : r.subject || 'Письмо', items);
  };
  // Найденное на сервере — ещё не в списке папки: открыть и ответить.
  const foundMenu = (r: MessageRow, e: ReactMouseEvent) => openMenu(e, r.subject || 'Письмо', [{ label: 'Открыть', icon: 'mailread', run: () => onOpen(r, r.role) }, ...replies(r)]);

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
            onKeyDown={(e) => {
              if (e.key === 'Escape') setQuery('');
              else if (e.key === 'ArrowDown') {
                const first = document.querySelector<HTMLElement>('.mail-row[data-id]');
                if (first) {
                  e.preventDefault();
                  first.focus();
                }
              }
            }}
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
            )
              .filter(([key]) => !flaggedOnly || (key !== 'everywhere' && key !== 'flagged'))
              .map(([key, label]) => (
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
              <button type="button" className="link-btn" onClick={() => setFilters(flaggedOnly ? { ...NO_FILTERS, everywhere: true, flagged: true } : NO_FILTERS)}>
                Сбросить
              </button>
            )}
          </div>
        )}
        {accounts > 0 && selected.length === 0 && (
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
            {unreadHere && (
              <button type="button" className="link-btn" onClick={readAll}>
                Все прочитаны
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

      {selected.length > 0 && (
        <div className="select-bar" role="toolbar" aria-label="Выбранные письма">
          <span className="select-count">
            <button type="button" className="icon-btn" aria-label="Снять выбор" onClick={() => setSelected([])}>
              <Icon name="x" size={18} />
            </button>
            Выбрано: {selected.length}
            {rows && selected.length < rows.length && (
              <button type="button" className="link-btn" onClick={() => setSelected(rows.map((r) => r.id))}>
                Выбрать все
              </button>
            )}
          </span>
          <span className="select-actions">
            <button type="button" className="icon-btn" title="Прочитано" aria-label="Отметить прочитанными" disabled={acting} onClick={() => doAct('read', (n) => (n ? `Прочитано: ${letters(n)}` : 'Уже прочитаны'))}>
              <Icon name="mailread" size={20} />
            </button>
            <button type="button" className="icon-btn" title="Не прочитано" aria-label="Отметить непрочитанными" disabled={acting} onClick={() => doAct('unread', (n) => (n ? `Не прочитано: ${letters(n)}` : 'Уже не прочитаны'))}>
              <Icon name="mailunread" size={20} />
            </button>
            <button type="button" className="icon-btn" title="Важное" aria-label="Отметить важными" disabled={acting} onClick={() => doAct('flag', (n) => (n ? `Важное: ${letters(n)}` : 'Уже важные'))}>
              <Icon name="star" size={20} />
            </button>
            <button
              type="button"
              className="icon-btn"
              title={selAccounts.length > 1 ? 'Письма из разных ящиков: у каждого свои папки' : 'В папку'}
              aria-label="Перенести в папку"
              disabled={acting || selAccounts.length !== 1 || f.role === 'drafts'}
              onClick={() => setMovingSel(!movingSel)}
            >
              <Icon name="move" size={20} />
            </button>
            {f.role === 'junk' ? (
              <button type="button" className="icon-btn" title="Не спам" aria-label="Не спам" disabled={acting} onClick={() => doAct('notspam', (n) => `Во «Входящие»: ${letters(n)}`)}>
                <Icon name="inbox" size={20} />
              </button>
            ) : (
              !['drafts', 'sent', 'trash'].includes(f.role) && (
                <button type="button" className="icon-btn" title="Это спам" aria-label="Это спам" disabled={acting} onClick={() => doAct('spam', (n) => `В «Спам»: ${letters(n)}`)}>
                  <Icon name="spam" size={20} />
                </button>
              )
            )}
            <button type="button" className="icon-btn" title={f.role === 'trash' ? 'Удалить насовсем' : 'Удалить'} aria-label="Удалить" disabled={acting} onClick={() => doAct('delete', (n) => `Удалено: ${letters(n)}`)}>
              <Icon name="trash" size={20} />
            </button>
          </span>
        </div>
      )}
      {movingSel && selAccounts.length === 1 && (
        <MovePicker
          account={selAccounts[0]}
          current={selFolder}
          busy={acting}
          onCancel={() => setMovingSel(false)}
          onPick={(t, title) => doAct('move', (n) => `В «${title}»: ${letters(n)}`, t.name)}
        />
      )}
      {rows && rows.length > 0 ? (
        <>
          {switched && (
            <p className="small muted">
              По «{q}» ничего нет — показаны письма по «{switched}»: похоже, запрос набран в другой раскладке.
            </p>
          )}
          <div className="mail-list">
            {selected.length === 0 && bundleRow}
            {rows.map((r) => (
              <Row
                key={r.id}
                r={r}
                showPlace={filters.everywhere || (id === 'inbox' && apart && searching && !!r.list)}
                plan={planOf(r)}
                apart={apart}
                open={openId === r.id}
                selected={selected.includes(r.id)}
                selecting={selected.length > 0}
                onSelect={() => toggleSel(r.id)}
                onOpen={() => onOpen(r, role(r))}
                onMenu={(e) => rowMenu(r, e)}
              />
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
                    <Row key={r.id} r={r} showPlace apart={apart} open={openId === r.id} onOpen={() => onOpen(r, r.role)} onMenu={(e) => foundMenu(r, e)} />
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
