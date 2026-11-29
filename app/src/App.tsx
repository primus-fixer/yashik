import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { LockScreen, PinFlow, applyTheme, store, stored, type PinMode, type ThemeMode } from '@primus-fixer/kit/ui';
import { api, LOCKED, message, type Draft, type Later, type LockStatus, type MailStatus, type MessageRow } from './api';
import { Icon, NAME, NAME_ACC } from './ui';
import { shownFolders, type FolderId } from './folders';
import Compose from './screens/Compose';
import Keys from './screens/Keys';
import { useKeys } from './keys';
import Folder from './screens/Folder';
import Letter from './screens/Letter';
import Folders from './screens/Folders';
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

/** Меню слева на компьютере: общие папки («Рассылки» — если они отдельно), свои папки ящиков, настройки. */
const menu = (apart: boolean): { route: Route; label: string; icon: string }[] => [
  ...shownFolders(apart).map((f) => ({ route: { name: 'folder', id: f.id } as Route, label: f.label, icon: f.icon })),
  { route: { name: 'folders' }, label: 'Папки', icon: 'folder' },
  { route: { name: 'settings' }, label: 'Настройки', icon: 'settings' },
];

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

function useWide(): boolean {
  const query = '(min-width: 900px)';
  const [wide, setWide] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const mq = window.matchMedia(query);
    const on = () => setWide(mq.matches);
    mq.addEventListener('change', on);
    return () => mq.removeEventListener('change', on);
  }, []);
  return wide;
}

export default function App() {
  const [route, setRoute] = useState<Route>(INBOX);
  const [history, setHistory] = useState<Route[]>([]);
  // Подсказка внизу; у удаления и переноса — «Отменить» (номера действий в очереди).
  const [toast, showToast] = useState<{ text: string; undo?: number[] } | null>(null);
  // Пришли записи с другого устройства: экраны перечитывают данные.
  const [synced, setSynced] = useState(0);
  // Вход по PIN-коду: состояние, экран входа поверх всего, экраны «задать/сменить PIN».
  const [lock, setLock] = useState<LockStatus | null>(null);
  const [locked, setLocked] = useState(false);
  const lockedRef = useRef(false);
  const [lockKey, setLockKey] = useState(0);
  const [pinFlow, setPinFlow] = useState<PinMode | null>(null);
  const [ready, setReady] = useState(false);
  // Сколько ящиков подключено: от этого — что показывать в пустой папке.
  const [accounts, setAccounts] = useState(0);
  const [accountsRev, setAccountsRev] = useState(0);
  // Загрузка писем: состояние и счётчик её событий (по нему списки перечитываются), непрочитанные по папкам.
  const [mail, setMail] = useState<MailStatus | null>(null);
  const [mailRev, setMailRev] = useState(0);
  const [unread, setUnread] = useState<Record<string, number>>({});
  // Рассылки — отдельно от личных писем (настройка устройства).
  const [apart, setApart] = useState(true);
  const [scheme, setScheme] = useState(() => stored('yashik.scheme', 'shield'));
  const [mode, setMode] = useState<ThemeMode>(() => stored('yashik.mode', 'system') as ThemeMode);
  const wide = useWide();

  useEffect(() => {
    applyTheme(scheme, mode);
    store('yashik.scheme', scheme);
    store('yashik.mode', mode);
  }, [scheme, mode]);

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
      (list) => setAccounts(list.length),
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
    api.unread().then(setUnread, () => undefined);
  }, [ready, synced, accountsRev, mailRev, apart]);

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
    const id = window.setTimeout(() => showToast(null), toast.undo ? 5000 : 4500);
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
        document.querySelector('.main')?.scrollTo(0, 0);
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
    document.querySelector('.main')?.scrollTo(0, 0);
  };

  /** Настройки, раздел «Ящики» — открытым. */
  const connect = () => {
    store('cut.accounts', '1');
    goTop({ name: 'settings' });
    window.setTimeout(() => document.getElementById('accounts')?.scrollIntoView({ block: 'start' }), 50);
  };
  /** Новое письмо — от первого ящика; пока ящиков нет, писать не с чего. */
  const write = () => {
    if (!accounts) return setToast('Сначала подключите ящик: Настройки → Ящики');
    api.composeNew().then((draft) => nav.go({ name: 'compose', draft }), (e) => setToast(message(e)));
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
    else nav.go({ name: 'letter', id: row.id });
  };
  // Меню и нижняя панель подсвечивают раздел, из которого открыли письмо.
  const base = route.name === 'letter' || route.name === 'compose' ? (history[0] ?? INBOX) : route;
  const showFab = !wide && (route.name === 'folder' || route.name === 'folders' || route.name === 'box');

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
      />
    );
  else if (route.name === 'folders')
    body = (
      <Folders
        wide={wide}
        accounts={accounts}
        synced={synced}
        mailRev={mailRev}
        apart={apart}
        unread={unread}
        onOpen={(id) => nav.go({ name: 'folder', id })}
        onOpenBox={(account, folder, title) => nav.go({ name: 'box', account, folder, title })}
      />
    );
  else if (route.name === 'letter')
    body = (
      <Letter
        key={route.id}
        id={route.id}
        several={accounts > 1}
        onBack={nav.back}
        onCompose={(mode, lid) => api.composeReply(lid, mode).then((draft) => nav.go({ name: 'compose', draft }), (e) => setToast(message(e)))}
        onGone={(text, jobs) => {
          setToast(text, jobs);
          nav.back();
        }}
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
        onBack={() => (history.length ? nav.back() : goTop({ name: 'folders' }))}
        onOpen={open}
        toast={setToast}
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
        onFolder={(f) => nav.go({ name: 'folder', id: f })}
        toast={setToast}
      />
    );
  }

  return (
    <div className={wide ? 'app wide' : 'app phone'}>
      {wide && (
        <aside className="side" aria-label="Разделы">
          <p className="wordmark num">{NAME}</p>
          <button type="button" className="btn primary side-add" onClick={write}>
            <Icon name="pen" stroke={2} />
            <span>Написать</span>
          </button>
          {menu(apart).map((m) => {
            const on = same(base, m.route);
            const key = m.route.name === 'folder' ? COUNTED[m.route.id] : undefined;
            const count = key ? unread[key] ?? 0 : 0;
            return (
              <button key={m.label} type="button" className={`navitem${on ? ' on' : ''}`} aria-current={on ? 'page' : undefined} onClick={() => goTop(m.route)}>
                <Icon name={m.icon} />
                <span>{m.label}</span>
                {count > 0 && <span className="navcount num">{count > 999 ? '999+' : count}</span>}
              </button>
            );
          })}
        </aside>
      )}
      <main className="main">
        <div className={`inner${showFab ? ' with-fab' : ''}`}>{body}</div>
      </main>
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
        </nav>
      )}
      {keysOpen && !locked && <Keys onClose={() => setKeysOpen(false)} />}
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
      {toast &&
        (toast.undo ? (
          <div className="toast with-action" role="status">
            <span>{toast.text}</span>
            <button type="button" className="toast-btn" onClick={() => undo(toast.undo ?? [])}>
              Отменить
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
