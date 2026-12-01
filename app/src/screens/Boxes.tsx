import { useEffect, useRef, useState, type ReactNode, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import { api, type AccountView } from '../api';
import { openMenu } from '../menu';
import { Icon } from '../ui';

/** Цвета значков-букв: приглушённые, различимые и в светлой, и в тёмной теме. */
const TONES = ['#4F7FA8', '#C26F24', '#4F8A6E', '#8A5BA8', '#B4565B', '#566671'];

/** Цвет значка — по адресу ящика: у одного ящика он всегда один и тот же. */
const tone = (id: string) => TONES[[...id].reduce((h, c) => (h * 31 + c.charCodeAt(0)) >>> 0, 7) % TONES.length];

/** Первая буква имени ящика, а без имени — адреса. */
const initial = (a: AccountView) => (a.name.trim() || a.email).trim().charAt(0).toUpperCase() || '?';

/** Значок ящика: снимок профиля (если служба его отдаёт), иначе буква в кружке своего цвета. */
export function Avatar({ account, src, size = 28 }: { account: AccountView; src?: string | null; size?: number }) {
  const style = { width: size, height: size, fontSize: Math.round(size * 0.46) };
  if (src) return <img className="avatar" src={src} alt="" style={style} />;
  return (
    <span className="avatar letter" aria-hidden="true" style={{ ...style, background: tone(account.id) }}>
      {initial(account)}
    </span>
  );
}

/** Несколько ящиков одним значком: значки внахлёст (не больше трёх). */
function Stack({ accounts, avatars, size }: { accounts: AccountView[]; avatars: Record<string, string | null>; size: number }) {
  return (
    <span className="avatar-stack" aria-hidden="true">
      {accounts.slice(0, 3).map((a) => (
        <Avatar key={a.id} account={a} src={avatars[a.id]} size={size} />
      ))}
    </span>
  );
}

/** Значки ящиков: загружаются один раз на каждый ящик (снимок есть не у всех — у остальных буква). */
export function useAvatars(accounts: AccountView[]): Record<string, string | null> {
  const [avatars, setAvatars] = useState<Record<string, string | null>>({});
  const ids = accounts.map((a) => a.id).join('|');
  useEffect(() => {
    let live = true;
    for (const a of accounts)
      api.accountAvatar(a.id).then(
        (src) => live && setAvatars((m) => (m[a.id] === src ? m : { ...m, [a.id]: src })),
        () => undefined,
      );
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ids]);
  return avatars;
}

type ScopeProps = {
  accounts: AccountView[];
  avatars: Record<string, string | null>;
  /** Какой ящик показан; null — все вместе. */
  scope: string | null;
  onScope: (id: string | null) => void;
  /** Подключить ещё ящик — Настройки → «Ящики». */
  onAdd: () => void;
};

/** Непрочитанные во «Входящих» каждого ящика и всех вместе — для списка ящиков. */
function useInboxCounts(accounts: AccountView[], on: boolean) {
  const [counts, setCounts] = useState<Record<string, number>>({});
  useEffect(() => {
    if (!on) return;
    let live = true;
    Promise.all([api.unread(null), ...accounts.map((a) => api.unread(a.id))]).then(
      ([all, ...each]) => live && setCounts(Object.fromEntries([['*', all.inbox ?? 0], ...accounts.map((a, i) => [a.id, each[i].inbox ?? 0])])),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [accounts, on]);
  return counts;
}

/** Строки выбора: «Все ящики» и каждый ящик с непрочитанными во «Входящих»; выбранный — с галочкой. */
function Choices({ accounts, avatars, scope, onScope, counts, role }: Omit<ScopeProps, 'onAdd'> & { counts: Record<string, number>; role?: 'menuitemradio' }) {
  const row = (id: string | null, picture: ReactNode, title: string, sub?: string) => {
    const on = scope === id;
    const n = counts[id ?? '*'] ?? 0;
    return (
      <button key={id ?? '*'} type="button" className={`scope-row${on ? ' on' : ''}`} role={role} aria-checked={role ? on : undefined} aria-pressed={role ? undefined : on} onClick={() => onScope(id)}>
        {picture}
        <span className="lines">
          <span className="title">{title}</span>
          {sub && <span className="sub">{sub}</span>}
        </span>
        {n > 0 && <span className="navcount num">{n > 999 ? '999+' : n}</span>}
        <span className="scope-check">{on && <Icon name="check" size={18} stroke={2.25} />}</span>
      </button>
    );
  };
  return (
    <>
      {row(null, <Stack accounts={accounts} avatars={avatars} size={22} />, 'Все ящики', 'письма всех ящиков вместе')}
      {accounts.map((a) => row(a.id, <Avatar account={a} src={avatars[a.id]} size={30} />, a.name.trim() || a.email, a.name.trim() ? a.email : a.title))}
    </>
  );
}

/** Внизу меню слева: какой ящик показан — один или все вместе. Нажатие открывает список ящиков вверх. */
export function ScopeSwitch({ accounts, avatars, scope, onScope, onAdd }: ScopeProps) {
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  const btn = useRef<HTMLButtonElement>(null);
  // Список шире меню слева: он — над кнопкой, от её левого края, по окну (меню слева его не обрезает).
  const [at, setAt] = useState<{ left: number; bottom: number; width: number } | null>(null);
  const toggle = () => {
    const r = btn.current?.getBoundingClientRect();
    if (r) setAt({ left: r.left, bottom: window.innerHeight - r.top + 6, width: Math.max(r.width, 300) });
    setOpen(!open);
  };
  const counts = useInboxCounts(accounts, open);
  useDismiss(open, () => setOpen(false), [box]);
  const current = accounts.find((a) => a.id === scope) ?? null;
  return (
    <div className="scope" ref={box}>
      {open && (
        <div className="menu scope-menu" role="menu" aria-label="Какой ящик показать" style={at ?? undefined}>
          <Choices
            accounts={accounts}
            avatars={avatars}
            scope={scope}
            counts={counts}
            role="menuitemradio"
            onScope={(id) => {
              onScope(id);
              setOpen(false);
            }}
          />
          <button
            type="button"
            role="menuitem"
            className="scope-add"
            onClick={() => {
              setOpen(false);
              onAdd();
            }}
          >
            <Icon name="plus" size={18} stroke={2} /> Подключить ящик
          </button>
        </div>
      )}
      <button
        ref={btn}
        type="button"
        className="scope-btn"
        aria-haspopup="menu"
        aria-expanded={open}
        title="Какой ящик показать"
        onClick={toggle}
        onContextMenu={(e) => {
          setOpen(false);
          openMenu(e, 'Какой ящик показать', [
            { label: 'Все ящики', checked: scope === null, run: () => onScope(null) },
            ...accounts.map((a) => ({ label: a.name.trim() || a.email, checked: scope === a.id, run: () => onScope(a.id) })),
            'sep',
            { label: 'Подключить ящик', icon: 'plus', run: onAdd },
          ]);
        }}
      >
        {current ? <Avatar account={current} src={avatars[current.id]} size={28} /> : <Stack accounts={accounts} avatars={avatars} size={22} />}
        <span className="scope-name">{current ? current.name.trim() || current.email : 'Все ящики'}</span>
        <Icon name={open ? 'down' : 'up'} size={18} stroke={2} />
      </button>
    </div>
  );
}

/** Всплывающий список закрывается нажатием мимо (мимо кнопки и самого списка) и клавишей Esc. */
function useDismiss(open: boolean, close: () => void, inside: RefObject<HTMLElement | null>[]) {
  useEffect(() => {
    if (!open) return;
    const outside = (e: PointerEvent) => !inside.some((r) => r.current?.contains(e.target as Node)) && close();
    const key = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      e.preventDefault();
      close();
    };
    document.addEventListener('pointerdown', outside);
    window.addEventListener('keydown', key, true);
    return () => {
      document.removeEventListener('pointerdown', outside);
      window.removeEventListener('keydown', key, true);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);
}

/**
 * Нижняя панель телефона, справа: какой ящик показан — его значок (или значки всех) и имя. Нажатие открывает
 * над панелью тот же выбор, что внизу меню на компьютере.
 */
export function ScopeTab({ accounts, avatars, scope, onScope, onAdd }: ScopeProps) {
  const [open, setOpen] = useState(false);
  const btn = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const [bottom, setBottom] = useState(0);
  const counts = useInboxCounts(accounts, open);
  useDismiss(open, () => setOpen(false), [btn, list]);
  const current = accounts.find((a) => a.id === scope) ?? null;
  const name = current ? current.name.trim() || current.email.split('@')[0] : 'Все ящики';
  return (
    <>
      <button
        ref={btn}
        type="button"
        className={`scope-tab${open ? ' on' : ''}`}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={`Какой ящик показать: ${current ? current.email : 'все ящики'}`}
        onClick={() => {
          const nav = btn.current?.closest('.bottomnav')?.getBoundingClientRect();
          setBottom(nav ? window.innerHeight - nav.top + 6 : 72);
          setOpen(!open);
        }}
      >
        {current ? <Avatar account={current} src={avatars[current.id]} size={24} /> : <Stack accounts={accounts} avatars={avatars} size={20} />}
        <span className="scope-tab-name">{name}</span>
      </button>
      {/* Список — вне нижней панели: её оформление кнопок его не трогает. */}
      {open &&
        createPortal(
          <div ref={list} className="menu scope-menu tab-menu" role="menu" aria-label="Какой ящик показать" style={{ bottom, right: 8, left: 'auto', width: 'min(340px, calc(100vw - 16px))' }}>
            <Choices
              accounts={accounts}
              avatars={avatars}
              scope={scope}
              counts={counts}
              role="menuitemradio"
              onScope={(id) => {
                onScope(id);
                setOpen(false);
              }}
            />
            <button
              type="button"
              role="menuitem"
              className="scope-add"
              onClick={() => {
                setOpen(false);
                onAdd();
              }}
            >
              <Icon name="plus" size={18} stroke={2} /> Подключить ящик
            </button>
          </div>,
          document.body,
        )}
    </>
  );
}

/** На телефоне — тот же выбор строками вверху экрана «Папки». */
export function ScopeList(props: Omit<ScopeProps, 'onAdd'>) {
  const counts = useInboxCounts(props.accounts, true);
  return (
    <nav className="folder-list scope-list" aria-label="Какой ящик показать">
      <Choices {...props} counts={counts} />
    </nav>
  );
}
