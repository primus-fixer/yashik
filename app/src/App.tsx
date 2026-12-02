import { Fragment, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { LockScreen, PinFlow, UpdateNotice, applyTheme, store, stored, type PinMode, type ThemeMode } from '@primus-fixer/kit/ui';
import { api, isMobileApp, LOCKED, message, type AccountView, type BoxFolder, type Draft, type LetterAction, type Later, type LockStatus, type MailStatus, type MessageRow } from './api';
import { Icon, NAME, NAME_ACC } from './ui';
import { folder, shownFolders, type FolderId } from './folders';
import { ContextMenu, openMenu, type MenuItem } from './menu';
import Grip from './Grip';
import Compose from './screens/Compose';
import Keys from './screens/Keys';
import { useKeys } from './keys';
import Folder from './screens/Folder';
import Letter from './screens/Letter';
import Folders from './screens/Folders';
import NewFolder from './screens/NewFolder';
import { ScopeSwitch, ScopeTab, useAvatars } from './screens/Boxes';
import Settings from './screens/Settings';

export type Route =
  | { name: 'folder'; id: FolderId }
  | { name: 'box'; account: string; folder: string; title: string }
  | { name: 'folders' }
  | { name: 'settings' }
  | { name: 'letter'; id: number }
  | { name: 'compose'; draft: Draft; planned?: Later | null };

export type Nav = {
  go: (r: Route) => void;
  back: () => void;
  toast: (text: string) => void;
};

const INBOX: Route = { name: 'folder', id: 'inbox' };

/** «1 письмо», «3 письма», «5 писем». */
const letters = (n: number) => `${n} ${n % 10 === 1 && n % 100 !== 11 ? 'письмо' : [2, 3, 4].includes(n % 10) && ![12, 13, 14].includes(n % 100) ? 'письма' : 'писем'}`;

/** Меню слева на компьютере: сверху «Входящие», «Важное», «Рассылки» (если они отдельно), «Отправленные»;
 *  дальше «Папки» — раскрывающийся список своих папок ящиков; потом «Черновики», «Спам», «Корзина», «Настройки». */
const UPPER: FolderId[] = ['inbox', 'flagged', 'newsletters', 'sent'];

/** Непрочитанные в меню — у «Входящих», «Рассылок» и «Спама». */
const COUNTED: Partial<Record<FolderId, string>> = { inbox: 'inbox', newsletters: 'newsletters', spam: 'junk' };

/** Нижняя панель на телефоне: «Входящие», «Папки» (там остальные папки), «Настройки». */
type Tab = 'inbox' | 'folders' | 'settings';
const TABS: { id: Tab; route: Route; label: string; icon: string }[] = [
  { id: 'inbox', route: INBOX, label: 'Входящие', icon: 'inbox' },
  { id: 'folders', route: { name: 'folders' }, label: 'Папки', icon: 'folder' },
  { id: 'settings', route: { name: 'settings' }, label: 'Настройки', icon: 'settings' },
];
const tabOf = (r: Route): Tab => (r.name === 'folder' ? (r.id === 'inbox' ? 'inbox' : 'folders') : r.name === 'box' ? 'folders' : r.name === 'folders' || r.name === 'settings' ? r.name : 'inbox');
const same = (a: Route, b: Route) => a.name === b.name && (a.name !== 'folder' || (b.name === 'folder' && a.id === b.id));

function useMedia(query: string): boolean {
  const [on, setOn] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const mq = window.matchMedia(query);
    const change = () => setOn(mq.matches);
    mq.addEventListener('change', change);
    return () => mq.removeEventListener('change', change);
  }, [query]);
  return on;
}

/** Где открывается письмо на компьютере: поверх списка (вместо него) или рядом со списком. */
export type Reading = 'over' | 'side';

/** Ширина колонок, выбранная перетаскиванием границы: меню слева и список рядом с письмом (точки). */
type Cols = { side?: number; list?: number };
const COLS_KEY = 'yashik.cols';
const storedCols = (): Cols => {
  try {
    const v = JSON.parse(stored(COLS_KEY, '{}'));
    return { side: typeof v?.side === 'number' ? v.side : undefined, list: typeof v?.list === 'number' ? v.list : undefined };
  } catch {
    return {};
  }
};

/** Все прокрутки экрана — к началу: обычный экран и обе половины «рядом со списком». */
const toTop = () => document.querySelectorAll('.main, .split-list, .split-letter').forEach((el) => el.scrollTo(0, 0));

export default function App() {
  const [route, setRoute] = useState<Route>(INBOX);
  const [history, setHistory] = useState<Route[]>([]);
  // Подсказка внизу; у удаления и переноса — «Отменить» (номера действий в очереди), у остального — своя кнопка.
  const [toast, showToast] = useState<{ text: string; undo?: number[]; act?: { label: string; run: () => void } } | null>(null);
  // Пришли записи с другого устройства: экраны перечитывают данные.
  const [synced, setSynced] = useState(0);
  // Вход по PIN-коду: состояние, экран входа поверх всего, экраны «задать/сменить PIN».
  const [lock, setLock] = useState<LockStatus | null>(null);
  const [locked, setLocked] = useState(false);
  const lockedRef = useRef(false);
  const [lockKey, setLockKey] = useState(0);
  const [pinFlow, setPinFlow] = useState<PinMode | null>(null);
  const [ready, setReady] = useState(false);
  // Подключённые ящики: сколько их — от этого, что показывать в пустой папке; их значки — внизу меню.
  const [boxes, setBoxes] = useState<AccountView[]>([]);
  const [boxesLoaded, setBoxesLoaded] = useState(false);
  const accounts = boxes.length;
  const [accountsRev, setAccountsRev] = useState(0);
  const avatars = useAvatars(boxes);
  // Какой ящик показан (переключатель внизу слева): номер ящика или null — все вместе. Настройка устройства;
  // пока ящики не загрузились, ей верим, а ящика уже нет (отключили на другом устройстве) — снова все.
  const [scopeRaw, setScopeRaw] = useState<string | null>(() => stored('yashik.scope', '') || null);
  const scope = scopeRaw && (!boxesLoaded || boxes.some((b) => b.id === scopeRaw)) ? scopeRaw : null;
  // Свои папки ящиков — раскрывающимся списком под «Папками» в меню слева; treeRev — перечитать (создали папку).
  const [tree, setTree] = useState<BoxFolder[]>([]);
  const [treeRev, setTreeRev] = useState(0);
  const [treeOpen, setTreeOpen] = useState(() => stored('yashik.tree', '1') === '1');
  // Скрытые папки (контекстное меню «Скрыть папку») — показать в списке серыми, чтобы открыть или вернуть.
  const [hiddenOpen, setHiddenOpen] = useState(false);
  const [creating, setCreating] = useState(false);
  // Загрузка писем: состояние и счётчик её событий (по нему списки перечитываются), непрочитанные по папкам.
  const [mail, setMail] = useState<MailStatus | null>(null);
  const [mailRev, setMailRev] = useState(0);
  const [unread, setUnread] = useState<Record<string, number>>({});
  // Рассылки — отдельно от личных писем (настройка устройства).
  const [apart, setApart] = useState(true);
  const [scheme, setScheme] = useState(() => stored('yashik.scheme', 'shield'));
  const [mode, setMode] = useState<ThemeMode>(() => stored('yashik.mode', 'system') as ThemeMode);
  const wide = useMedia('(min-width: 900px)');
  // Рядом со списком письму нужно место: в окне уже 1100 точек оно всё равно открывается поверх.
  const roomy = useMedia('(min-width: 1100px)');
  const [reading, setReading] = useState<Reading>(() => (stored('yashik.reading', 'over') === 'side' ? 'side' : 'over'));
  const split = !isMobileApp && roomy && reading === 'side';
  // Письмо, открытое рядом со списком; listRev — список перечитывается, paneRev — письмо (отметки поменяли в списке).
  const [peek, setPeek] = useState<number | null>(null);
  const [listRev, setListRev] = useState(0);
  const [paneRev, setPaneRev] = useState(0);
  // С письмами что-то сделали из списка — непрочитанные в меню пересчитываются.
  const [countRev, setCountRev] = useState(0);
  const pane = useRef<HTMLDivElement>(null);
  // Ширина колонок — настройка устройства; на экран — переменными CSS у корня (их же меняет перетаскивание).
  const [cols, setCols] = useState<Cols>(storedCols);
  const root = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = root.current;
    if (!el) return;
    for (const [name, px] of [
      ['--side-w', cols.side],
      ['--list-w', cols.list],
    ] as const)
      if (px) el.style.setProperty(name, `${px}px`);
      else el.style.removeProperty(name);
  }, [cols]);
  const setCol = (key: keyof Cols, px: number | null) => {
    const next = { ...cols, [key]: px ?? undefined };
    setCols(next);
    store(COLS_KEY, JSON.stringify(next));
  };
  // Открыли цепочку — прочитано сразу несколько писем: список перечитывается один раз.
  const bump = useRef(0);
  const listChanged = useCallback(() => {
    window.clearTimeout(bump.current);
    bump.current = window.setTimeout(() => setListRev((n) => n + 1), 150);
  }, []);

  useEffect(() => {
    applyTheme(scheme, mode);
    store('yashik.scheme', scheme);
    store('yashik.mode', mode);
  }, [scheme, mode]);

  useEffect(() => {
    store('yashik.reading', reading);
  }, [reading]);

  // Другое письмо рядом со списком — с начала. (scrollTo в новых Chromium возвращает Promise — не отдавать его React.)
  useEffect(() => {
    pane.current?.scrollTo(0, 0);
  }, [peek]);

  /** Экран входа — только если его ещё нет на экране (он сам спросит отпечаток). */
  const showLock = useCallback(() => {
    if (lockedRef.current) return;
    lockedRef.current = true;
    setLockKey((k) => k + 1);
    setLocked(true);
  }, []);
  const goLocked = useCallback(() => {
    api.lockStatus().then(
      (st) => {
        setLock(st);
        if (st.locked) showLock();
      },
      () => showLock(),
    );
  }, [showLock]);
  // Ответ «locked» от любой команды — не сообщение, а экран входа.
  const setToast = useCallback((text: string | null, undo?: number[]) => (text === LOCKED ? goLocked() : showToast(text === null ? null : { text, undo: undo?.length ? undo : undefined })), [goLocked]);

  // Сначала — вход: с PIN-кодом данные приходят только после него.
  useEffect(() => {
    api.lockStatus().then(
      (st) => {
        setLock(st);
        if (st.notice) showToast({ text: st.notice });
        if (st.locked) showLock();
        else setReady(true);
      },
      () => setReady(true),
    );
    // Свернули — приложение считает время в фоне; вернулись через 5 минут — экран входа.
    const onVisible = () => {
      const visible = document.visibilityState === 'visible';
      api.appVisible(visible).then(
        (st) => {
          setLock(st);
          if (st.locked && visible) goLocked();
          else if (visible) api.mailSyncNow().catch(() => undefined);
        },
        () => undefined,
      );
    };
    document.addEventListener('visibilitychange', onVisible);
    const unlisten = api.onLocked(goLocked).catch(() => () => undefined);
    return () => {
      document.removeEventListener('visibilitychange', onVisible);
      unlisten.then((f) => f());
    };
  }, [showLock, goLocked]);

  // Обмен по Wi-Fi и через облако идёт в фоне: пришло новое — перечитать.
  useEffect(() => {
    const lan = api.onLan((e) => (e.received > 0 || e.paired) && setSynced((n) => n + 1)).catch(() => () => undefined);
    const cloud = api.onCloud((e) => !e.running && e.received > 0 && setSynced((n) => n + 1)).catch(() => () => undefined);
    return () => {
      lan.then((f) => f());
      cloud.then((f) => f());
    };
  }, []);

  useEffect(() => {
    if (!ready) return;
    api.accounts().then(
      (list) => {
        setBoxes(list);
        setBoxesLoaded(true);
      },
      () => undefined,
    );
  }, [ready, synced, accountsRev]);

  // Письма загружаются в фоне: события «mail» — ход загрузки и её конец.
  useEffect(() => {
    if (!ready) return;
    api.mailStatus().then(setMail, () => undefined);
    const un = api
      .onMail((st) => {
        setMail(st);
        setMailRev((n) => n + 1);
      })
      .catch(() => () => undefined);
    return () => {
      un.then((f) => f());
    };
  }, [ready]);

  useEffect(() => {
    if (!ready) return;
    api.unread(scope).then(setUnread, () => undefined);
  }, [ready, synced, accountsRev, mailRev, apart, listRev, countRev, scope]);

  useEffect(() => {
    if (!ready || !wide || !accounts) {
      setTree([]);
      return;
    }
    api.boxFolders().then(setTree, () => undefined);
  }, [ready, wide, accounts, synced, mailRev, treeRev]);

  useEffect(() => {
    if (ready) api.listsGet().then(setApart, () => undefined);
  }, [ready]);

  /** Рассылки снова во «Входящих» — их папки больше нет: если она открыта, перейти во «Входящие». */
  const changeApart = (on: boolean) => {
    api.listsSet(on).then(
      () => {
        setApart(on);
        setToast(on ? 'Рассылки — в своей папке' : 'Рассылки — во «Входящих», вместе с личными письмами');
      },
      (e) => setToast(message(e)),
    );
  };

  useEffect(() => {
    if (!toast) return;
    // С «Отменить» — 5 секунд: действие уходит на сервер через 7 (queue::UNDO_SECS), отмена успеет раньше.
    const id = window.setTimeout(() => showToast(null), toast.undo || toast.act ? 5000 : 4500);
    return () => window.clearTimeout(id);
  }, [toast]);

  const onUnlocked = useCallback((st: LockStatus) => {
    setLock(st);
    lockedRef.current = false;
    setLocked(false);
    setReady(true);
    // Пока было заблокировано, письма не загружались.
    api.mailSyncNow().catch(() => undefined);
    if (st.recovery) setPinFlow('reset');
  }, []);

  const security = useMemo(
    () => ({
      lock,
      onPin: (m: PinMode) => setPinFlow(m),
      onBio: (on: boolean) => {
        api
          .bioSet(on)
          .then((st) => {
            setLock(st);
            setToast(st.error ?? (on ? 'Вход по отпечатку включён' : 'Вход по отпечатку выключен'));
          })
          .catch((e) => setToast(message(e)));
      },
      onLockNow: () => {
        api
          .lockNow()
          .then((st) => {
            setLock(st);
            if (st.locked) showLock();
          })
          .catch((e) => setToast(message(e)));
      },
    }),
    [lock, setToast, showLock],
  );

  const nav: Nav = useMemo(
    () => ({
      go: (r) => {
        setHistory([...history.slice(-20), route]);
        setRoute(r);
        // Письмо рядом со списком остаётся, пока пишут ответ: вернутся — оно на месте.
        if (r.name !== 'compose') setPeek(null);
        toTop();
      },
      back: () => {
        setRoute(history[history.length - 1] ?? INBOX);
        setHistory(history.slice(0, -1));
      },
      toast: setToast,
    }),
    [route, history, setToast],
  );

  /** Раздел из меню или с нижней панели: история «Назад» начинается заново. */
  const goTop = (r: Route) => {
    setHistory([]);
    setRoute(r);
    setPeek(null);
    toTop();
  };

  /** Настройки, раздел «Ящики» — открытым. */
  const connect = () => {
    store('cut.accounts', '1');
    goTop({ name: 'settings' });
    window.setTimeout(() => document.getElementById('accounts')?.scrollIntoView({ block: 'start' }), 50);
  };
  /**
   * Показать один ящик или все вместе. Письмо, открытое рядом со списком, закрывается (оно может быть из
   * другого ящика), папка чужого ящика сменяется «Входящими».
   */
  const changeScope = (id: string | null) => {
    setScopeRaw(id);
    store('yashik.scope', id ?? '');
    setPeek(null);
    if (id && route.name === 'box' && route.account !== id) goTop(INBOX);
  };
  const toggleTree = () => {
    store('yashik.tree', treeOpen ? '0' : '1');
    setTreeOpen(!treeOpen);
  };
  /** Своя папка создана: список папок перечитывается, папка открывается. */
  const folderMade = (account: string, name: string, title: string) => {
    setCreating(false);
    setTreeRev((n) => n + 1);
    setToast(`Папка «${title}» создана`);
    goTop({ name: 'box', account, folder: name, title });
  };
  /** Скрыть свою папку из меню и «Папок» или вернуть её; у скрытия — «Вернуть» в подсказке. */
  const hideFolder = (b: BoxFolder, hidden: boolean) =>
    api.folderHide(b.account, b.name, hidden).then(
      () => {
        setTreeRev((n) => n + 1);
        showToast(hidden ? { text: `Папка «${b.title}» скрыта`, act: { label: 'Вернуть', run: () => void hideFolder(b, false) } } : { text: `Папка «${b.title}» снова в списке` });
      },
      (e) => setToast(message(e)),
    );
  /** Все скрытые папки (показанного ящика) — снова в списке. */
  const unhideAll = (list: BoxFolder[]) =>
    Promise.all(list.map((b) => api.folderHide(b.account, b.name, false))).then(
      () => {
        setTreeRev((n) => n + 1);
        setHiddenOpen(false);
        setToast(list.length === 1 ? `Папка «${list[0].title}» снова в списке` : 'Скрытые папки снова в списке');
      },
      (e) => setToast(message(e)),
    );
  /** «Отметить все прочитанными» из меню папки: счётчики и открытый список перечитываются. */
  const readAllIn = (place: Parameters<typeof api.folderReadAll>[0], lists: boolean | null, account: string | null) =>
    api.folderReadAll(place, lists, account).then(
      (n) => {
        setToast(n ? `Прочитано: ${letters(n)}` : 'Непрочитанных нет');
        setCountRev((x) => x + 1);
        setTreeRev((x) => x + 1);
        listChanged();
      },
      (e) => setToast(message(e)),
    );
  /** Пункты контекстного меню своей папки ящика — в меню слева и на экране «Папки». */
  const boxMenu = (b: BoxFolder): MenuItem[] => {
    const open: MenuItem = { label: 'Открыть', icon: 'folder', run: () => goTop({ name: 'box', account: b.account, folder: b.name, title: b.title }) };
    if (b.hidden) return [open, 'sep', { label: 'Вернуть в список папок', icon: 'eye', run: () => void hideFolder(b, false) }];
    return [
      open,
      { label: 'Отметить все прочитанными', icon: 'mailread', off: b.unread === 0, run: () => void readAllIn({ kind: 'folder', account: b.account, name: b.name }, null, null) },
      'sep',
      { label: 'Скрыть папку', icon: 'eyeoff', run: () => void hideFolder(b, true) },
      'sep',
      { label: 'Новая папка…', icon: 'folderplus', run: () => setCreating(true) },
    ];
  };
  /** Новое письмо — от показанного ящика, а если показаны все — от первого; пока ящиков нет, писать не с чего. */
  const write = () => {
    if (!accounts) return setToast('Сначала подключите ящик: Настройки → Ящики');
    api.composeNew(scope).then((draft) => nav.go({ name: 'compose', draft }), (e) => setToast(message(e)));
  };
  // Клавиши на компьютере: C — написать, ? — подсказка «Клавиши» (кроме экрана нового письма и входа).
  const [keysOpen, setKeysOpen] = useState(false);
  /** «Отменить»: действия, которые ещё не ушли на сервер, снимаются, письма возвращаются в список. */
  const undo = (jobs: number[]) => {
    showToast(null);
    api.lettersUndo(jobs).then(
      (n) => {
        showToast({ text: n ? 'Отменено' : 'Уже не отменить: действие ушло на сервер' });
        setMailRev((x) => x + 1);
      },
      (e) => setToast(message(e)),
    );
  };
  useKeys(
    {
      KeyC: () => write(),
      'Shift+Slash': () => setKeysOpen(true),
      KeyZ: () => (toast?.undo ? undo(toast.undo) : false),
    },
    ready && !locked && route.name !== 'compose' && !keysOpen,
  );

  /** Письмо из списка: черновик — продолжить писать, остальные — прочитать. */
  const open = (row: MessageRow, role: string) => {
    // Черновик, запланированный «отправить позже», открывается с этим сроком — его можно отменить.
    if (role === 'drafts')
      Promise.all([api.composeDraft(row.id), api.plans()]).then(
        ([draft, plans]) => nav.go({ name: 'compose', draft, planned: plans.laters.find((l) => l.message_id === row.message_id) ?? null }),
        (e) => setToast(message(e)),
      );
    else if (split) setPeek(row.id);
    else nav.go({ name: 'letter', id: row.id });
  };
  /** Ответить, ответить всем, переслать — новое письмо на весь экран. */
  const reply = (mode: 'reply' | 'all' | 'forward', lid: number) => api.composeReply(lid, mode).then((draft) => nav.go({ name: 'compose', draft }), (e) => setToast(message(e)));
  const listed = route.name === 'folder' || route.name === 'box';
  const paned = ready && split && listed;
  // Окно сузилось, а письмо открыто рядом со списком, — оно открывается поверх списка.
  useEffect(() => {
    if (split || peek === null || !listed) return;
    nav.go({ name: 'letter', id: peek });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [split, listed]);
  /** Закрыть письмо рядом со списком: клавиатура — снова на его строке. */
  const closePane = () => {
    const id = peek;
    setPeek(null);
    window.setTimeout(() => document.querySelector<HTMLElement>(`.split-list .mail-row[data-id="${id}"]`)?.focus(), 0);
  };
  /**
   * В списке что-то сделали с письмами: счётчики непрочитанных — пересчитать. Если среди них письмо, открытое
   * рядом: ушло из папки или стало непрочитанным — закрыть его, поменялась отметка «важное» — перечитать.
   */
  const acted = (ids: number[], action: LetterAction) => {
    setCountRev((n) => n + 1);
    if (!paned || peek === null || !ids.includes(peek)) return;
    if (action === 'flag' || action === 'unflag') setPaneRev((n) => n + 1);
    else if (action !== 'read') setPeek(null);
  };
  // Списку писем: какой ящик показан, письмо рядом со списком и что делать после действий в списке.
  const listProps = { scope, onActed: acted, ...(paned ? { openId: peek, changed: listRev } : {}) };
  // Меню и нижняя панель подсвечивают раздел, из которого открыли письмо.
  const base = route.name === 'letter' || route.name === 'compose' ? (history[0] ?? INBOX) : route;
  const showFab = !wide && (route.name === 'folder' || route.name === 'folders' || route.name === 'box');

  /** Пункт меню слева; непрочитанные — у «Входящих», «Рассылок» и «Спама»; menu — пункты контекстного меню. */
  const navItem = (r: Route, label: string, icon: string, count = 0, menu?: () => MenuItem[]) => {
    const on = same(base, r);
    return (
      <button
        key={label}
        type="button"
        className={`navitem${on ? ' on' : ''}`}
        aria-current={on ? 'page' : undefined}
        onClick={() => goTop(r)}
        onContextMenu={menu ? (e) => openMenu(e, label, menu()) : undefined}
      >
        <Icon name={icon} />
        <span>{label}</span>
        {count > 0 && <span className="navcount num">{count > 999 ? '999+' : count}</span>}
      </button>
    );
  };
  const navFolder = (f: { id: FolderId; label: string; icon: string }) => {
    const key = COUNTED[f.id];
    const n = key ? unread[key] ?? 0 : 0;
    // Меню общей папки: открыть, все прочитаны (кроме «Важного» и «Черновиков»), проверить почту.
    const menu = (): MenuItem[] => {
      const d = folder(f.id);
      const lists = d.lists ? true : f.id === 'inbox' && apart ? false : null;
      return [
        { label: 'Открыть', icon: f.icon, run: () => goTop({ name: 'folder', id: f.id }) },
        ...(d.flagged || f.id === 'drafts' ? [] : [{ label: 'Отметить все прочитанными', icon: 'mailread', off: !!key && n === 0, run: () => void readAllIn({ kind: 'role', role: d.role }, lists, scope) }]),
        'sep',
        { label: 'Проверить почту', icon: 'refresh', off: !accounts || !!mail?.running, run: () => void api.mailSyncNow().catch((e) => setToast(message(e))) },
      ];
    };
    return navItem({ name: 'folder', id: f.id }, f.label, f.icon, n, menu);
  };
  // Свои папки показанного ящика (или всех) — по ящикам, в том порядке, в каком их отдало ядро; скрытые — только
  // когда их попросили показать.
  const scoped = tree.filter((x) => !scope || x.account === scope);
  const hiddenList = scoped.filter((b) => b.hidden);
  const treeGroups: [string, BoxFolder[]][] = [];
  for (const b of scoped.filter((x) => !x.hidden || hiddenOpen)) {
    const g = treeGroups.find(([email]) => email === b.email);
    if (g) g[1].push(b);
    else treeGroups.push([b.email, [b]]);
  }

  let body;
  if (!ready) body = <p className="muted">Открываю…</p>;
  else if (route.name === 'settings')
    body = (
      <Settings
        scheme={scheme}
        setScheme={setScheme}
        mode={mode}
        setMode={setMode}
        nav={nav}
        security={security}
        onSynced={() => setSynced((n) => n + 1)}
        synced={synced}
        onAccounts={() => setAccountsRev((n) => n + 1)}
        accounts={accounts}
        apart={apart}
        onApart={changeApart}
        reading={reading}
        onReading={setReading}
      />
    );
  else if (route.name === 'folders')
    body = (
      <Folders
        wide={wide}
        boxes={boxes}
        avatars={avatars}
        scope={scope}
        onScope={changeScope}
        synced={synced}
        mailRev={mailRev}
        rev={treeRev}
        apart={apart}
        unread={unread}
        onOpen={(id) => nav.go({ name: 'folder', id })}
        onOpenBox={(account, folder, title) => nav.go({ name: 'box', account, folder, title })}
        onNew={() => setCreating(true)}
        menuFor={boxMenu}
        onHide={hideFolder}
      />
    );
  else if (route.name === 'letter')
    body = (
      <Letter
        key={route.id}
        id={route.id}
        several={accounts > 1}
        onBack={nav.back}
        onCompose={reply}
        onGone={(text, jobs) => {
          setToast(text, jobs);
          nav.back();
        }}
        onChange={listChanged}
        toast={setToast}
      />
    );
  else if (route.name === 'compose') body = <Compose draft={route.draft} planned={route.planned ?? null} onClose={nav.back} toast={setToast} />;
  else if (route.name === 'box')
    body = (
      <Folder
        key={`${route.account}/${route.folder}`}
        id="inbox"
        box={{ account: route.account, name: route.folder, title: route.title }}
        apart={apart}
        synced={synced}
        accounts={accounts}
        mail={mail}
        mailRev={mailRev}
        onConnect={connect}
        // На компьютере свои папки — в меню слева, «Назад» не нужен.
        onBack={wide ? undefined : () => (history.length ? nav.back() : goTop({ name: 'folders' }))}
        onOpen={open}
        onCompose={reply}
        toast={setToast}
        {...listProps}
      />
    );
  else {
    // Рассылки снова во «Входящих» — их отдельной папки нет.
    const id = route.id === 'newsletters' && !apart ? 'inbox' : route.id;
    // На телефоне все папки, кроме «Входящих», открываются из «Папок» — у них сверху «Назад».
    const back = !wide && id !== 'inbox' ? () => (history.length ? nav.back() : goTop({ name: 'folders' })) : undefined;
    body = (
      <Folder
        key={id}
        id={id}
        apart={apart}
        newsUnread={unread.newsletters ?? 0}
        synced={synced}
        accounts={accounts}
        mail={mail}
        mailRev={mailRev}
        onConnect={connect}
        onBack={back}
        onOpen={open}
        onCompose={reply}
        onFolder={(f) => nav.go({ name: 'folder', id: f })}
        toast={setToast}
        {...listProps}
      />
    );
  }

  return (
    <div ref={root} className={wide ? 'app wide' : 'app phone'}>
      {wide && (
        <aside className="side" aria-label="Разделы">
          <p className="wordmark num">{NAME}</p>
          <button type="button" className="btn primary side-add" onClick={write}>
            <Icon name="pen" stroke={2} />
            <span>Написать</span>
          </button>
          <nav className="side-scroll" aria-label="Папки">
          {shownFolders(apart)
            .filter((f) => UPPER.includes(f.id))
            .map(navFolder)}
          <button
            type="button"
            className="navitem tree-head"
            aria-expanded={treeOpen}
            onClick={toggleTree}
            onContextMenu={(e) =>
              openMenu(e, 'Папки', [
                { label: treeOpen ? 'Свернуть список' : 'Развернуть список', icon: treeOpen ? 'up' : 'down', run: toggleTree },
                ...(hiddenList.length
                  ? [
                      {
                        label: hiddenOpen ? 'Не показывать скрытые' : `Показать скрытые (${hiddenList.length})`,
                        icon: hiddenOpen ? 'eyeoff' : 'eye',
                        run: () => {
                          setHiddenOpen(!hiddenOpen);
                          if (!treeOpen) toggleTree();
                        },
                      },
                    ]
                  : []),
                'sep',
                { label: 'Новая папка…', icon: 'folderplus', off: !accounts, run: () => setCreating(true) },
              ])
            }
          >
            <Icon name="folder" />
            <span>Папки</span>
            <Icon name={treeOpen ? 'up' : 'down'} size={16} stroke={2} style={{ color: 'var(--ink3)' }} />
          </button>
          {treeOpen && (
            <div className="tree" role="group" aria-label="Папки ящиков">
              {treeGroups.map(([email, items]) => (
                <Fragment key={email}>
                  {treeGroups.length > 1 && <p className="tree-box">{email}</p>}
                  {items.map((b) => {
                    const on = base.name === 'box' && base.account === b.account && base.folder === b.name;
                    return (
                      <button
                        key={`${b.account}/${b.name}`}
                        type="button"
                        className={`navitem sub${on ? ' on' : ''}${b.hidden ? ' hid' : ''}`}
                        aria-current={on ? 'page' : undefined}
                        title={b.hidden ? `${b.title} — скрыта` : b.title}
                        onClick={() => goTop({ name: 'box', account: b.account, folder: b.name, title: b.title })}
                        onContextMenu={(e) => openMenu(e, b.title, boxMenu(b))}
                      >
                        <Icon name={b.hidden ? 'eyeoff' : b.title === 'Отложенные' ? 'clock' : 'folder'} size={18} />
                        <span>{b.title}</span>
                        {b.unread > 0 && <span className="navcount num">{b.unread > 999 ? '999+' : b.unread}</span>}
                      </button>
                    );
                  })}
                </Fragment>
              ))}
              {hiddenList.length > 0 && (
                <button
                  type="button"
                  className="navitem sub tree-hidden"
                  aria-pressed={hiddenOpen}
                  onClick={() => setHiddenOpen(!hiddenOpen)}
                  title={hiddenOpen ? 'Не показывать скрытые папки' : 'Показать скрытые папки'}
                  onContextMenu={(e) =>
                    openMenu(e, 'Скрытые папки', [
                      { label: hiddenOpen ? 'Не показывать скрытые' : 'Показать скрытые', icon: hiddenOpen ? 'eyeoff' : 'eye', run: () => setHiddenOpen(!hiddenOpen) },
                      { label: hiddenList.length === 1 ? 'Вернуть в список папок' : 'Вернуть все в список папок', icon: 'eye', run: () => void unhideAll(hiddenList) },
                    ])
                  }
                >
                  <Icon name={hiddenOpen ? 'eyeoff' : 'eye'} size={18} />
                  <span>Скрытые ({hiddenList.length})</span>
                </button>
              )}
              {accounts > 0 ? (
                <button type="button" className="navitem sub tree-add" onClick={() => setCreating(true)}>
                  <Icon name="plus" size={18} stroke={2} />
                  <span>Новая папка</span>
                </button>
              ) : (
                <p className="tree-box">Появятся, когда подключите ящик</p>
              )}
            </div>
          )}
          {shownFolders(apart)
            .filter((f) => !UPPER.includes(f.id))
            .map(navFolder)}
          </nav>
          {/* Внизу всегда на виду: настройки и какой ящик показан. */}
          <div className="side-foot">
            {navItem({ name: 'settings' }, 'Настройки', 'settings')}
            {accounts > 0 && <ScopeSwitch accounts={boxes} avatars={avatars} scope={scope} onScope={changeScope} onAdd={connect} />}
          </div>
        </aside>
      )}
      {/* Границы колонок тянутся мышью: меню слева — от 200 точек, список рядом с письмом — от 300 (письму — от 380). */}
      {wide && (
        <Grip
          label="Ширина меню"
          cssVar="--side-w"
          value={cols.side ?? null}
          min={200}
          max={() => Math.min(420, window.innerWidth - 560)}
          measure={() => document.querySelector('.app.wide .side')?.getBoundingClientRect().width ?? 232}
          onSet={(px) => setCol('side', px)}
        />
      )}
      {paned ? (
        <main className="main split">
          <div className="split-list">
            <div className="inner">{body}</div>
          </div>
          <Grip
            label="Ширина списка писем"
            cssVar="--list-w"
            value={cols.list ?? null}
            min={300}
            max={() => (document.querySelector('.main.split')?.clientWidth ?? 1000) - 380}
            measure={() => document.querySelector('.split-list')?.getBoundingClientRect().width ?? 400}
            onSet={(px) => setCol('list', px)}
          />
          {/* Нажали в письмо — фокус у этой половины: стрелки и пробел листают письмо, а не список. */}
          <div className="split-letter" ref={pane} tabIndex={-1}>
            {peek !== null ? (
              <div className="inner">
                <Letter
                  key={peek}
                  id={peek}
                  pane
                  rev={paneRev}
                  several={accounts > 1}
                  onBack={closePane}
                  onCompose={reply}
                  onGone={(text, jobs) => {
                    setToast(text, jobs);
                    setPeek(null);
                    listChanged();
                  }}
                  onChange={listChanged}
                  toast={setToast}
                />
              </div>
            ) : (
              <div className="empty split-empty">
                <div className="empty-icon">
                  <Icon name="mailread" size={32} />
                </div>
                <p className="muted">Выберите письмо в списке — оно откроется здесь.</p>
              </div>
            )}
          </div>
        </main>
      ) : (
        <main className="main">
          <div className={`inner${showFab ? ' with-fab' : ''}`}>{body}</div>
        </main>
      )}
      {showFab && (
        <button type="button" className="fab" aria-label="Написать письмо" onClick={write}>
          <Icon name="pen" size={24} stroke={2} />
        </button>
      )}
      {!wide && (
        <nav className="bottomnav" aria-label="Разделы">
          {TABS.map((t) => {
            const on = tabOf(base) === t.id;
            return (
              <button key={t.id} type="button" className={on ? 'on' : ''} aria-current={on ? 'page' : undefined} onClick={() => goTop(t.route)}>
                <Icon name={t.icon} size={22} stroke={on ? 2 : 1.75} />
                <span>{t.label}</span>
              </button>
            );
          })}
          {/* Справа — какой ящик показан, когда ящиков несколько. */}
          {accounts > 1 && <ScopeTab accounts={boxes} avatars={avatars} scope={scope} onScope={changeScope} onAdd={connect} />}
        </nav>
      )}
      {keysOpen && !locked && <Keys onClose={() => setKeysOpen(false)} />}
      {creating && !locked && <NewFolder accounts={boxes} scope={scope} onClose={() => setCreating(false)} onDone={folderMade} />}
      {/* «Доступна версия X — Обновить»: проверка при запуске и раз в 6 часов. */}
      {!locked && <UpdateNotice api={api} />}
      {locked && lock && <LockScreen key={lockKey} status={lock} api={api} names={{ name: NAME, nameAcc: NAME_ACC }} onUnlocked={onUnlocked} />}
      {pinFlow && !locked && (
        <PinFlow
          api={api}
          mode={pinFlow}
          onClose={() => setPinFlow(null)}
          onDone={(st, text) => {
            setLock(st);
            setPinFlow(null);
            showToast({ text });
          }}
        />
      )}
      <ContextMenu />
      {toast &&
        (toast.undo || toast.act ? (
          <div className="toast with-action" role="status">
            <span>{toast.text}</span>
            <button
              type="button"
              className="toast-btn"
              onClick={() => {
                if (toast.undo) undo(toast.undo);
                else {
                  showToast(null);
                  toast.act?.run();
                }
              }}
            >
              {toast.undo ? 'Отменить' : toast.act?.label}
            </button>
          </div>
        ) : (
          <div className="toast" role="status" onClick={() => showToast(null)}>
            {toast.text}
          </div>
        ))}
    </div>
  );
}
