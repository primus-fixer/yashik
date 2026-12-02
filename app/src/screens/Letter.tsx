import { useEffect, useRef, useState, type MouseEvent as ReactMouseEvent, type ReactNode } from 'react';
import { api, isMobileApp, message, runsCode, type LetterView, type Person, type Plans, type ThreadLetter } from '../api';
import { overlayOpen, useKeys } from '../keys';
import { stored } from '@primus-fixer/kit/ui';
import { FOLDERS } from '../folders';
import { copy, openMenu, textItems, type MenuItem } from '../menu';
import ListBand from './ListBand';
import MovePicker from './MovePicker';
import SealBand from './SealBand';
import SetupBand from './SetupBand';
import { Header, Icon } from '../ui';
import When, { whenText } from './When';

const fullDate = (ts: number) => new Date(ts * 1000).toLocaleString('ru-RU', { day: 'numeric', month: 'long', year: 'numeric', hour: '2-digit', minute: '2-digit' });

/** Коротко: сегодня — время, в этом году — день и месяц, раньше — дата. */
const shortDate = (ts: number) => {
  const d = new Date(ts * 1000);
  const now = new Date();
  if (d.toDateString() === now.toDateString()) return d.toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit' });
  if (d.getFullYear() === now.getFullYear()) return d.toLocaleDateString('ru-RU', { day: 'numeric', month: 'short' });
  return d.toLocaleDateString('ru-RU');
};

const size = (n: number) => (n < 1024 ? `${n} Б` : n < 1024 * 1024 ? `${Math.round(n / 1024)} КБ` : `${(n / 1024 / 1024).toFixed(1).replace('.', ',')} МБ`);

/** Картинки из интернета в письмах: «auto» — сразу (кроме «Спама»), «button» — только по кнопке. Настройка устройства. */
export type Pictures = 'auto' | 'button';
export const IMAGES_KEY = 'yashik.images';
export const picturesMode = (): Pictures => (stored(IMAGES_KEY, 'auto') === 'button' ? 'button' : 'auto');

/** Письма с оформлением в тёмной теме: «dark» — перекрашены в тёмные цвета (так по умолчанию), «light» — как
 *  прислали, на белом. Настройка устройства. */
export type Look = 'dark' | 'light';
export const LOOK_KEY = 'yashik.look';
export const letterLook = (): Look => (stored(LOOK_KEY, 'dark') === 'light' ? 'light' : 'dark');

/** Тёмная ли тема сейчас: kit ставит её корню страницы (color-scheme). */
const darkTheme = () => document.documentElement.style.colorScheme === 'dark';

/**
 * Письмо уже оформлено тёмным: самый большой элемент с цветом фона — тёмный и занимает не меньше трети письма.
 * Перекрашивать такое — значит сделать его светлым.
 */
function darkDesign(d: Document): boolean {
  const view = d.defaultView;
  if (!view || !d.body) return false;
  let area = 0;
  let light = 1;
  for (const el of Array.from(d.body.querySelectorAll<HTMLElement>('*')).slice(0, 600)) {
    const m = /rgba?\((\d+), (\d+), (\d+)(?:, ([\d.]+))?\)/.exec(view.getComputedStyle(el).backgroundColor);
    if (!m || (m[4] !== undefined && Number(m[4]) < 0.5)) continue;
    const r = el.getBoundingClientRect();
    if (r.width * r.height > area) {
      area = r.width * r.height;
      light = (0.2126 * Number(m[1]) + 0.7152 * Number(m[2]) + 0.0722 * Number(m[3])) / 255;
    }
  }
  return light < 0.4 && area > 0.33 * d.documentElement.scrollWidth * d.documentElement.scrollHeight;
}

const who = (p: Person) => p.name || p.addr;

/** «Re: Re: Отчёт» → «Отчёт»: тема цепочки — без приставок ответа и пересылки. */
const bare = (s: string) => s.replace(/^\s*((re|fwd?|ответ|пересл)\s*(\[\d+\])?\s*:\s*)+/i, '').trim();

/** Где нажали правой кнопкой в тексте письма: точка окна, ссылка под указателем, выделенный текст. */
type BodyMenu = (at: { clientX: number; clientY: number; preventDefault: () => void }, href: string | null, selected: string) => void;

/** Долгое нажатие пальцем — выделение текста системой: его меню не заменяем. */
const byTouch = (e: Event, last: string) => ((e as PointerEvent).pointerType || last) === 'touch';

/** Текст письма со ссылками, которые открываются в браузере. */
function Text({ text, onMenu }: { text: string; onMenu?: BodyMenu }) {
  const parts = text.split(/(https?:\/\/[^\s<>"«»]+)/g);
  return (
    <div
      className="letter-text"
      onContextMenu={(e: ReactMouseEvent) => {
        if (!onMenu || byTouch(e.nativeEvent, '')) return;
        e.stopPropagation();
        onMenu(e, (e.target as Element).closest('a[href]')?.getAttribute('href') ?? null, window.getSelection()?.toString() ?? '');
      }}
    >
      {parts.map((p, i) =>
        /^https?:\/\//.test(p) ? (
          <a
            key={i}
            href={p}
            onClick={(e) => {
              e.preventDefault();
              api.letterLink(p.replace(/[.,;:!?)]+$/, '')).catch(() => undefined);
            }}
          >
            {p}
          </a>
        ) : (
          <span key={i}>{p}</span>
        ),
      )}
    </div>
  );
}

/**
 * HTML письма — в изолированной рамке: без скриптов, загрузки только картинок, если их разрешили. `dark` —
 * тёмная тема и письма в ней тёмные: письмо перекрашивается фильтром (светлое — тёмным, оттенки цветов те же),
 * картинки — обратно, как есть, чуть приглушённые; письмо, оформленное тёмным, остаётся как есть, на тёмном.
 * На печать — всегда как прислали.
 */
function Html({ html, images, dark, onMenu }: { html: string; images: boolean; dark: boolean; onMenu?: BodyMenu }) {
  const frame = useRef<HTMLIFrameElement>(null);
  const menu = useRef(onMenu);
  menu.current = onMenu;
  const doc = `<!doctype html><html${dark ? ' class="inv"' : ''}><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:${images ? ' https:' : ''}; style-src 'unsafe-inline'; font-src data:">
<style>html{background:#fff;color:#15232d}html,body{margin:0;padding:0;font:15px/1.5 'Golos Text','Segoe UI',Roboto,Arial,sans-serif;overflow-wrap:anywhere}
body{padding:16px}img{max-width:100%;height:auto}table{max-width:100%}a{color:#0e5a8a}
html.inv{filter:invert(.92) hue-rotate(180deg)}
html.inv img,html.inv video,html.inv picture,html.inv [style*="url(" i]{filter:invert(1) hue-rotate(180deg)}
html.inv [style*="url(" i] img{filter:none}
html.own{background:#141414;color:#e6e6e6}html.own a{color:#7fb6e6}
@media print{html.inv{filter:none}html.own{background:#fff;color:#15232d}}</style></head><body>${html}</body></html>`;
  const fit = () => {
    const f = frame.current;
    const d = f?.contentDocument;
    if (!f || !d) return;
    // Письмо уже тёмное — не перекрашивать (иначе оно станет светлым).
    if (dark && darkDesign(d)) d.documentElement.className = 'own';
    f.style.height = `${d.documentElement.scrollHeight}px`;
    // Ссылки — в браузер, а не в рамку.
    d.addEventListener('click', (e) => {
      const a = (e.target as HTMLElement | null)?.closest?.('a');
      if (!a) return;
      e.preventDefault();
      const href = a.getAttribute('href') ?? '';
      if (href) api.letterLink(href).catch(() => undefined);
    });
    // Правая кнопка в письме — меню «Ящика» (ссылка, выделенное, действия с письмом) у точки нажатия в окне.
    let last = 'mouse';
    d.addEventListener('pointerdown', (e) => void (last = e.pointerType), true);
    d.addEventListener('contextmenu', (e) => {
      if (!menu.current || byTouch(e, last)) return;
      const r = f.getBoundingClientRect();
      const href = (e.target as Element | null)?.closest?.('a[href]')?.getAttribute('href') ?? null;
      menu.current({ clientX: r.left + e.clientX, clientY: r.top + e.clientY, preventDefault: () => e.preventDefault() }, href, d.getSelection()?.toString() ?? '');
    });
    // Картинки догружаются — высота меняется.
    d.querySelectorAll('img').forEach((img) => img.addEventListener('load', () => (f.style.height = `${d.documentElement.scrollHeight}px`)));
  };
  return <iframe ref={frame} className={`letter-frame${dark ? ' dark' : ''}`} title="Письмо" sandbox="allow-same-origin" srcDoc={doc} onLoad={fit} />;
}

type Mode = 'reply' | 'all' | 'forward';

/**
 * Верх письма: поверх списка — «Назад» слева и кнопки письма справа; рядом со списком — кнопки письма
 * и за ними, в правом верхнем углу, «Закрыть письмо».
 */
function Top({ pane, onBack, right }: { pane?: boolean; onBack: () => void; right?: ReactNode }) {
  if (!pane) return <Header title="" onBack={onBack} right={right} />;
  return (
    <div className="topbar pane-top">
      <span />
      <span className="topbar-tools">
        {right}
        <button type="button" className="icon-btn pane-close" aria-label="Закрыть письмо" onClick={onBack}>
          <Icon name="x" size={22} stroke={2} />
        </button>
      </span>
    </div>
  );
}

type BodyProps = {
  id: number;
  /** Одно письмо — тема, кнопки «важное» и «удалить» в заголовке экрана; в цепочке — у каждого письма. */
  single: boolean;
  /** Письмо рядом со списком: клавиши действий — у списка, вверху — «Закрыть письмо». */
  pane?: boolean;
  /** Меняется — письмо перечитывается (отметки поменяли в списке). */
  rev?: number;
  onBack: () => void;
  onCompose: (mode: Mode, id: number) => void;
  /** Письмо ушло с экрана: удалено или отложено — и что об этом сказать. */
  onGone: (id: number, text: string, undo?: number[]) => void;
  /** Отложенные письма — у такого письма вместо «Отложить» видно, когда оно вернётся. */
  plans: Plans | null;
  /** Письмо открылось — прочитано; отметки поменялись. */
  onFlags?: (id: number, flags: LetterView['flags']) => void;
  toast: (text: string, undo?: number[]) => void;
  several: boolean;
  /** Заголовок письма в цепочке: нажатие сворачивает его. */
  head?: ReactNode;
};

/** Письмо целиком: кто и кому, картинки по нажатию, текст или HTML, вложения, ответ. */
function LetterBody({ id, single, pane, rev, onBack, onCompose, onGone, plans, onFlags, toast, several, head }: BodyProps) {
  const [l, setL] = useState<LetterView | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Попросили показать картинки; без этого — по настройке (сразу, а в «Спаме» — по кнопке).
  const [images, setImages] = useState(false);
  const [auto] = useState(() => picturesMode() === 'auto');
  // Тёмная тема и письма в ней тёмные (настройка «Вид»); у одного письма можно показать «как прислали».
  const [asSent, setAsSent] = useState(false);
  const [busy, setBusy] = useState(false);
  const [snoozing, setSnoozing] = useState(false);
  // «Ещё»: непрочитанным, в папку, в спам; «В папку…» — выбор папки.
  const [menu, setMenu] = useState(false);
  const [moving, setMoving] = useState(false);
  const anchor = useRef<HTMLSpanElement>(null);
  // Меню закрывается нажатием мимо него и клавишей Esc.
  useEffect(() => {
    if (!menu) return;
    const outside = (e: PointerEvent) => !anchor.current?.contains(e.target as Node) && setMenu(false);
    const key = (e: KeyboardEvent) => e.key === 'Escape' && setMenu(false);
    document.addEventListener('pointerdown', outside);
    window.addEventListener('keydown', key);
    return () => {
      document.removeEventListener('pointerdown', outside);
      window.removeEventListener('keydown', key);
    };
  }, [menu]);

  useEffect(() => {
    let live = true;
    api.letterOpen(id, images, auto).then(
      (v) => {
        if (!live) return;
        setL(v);
        onFlags?.(id, v.flags);
      },
      (e) => live && setError(message(e)),
    );
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id, images, rev]);

  const act = <T,>(f: () => Promise<T>, done?: (r: T) => void) => {
    setBusy(true);
    f()
      .then((r) => done?.(r))
      .catch((e) => toast(message(e)))
      .finally(() => setBusy(false));
  };

  // Клавиши одного письма (в цепочке у каждого письма свои кнопки): важное, непрочитанное, в папку, спам, удалить.
  // Рядом со списком эти клавиши — у списка: они работают с его строкой, а без неё — с открытым письмом.
  const flagToggle = () =>
    l &&
    act(() =>
      api.letterFlag(id, 'flagged', !l.flags.flagged).then((flags) => {
        setL({ ...l, flags });
        onFlags?.(id, flags);
      }),
    );
  const remove = () => l && act(() => api.letterDelete(id), (jobs) => onGone(id, 'Письмо удалено', jobs));
  const markUnread = () => act(() => api.lettersAct([id], null, 'unread'), () => onGone(id, 'Письмо отмечено непрочитанным'));
  const saveEml = () => act(() => api.letterSave(id).then((path) => toast(`Сохранено: ${path}`)));
  const print = () => window.setTimeout(() => window.print(), 50);
  // Письмо с оформлением в тёмной теме перекрашено — у него «Показать как прислали» (и обратно).
  const darkLetter = !!l?.html && darkTheme() && letterLook() === 'dark';
  const lookLabel = asSent ? 'Показать тёмным' : 'Показать как прислали';
  const spam = () => {
    if (!l || ['drafts', 'sent', 'trash'].includes(l.role)) return;
    const back = l.role === 'junk';
    act(() => api.lettersAct([id], null, back ? 'notspam' : 'spam'), (r) => onGone(id, back ? 'Письмо перенесено во «Входящие»' : 'Письмо перенесено в «Спам»', r.undo));
  };
  useKeys(
    {
      KeyS: () => void flagToggle(),
      'Shift+KeyU': () => void (l && act(() => api.lettersAct([id], null, 'unread'), () => onGone(id, 'Письмо отмечено непрочитанным'))),
      KeyV: () => void (l && l.role !== 'drafts' && setMoving(true)),
      'Shift+Digit1': spam,
      Delete: () => void remove(),
      'Shift+Digit3': () => void remove(),
    },
    single && !pane && !!l && !busy,
  );

  const snoozed = l?.message_id ? plans?.snoozes.find((z) => z.message_id === l.message_id && z.account === l.account.toLowerCase()) : undefined;
  const canSnooze = !!l?.message_id && !snoozed && !['trash', 'junk', 'drafts'].includes(l.role);
  const tools = l && (
    <span className="topbar-tools">
      {canSnooze && (
        <button type="button" className="icon-btn" aria-label="Отложить" aria-expanded={snoozing} disabled={busy} onClick={() => setSnoozing(!snoozing)}>
          <Icon name="clock" size={22} />
        </button>
      )}
      <button
        type="button"
        className="icon-btn"
        aria-label={l.flags.flagged ? 'Снять отметку «важное»' : 'Отметить важным'}
        aria-pressed={l.flags.flagged}
        disabled={busy}
        onClick={flagToggle}
      >
        <Icon name="star" size={22} style={l.flags.flagged ? { color: 'var(--work)', fill: 'currentColor' } : undefined} />
      </button>
      <button type="button" className="icon-btn" aria-label={l.role === 'trash' ? 'Удалить насовсем' : 'Удалить'} disabled={busy} onClick={remove}>
        <Icon name="trash" size={22} />
      </button>
      <span className="menu-anchor" ref={anchor}>
        <button type="button" className="icon-btn" aria-label="Ещё" aria-haspopup="menu" aria-expanded={menu} disabled={busy} onClick={() => setMenu(!menu)}>
          <Icon name="more" size={22} stroke={2.5} />
        </button>
        {menu && (
          <span className="menu" role="menu" onClick={() => setMenu(false)}>
            <button type="button" role="menuitem" onClick={markUnread}>
              <Icon name="mailunread" size={18} /> Отметить непрочитанным
            </button>
            {l.role !== 'drafts' && (
              <button type="button" role="menuitem" onClick={() => setMoving(true)}>
                <Icon name="move" size={18} /> В папку…
              </button>
            )}
            {darkLetter && (
              <button type="button" role="menuitem" onClick={() => setAsSent(!asSent)}>
                <Icon name="eye" size={18} /> {lookLabel}
              </button>
            )}
            <button type="button" role="menuitem" onClick={saveEml}>
              <Icon name="download" size={18} /> Сохранить письмо (.eml)
            </button>
            {!isMobileApp && (
              <button type="button" role="menuitem" onClick={print}>
                <Icon name="print" size={18} /> Напечатать
              </button>
            )}
            {l.role === 'junk' ? (
              <button type="button" role="menuitem" onClick={spam}>
                <Icon name="inbox" size={18} /> Не спам
              </button>
            ) : (
              !['drafts', 'sent', 'trash'].includes(l.role) && (
                <button type="button" role="menuitem" onClick={spam}>
                  <Icon name="spam" size={18} /> Это спам
                </button>
              )
            )}
          </span>
        )}
      </span>
    </span>
  );

  const others = l ? [...l.to, ...l.cc].filter((p) => p.addr.toLowerCase() !== l.account.toLowerCase()) : [];
  // Контекстное меню письма: сверху — то, на чём нажали (ссылка, выделенный текст, адрес, вложение), ниже —
  // действия с письмом, как у кнопок вверху и внизу.
  const letterItems = (): MenuItem[] =>
    l
      ? [
          { label: 'Ответить', icon: 'reply', run: () => onCompose('reply', id) },
          ...(others.length > 1 ? [{ label: 'Ответить всем', icon: 'replyall', run: () => onCompose('all', id) }] : []),
          { label: 'Переслать', icon: 'forward', run: () => onCompose('forward', id) },
          'sep',
          { label: l.flags.flagged ? 'Снять «Важное»' : 'Отметить важным', icon: 'star', off: busy, run: () => void flagToggle() },
          { label: 'Отметить непрочитанным', icon: 'mailunread', off: busy, run: markUnread },
          ...(l.role !== 'drafts' ? [{ label: 'В папку…', icon: 'move', off: busy, run: () => setMoving(true) }] : []),
          ...(darkLetter ? [{ label: lookLabel, icon: 'eye', run: () => setAsSent(!asSent) }] : []),
          { label: 'Сохранить письмо (.eml)', icon: 'download', off: busy, run: saveEml },
          ...(isMobileApp ? [] : [{ label: 'Напечатать', icon: 'print', run: print }]),
          'sep',
          { label: l.role === 'trash' ? 'Удалить насовсем' : 'Удалить', icon: 'trash', danger: true, off: busy, run: () => void remove() },
        ]
      : [];
  const bodyMenu: BodyMenu = (at, href, selected) => openMenu(at, l?.subject || 'Письмо', [...textItems(href, selected), 'sep', ...letterItems()]);
  const peopleMenu = (e: ReactMouseEvent, people: Person[]) => {
    const sel = window.getSelection()?.toString() ?? '';
    openMenu(e, 'Адреса', [
      ...(sel.trim() ? textItems(null, sel) : []),
      people.length === 1
        ? { label: 'Копировать адрес', icon: 'copy', run: () => copy(people[0].addr) }
        : { label: 'Копировать адреса', icon: 'copy', run: () => copy(people.map((p) => p.addr).join(', ')) },
      ...(people.length === 1 && people[0].name ? [{ label: 'Копировать имя и адрес', icon: 'copy', run: () => copy(`${people[0].name} <${people[0].addr}>`) }] : []),
      'sep',
      ...letterItems(),
    ]);
  };
  return (
    <>
      {single && <Top pane={pane} onBack={onBack} right={tools} />}
      {head}
      {moving && l && (
        <MovePicker
          account={l.account}
          current={l.folder}
          busy={busy}
          onCancel={() => setMoving(false)}
          onPick={(t, title) => act(() => api.lettersAct([id], null, 'move', t.name), (r) => onGone(id, `Письмо перенесено в «${title}»`, r.undo))}
        />
      )}
      {snoozing && l && (
        <When
          title="Отложить письмо до"
          busy={busy}
          onCancel={() => setSnoozing(false)}
          onPick={(ts) => act(() => api.letterSnooze(id, ts), () => onGone(id, `Письмо вернётся ${whenText(ts)}`))}
        />
      )}
      {snoozed && l && (
        <div className="letter-images">
          <span className="small muted">
            Отложено — вернётся {FOLDERS.find((x) => x.role === 'inbox') && snoozed.back_to.toUpperCase() === 'INBOX' ? 'во «Входящие»' : 'в свою папку'} {whenText(snoozed.until)}.
          </span>
          <button type="button" className="link-btn" disabled={busy} onClick={() => act(() => api.letterUnsnooze(l.account, snoozed.message_id), () => onGone(id, 'Письмо возвращается'))}>
            Вернуть сейчас
          </button>
        </div>
      )}
      {error && <p className="warn-text">{error}</p>}
      {!l && !error && <p className="muted">Открываю письмо…</p>}
      {l && (
        <>
          <div className="stack-s">
            {single && <h1 className="letter-subject">{l.subject || '(без темы)'}</h1>}
            <div className="letter-meta">
              {single && (
                <p onContextMenu={(e) => peopleMenu(e, [l.from])}>
                  <b>{who(l.from)}</b>
                  {l.from.name && <span className="muted"> {l.from.addr}</span>}
                </p>
              )}
              {l.to.length > 0 && (
                <p className="small muted" onContextMenu={(e) => peopleMenu(e, l.to)}>
                  кому: {l.to.map(who).join(', ')}
                </p>
              )}
              {l.cc.length > 0 && (
                <p className="small muted" onContextMenu={(e) => peopleMenu(e, l.cc)}>
                  копия: {l.cc.map(who).join(', ')}
                </p>
              )}
              {single ? (
                <p className="small muted">
                  {l.date ? fullDate(l.date) : ''}
                  {several && ` · ${l.account}`}
                </p>
              ) : (
                several && <p className="small muted">{l.account}</p>
              )}
            </div>
          </div>

          <SealBand seal={l.seal} trust={l.trust} />

          {l.setup && <SetupBand id={id} setup={l.setup} toast={toast} />}

          {l.list && <ListBand id={id} account={l.account} list={l.list} toast={toast} onDone={(at) => l.list && setL({ ...l, list: { ...l.list, unsubscribed: at } })} />}

          {l.images_blocked && (
            <div className="letter-images">
              <span className="small muted">{l.role === 'junk' && auto ? 'В «Спаме» картинки из интернета скрыты' : 'Картинки из интернета скрыты'}: по ним отправитель узнаёт, что письмо открыто.</span>
              <button type="button" className="link-btn" onClick={() => setImages(true)}>
                Показать картинки
              </button>
            </div>
          )}

          {l.html ? <Html html={l.html} images={images || (auto && l.role !== 'junk')} dark={darkLetter && !asSent} onMenu={bodyMenu} /> : <Text text={l.text} onMenu={bodyMenu} />}

          {l.attachments.length > 0 && (
            <div className="folder-list">
              {l.attachments.map((a) => (
                <div
                  key={a.index}
                  className="folder-row attach-row"
                  onContextMenu={(e) =>
                    openMenu(e, a.name, [
                      ...(!isMobileApp && !runsCode(a.name) ? [{ label: 'Открыть', icon: 'external', off: busy, run: () => act(() => api.attachmentOpen(id, a.index)) }] : []),
                      { label: 'Сохранить', icon: 'download', off: busy, run: () => act(() => api.attachmentSave(id, a.index).then((path) => toast(`Сохранено: ${path}`))) },
                      { label: 'Копировать имя файла', icon: 'copy', run: () => copy(a.name) },
                    ])
                  }
                >
                  <Icon name="clip" />
                  <span className="lines">
                    <span className="title">{a.name}</span>
                    <span className="sub">
                      {size(a.size)}
                      {runsCode(a.name) && <span className="attach-warn"> · запускает программу — только сохранить</span>}
                    </span>
                  </span>
                  <span className="attach-actions">
                    {!isMobileApp && !runsCode(a.name) && (
                      <button type="button" className="link-btn" disabled={busy} onClick={() => act(() => api.attachmentOpen(id, a.index))}>
                        Открыть
                      </button>
                    )}
                    <button type="button" className="link-btn" disabled={busy} onClick={() => act(() => api.attachmentSave(id, a.index).then((path) => toast(`Сохранено: ${path}`)))}>
                      Сохранить
                    </button>
                  </span>
                </div>
              ))}
            </div>
          )}

          <div className="key-actions letter-actions">
            <button type="button" className="btn primary small" onClick={() => onCompose('reply', id)}>
              Ответить
            </button>
            {others.length > 1 && (
              <button type="button" className="btn line small" onClick={() => onCompose('all', id)}>
                Ответить всем
              </button>
            )}
            <button type="button" className="btn line small" onClick={() => onCompose('forward', id)}>
              Переслать
            </button>
            {!single && <span className="letter-tools">{tools}</span>}
          </div>
        </>
      )}
    </>
  );
}

type Props = {
  id: number;
  /** Письмо рядом со списком, а не поверх него. */
  pane?: boolean;
  /** Меняется — цепочка перечитывается (отметки поменяли в списке). */
  rev?: number;
  onBack: () => void;
  /** Ответить, ответить всем, переслать — открыть новое письмо. */
  onCompose: (mode: Mode, id: number) => void;
  /** Цепочка опустела (письмо удалено или отложено) — вернуться к списку и сказать об этом. */
  onGone: (text: string, undo?: number[]) => void;
  /** Письма цепочки прочитали, отметили или одно из них убрали — списку и счётчикам перечитаться. */
  onChange?: () => void;
  toast: (text: string, undo?: number[]) => void;
  /** Подключено несколько ящиков — показать, в каком письмо. */
  several: boolean;
};

const plural = (n: number) => {
  const d = n % 10;
  const h = n % 100;
  if (d === 1 && h !== 11) return 'письмо';
  if (d >= 2 && d <= 4 && (h < 12 || h > 14)) return 'письма';
  return 'писем';
};

/** Открытое письмо, а если оно в цепочке — вся цепочка: непрочитанные и последнее развёрнуты, остальные — строкой. */
export default function Letter({ id, pane, rev = 0, onBack, onCompose, onGone, onChange, toast, several }: Props) {
  const [items, setItems] = useState<ThreadLetter[] | null>(null);
  const [open, setOpen] = useState<number[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [plans, setPlans] = useState<Plans | null>(null);
  // Цепочку перечитали (rev) — развёрнутые письма остаются как были.
  const loaded = useRef(false);

  useEffect(() => {
    api.plans().then(setPlans, () => undefined);
  }, [id]);

  useEffect(() => {
    let live = true;
    api.threadOpen(id).then(
      (list) => {
        if (!live) return;
        setItems(list);
        if (loaded.current) return;
        loaded.current = true;
        setOpen(list.filter((l, i) => !l.flags.seen || l.id === id || i === list.length - 1).map((l) => l.id));
      },
      (e) => live && setError(message(e)),
    );
    return () => {
      live = false;
    };
  }, [id, rev]);

  const gone = (lid: number, text: string, undo?: number[]) => {
    const rest = (items ?? []).filter((l) => l.id !== lid);
    if (rest.length === 0) return onGone(text, undo);
    toast(text, undo);
    setItems(rest);
    onChange?.();
  };
  // Письмо открылось (прочитано) или его отметили: списку — перечитаться, если что-то поменялось.
  const flags = (lid: number, f: ThreadLetter['flags']) => {
    const was = items?.find((l) => l.id === lid)?.flags;
    setItems((list) => list && list.map((l) => (l.id === lid ? { ...l, flags: f } : l)));
    if (!was || was.seen !== f.seen || was.flagged !== f.flagged) onChange?.();
  };
  const toggle = (lid: number) => setOpen((o) => (o.includes(lid) ? o.filter((x) => x !== lid) : [...o, lid]));
  // R, A, F — ответ на последнее письмо цепочки; U и Esc — к списку (Esc сначала закрывает меню и выборы,
  // а рядом со списком — ещё и выбор писем в нём).
  const last = items?.[items.length - 1]?.id;
  useKeys(
    {
      KeyR: () => void (last && onCompose('reply', last)),
      KeyA: () => void (last && onCompose('all', last)),
      KeyF: () => void (last && onCompose('forward', last)),
      KeyU: () => onBack(),
      Escape: () => (overlayOpen() || (pane && document.querySelector('.select-bar')) ? false : onBack()),
    },
    !!items,
  );

  if (error || !items)
    return (
      <div className="stack letter">
        <Top pane={pane} onBack={onBack} />
        {error ? <p className="warn-text">{error}</p> : <p className="muted">Открываю письмо…</p>}
      </div>
    );

  if (items.length === 1)
    return (
      <div className="stack letter">
        <LetterBody id={items[0].id} single pane={pane} rev={rev} onBack={onBack} onCompose={onCompose} onGone={gone} plans={plans} onFlags={flags} toast={toast} several={several} />
      </div>
    );

  return (
    <div className="stack letter">
      <Top pane={pane} onBack={onBack} />
      <div className="stack-s">
        <h1 className="letter-subject">{bare(items[0].subject) || '(без темы)'}</h1>
        <p className="small muted">
          {items.length} {plural(items.length)}
        </p>
      </div>
      <div className="thread">
        {items.map((l) => {
          const expanded = open.includes(l.id);
          const head = (
            <button type="button" className={`thread-head${l.flags.seen ? '' : ' unread'}`} aria-expanded={expanded} onClick={() => toggle(l.id)}>
              <span className="lines">
                <span className="title">
                  {who(l.from)}
                  {expanded && l.from.name && <span className="muted"> {l.from.addr}</span>}
                </span>
                {!expanded && <span className="sub">{l.snippet || l.recipients || ' '}</span>}
              </span>
              <span className="mail-meta">
                <span>{shortDate(l.date)}</span>
                <span className="mail-icons">
                  {l.flags.flagged && <Icon name="star" size={14} />}
                  {l.attachments && <Icon name="clip" size={14} />}
                </span>
              </span>
            </button>
          );
          return (
            <section key={l.id} className={`thread-letter${expanded ? ' open' : ''}`}>
              {expanded ? <LetterBody id={l.id} single={false} pane={pane} rev={rev} onBack={onBack} onCompose={onCompose} onGone={gone} plans={plans} onFlags={flags} toast={toast} several={several} head={head} /> : head}
            </section>
          );
        })}
      </div>
    </div>
  );
}
