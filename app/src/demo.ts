// Демо в браузере (`npm run dev`): те же команды, что у приложения, но в памяти — для разработки экранов
// без Tauri. Связи по Wi-Fi и облака здесь нет: разделы показывают, как они выглядят.
import type { AccountView, Api, Background, BackupLast, BackupStatus, Draft, Keep, Later, LetterView, LockStatus, MessageRow, Snooze } from './api';
import { providerOf } from './providers';
import type { CloudStatus, LanView } from '@primus-fixer/kit/ui';

let pin: string | null = null;
let locked = false;
let recovering = false;

const lockView = (error: string | null = null): LockStatus => ({
  pin: !!pin,
  locked,
  bio: false,
  bio_ready: false,
  bio_kind: '',
  recover: '',
  wait: 0,
  left: 5,
  recovery: false,
  key: 'demo',
  notice: null,
  error,
});

const LAN: LanView = { name: 'Демо', hosts: ['192.168.1.20'], code: null, note: null, peers: [], nearby: [] };
let lan: LanView = { ...LAN };

const CLOUD_OFF: CloudStatus = {
  desktop: true,
  providers: [
    { code: 'yadisk', title: 'Яндекс Диск', kind: 'password' },
    { code: 'webdav', title: 'Другой сервер WebDAV', kind: 'password' },
  ],
  state: 'off',
  provider: null,
  title: null,
  login: null,
  dav: null,
  cloud_exists: false,
  backup_password: false,
  every: 'auto',
  running: false,
  progress: null,
  last: null,
  error: null,
  key_pending: false,
  notice: null,
};
let cloud: CloudStatus = { ...CLOUD_OFF };

// Ящики: в демо вход «проверяется» без сети; пароль «wrong» — как будто сервер не пустил.
let accounts: AccountView[] = [];

// Сколько писем хранить целиком (настройка устройства).
let keep: Keep = 'month';

// Рассылки отдельно от личных писем (настройка устройства) и от каких уже отписались.
let listsApart = true;
const unsubscribed: Record<string, number> = {};

// Шифрование: свои ключи ящиков и ключи собеседников (в приложении — записи kit на всех устройствах).
const demoFingerprint = () =>
  Array.from({ length: 10 }, () =>
    Math.floor(Math.random() * 0xffff)
      .toString(16)
      .toUpperCase()
      .padStart(4, '0'),
  ).join(' ');
const ownKeys: Record<string, { fingerprint: string; created: number }> = {};
let peers = [
  { addr: 'boris@example.com', fingerprint: '3F2A 91C4 7D10 BB82 0E5C 44A9 D2F1 6C3E 8A07 5B19', mutual: true, at: Math.floor(Date.now() / 1000) - 8 * 3600, verified: false, changed: false },
  { addr: 'shchukin@example.com', fingerprint: '9C41 0D7E A2B3 55F8 61C0 7E22 B9D4 03AF 1E6B C870', mutual: false, at: Math.floor(Date.now() / 1000) - 40 * 86400, verified: false, changed: true },
];
// QR-код в демо — картинка-заглушка: настоящий рисует приложение.
const DEMO_QR =
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 29 29" width="232" height="232"><rect width="29" height="29" fill="#fff"/><path d="M1 1h7v7H1zM21 1h7v7h-7zM1 21h7v7H1z" fill="none" stroke="#15232D" stroke-width="1"/><path d="M3 3h3v3H3zM23 3h3v3h-3zM3 23h3v3H3zM10 10h2v2h-2zM14 12h3v2h-3zM12 16h2v3h-2zM17 17h3v2h-3zM20 21h2v4h-2zM24 12h2v3h-2z" fill="#15232D"/></svg>';
// Письма-образцы, которые пришли зашифрованными.
const SEALED = new Set(['Договор: правки']);

// Коннектор для Claude (в демо — как на компьютере, с примером обращений).
let claudeOn = false;
let claudeWrite = false;
let claudeBoxes: string[] | null = null;
const claude = () => ({
  desktop: true,
  on: claudeOn,
  write: claudeWrite,
  boxes: accounts.map((a) => ({ account: a.id, email: a.email, visible: claudeBoxes === null || claudeBoxes.includes(a.id) })),
  actions: claudeOn
    ? [
        { id: 3, at: Math.floor(Date.now() / 1000) - 120, tool: 'mail_draft', text: 'Claude подготовил черновик «Re: Отчёт за ноябрь»' },
        { id: 2, at: Math.floor(Date.now() / 1000) - 300, tool: 'mail_read', text: 'Claude прочитал письмо «Отчёт за ноябрь»' },
        { id: 1, at: Math.floor(Date.now() / 1000) - 320, tool: 'mail_search', text: 'Claude искал «отчёт ноябрь»' },
      ]
    : [],
});

// Подписи ящиков и шаблоны писем.
const demoSignatures: Record<string, string> = {};
let demoTemplates: { id: string; title: string; subject: string; body: string; updated: number }[] = [
  { id: 't1', title: 'Счёт отправлен', subject: 'Счёт за услуги', body: 'Добрый день!\n\nСчёт во вложении. Оплатить можно до конца месяца.\n', updated: 0 },
];

// Уведомления и трей (в демо — как на компьютере).
// Демо — как на компьютере (трей); на узком окне — как на телефоне: режим почты в фоне вместо трея.
const phoneDemo = !window.matchMedia('(min-width: 900px)').matches;
let background: Background = { notify: true, tray: phoneDemo ? null : true, autostart: phoneDemo ? null : false, mode: phoneDemo ? 'open' : null };

// Резервная копия в демо — понарошку: файл не пишется, восстановление не работает.
const BACKUP_DIR = 'Документы/Ящик — копии';
let backup: BackupStatus = { desktop: !phoneDemo, password: false, dir: BACKUP_DIR, chosen: false, every: 'day', keep: 14, last: null, shared: null, error: null, running: false, cloud: false };
const backupView = (): BackupStatus => ({ ...backup, keep: backup.every === 'week' ? 8 : 14 });
const NO_RESTORE = 'В демо восстановление не работает';

// Отложенные и письма на потом (в приложении — записи kit на всех устройствах).
let snoozes: Snooze[] = [];
let laters: Later[] = [];

// Письма-образцы для экранов: появляются, когда подключён хотя бы один ящик. Последнее — имя рассылки.
const SAMPLE: [string, string, string, number, boolean, boolean, string, number, string | null][] = [
  ['inbox', 'Андрей Щукин', 'Re: Отчёт за ноябрь', 0.1, false, true, 'Добрый день! Во вложении — отчёт за ноябрь. Итоги — в таблице.', 3, null],
  ['inbox', 'Ozon', 'Скидки недели: до −70% на технику', 1, false, false, 'Только до воскресенья — смартфоны, ноутбуки и наушники.', 1, 'Ozon'],
  ['inbox', 'Юлия Петрова', 'Встреча в пятницу переносится', 3, false, false, 'Коллеги, встреча переносится на 15:00, ссылка та же.', 1, null],
  ['inbox', 'Борис Соколов', 'Договор: правки', 8, false, true, 'Посмотри правки во вложении — пока только между нами.', 1, null],
  ['inbox', 'Хабр', 'Лучшее за неделю', 20, false, false, 'Как устроена почта изнутри, Rust для начинающих и ещё 8 статей.', 1, 'Хабр Дайджест'],
  ['inbox', 'Яндекс 360', 'Безопасность аккаунта: новый вход', 26, true, false, 'В ваш аккаунт выполнен вход с нового устройства.', 1, null],
  ['inbox', 'Ozon', 'Ваш заказ доставлен', 50, true, false, '', 1, null],
  ['inbox', 'Lamoda', 'Новая коллекция уже на сайте', 74, true, false, 'Тёплые куртки и ботинки — подборка для вас.', 1, 'Lamoda'],
  ['inbox', 'Сергей', 'Re: Фотографии с дачи', 120, true, true, 'Отправляю остальные фотографии, смотри во вложении.', 2, null],
  ['sent', 'Андрей Щукин', 'Re: Отчёт за октябрь', 30, true, false, 'Спасибо, всё получил.', 1, null],
  ['drafts', 'Юлия Петрова', 'Список на субботу', 5, true, false, '', 1, null],
  ['junk', 'Lottery Winner', 'Вы выиграли миллион!', 70, false, false, '', 1, null],
];
/** «Отменить» в демо: номер действия → строка SAMPLE и её прежняя папка. */
const demoJobs = new Map<number, [number, string]>();
let demoJobNo = 0;
const demoJob = (i: number, role: string) => {
  demoJobs.set(++demoJobNo, [i, role]);
  return demoJobNo;
};
/** Важные письма демо (номера строк SAMPLE с 1) — их отмечают действия с несколькими письмами. */
const flaggedIds = new Set<number>();
/** Письма второго ящика демо (номера строк SAMPLE с 0), когда подключено два ящика и больше. */
const SECOND = new Set([2, 5, 8]);
const ownerOf = (i: number) => (SECOND.has(i) && accounts[1] ? accounts[1] : accounts[0]);
/** Свои папки демо, созданные «Новой папкой»: ящик, имя, название. */
let demoFolders: { account: string; name: string; title: string }[] = [];
/** Ящики, у которых в демо выключены уведомления. */
const demoMuted = new Set<string>();
/** Картинка демо (коробка) — внутри письма, без сети. */
const DEMO_BOX = `data:image/svg+xml;base64,${btoa('<svg xmlns="http://www.w3.org/2000/svg" width="160" height="100"><rect width="160" height="100" rx="10" fill="#ffe2b8"/><rect x="45" y="22" width="70" height="56" rx="4" fill="#c97b2a"/><rect x="45" y="22" width="70" height="14" fill="#a8621c"/><rect x="74" y="22" width="12" height="56" fill="#f3c27a"/></svg>')}`;
/** Письмо с оформлением (светлое): серый фон, белая карточка, цветная шапка и кнопка, картинка. */
const DEMO_DESIGNED = `<table width="100%" cellpadding="0" cellspacing="0" bgcolor="#eef1f6"><tr><td align="center" style="padding:20px 12px">
<table width="100%" cellpadding="0" cellspacing="0" bgcolor="#ffffff" style="max-width:520px;border-radius:12px">
<tr><td bgcolor="#2b5fd9" style="padding:18px 24px;color:#ffffff;font-size:20px;font-weight:bold;border-radius:12px 12px 0 0">Пункт выдачи</td></tr>
<tr><td style="padding:24px;color:#1b1f24"><p style="margin:0 0 6px;font-size:20px;font-weight:bold">Заказ доставлен</p><p style="margin:0 0 16px;color:#5f6773">Заберите его до 5 декабря: пункт работает с 9 до 21.</p>
<img src="${DEMO_BOX}" width="160" height="100" alt="Коробка">
<p style="margin:18px 0 0"><a href="https://example.com" style="display:inline-block;background:#e8304f;color:#ffffff;padding:10px 18px;border-radius:8px;text-decoration:none">Где мой заказ</a></p></td></tr>
</table></td></tr></table>`;
/** Письмо, оформленное тёмным: в тёмной теме его не перекрашивать. */
const DEMO_DARK = `<table width="100%" cellpadding="0" cellspacing="0" bgcolor="#101418"><tr><td style="padding:28px 24px;color:#f2f4f6">
<p style="margin:0 0 8px;font-size:22px;font-weight:bold">Скидки недели</p><p style="margin:0 0 16px;color:#aab3bd">Только до воскресенья — смартфоны, ноутбуки и наушники.</p>
<img src="${DEMO_BOX}" width="160" height="100" alt="">
<p style="margin:16px 0 0"><a href="https://example.com" style="color:#7cc4ff">Смотреть подборку</a></p></td></tr></table>`;
/** Опечатки демо и варианты исправления. */
const DEMO_TYPOS: Record<string, string[]> = {
  превет: ['привет', 'прервет', 'ревет'],
  здраствуйте: ['здравствуйте', 'здравствующие'],
  пасибо: ['спасибо', 'паси'],
  отчот: ['отчёт', 'отчет'],
  вложеннии: ['вложении', 'вложение', 'вложения'],
  преложение: ['предложение', 'приложение', 'положение'],
  wrold: ['world', 'wold'],
};
/** Слова «отправленных писем» демо — для подсказок при наборе. */
const DEMO_WORDS = ['здравствуйте', 'спасибо', 'уважением', 'отчёт', 'отправляю', 'отправлю', 'вложении', 'документы', 'договор', 'пожалуйста', 'встречу', 'Михайловский', 'терминалы', 'согласовать'];
/** Скрытые в демо папки: «ящик|имя папки». */
const demoHidden = new Set<string>();
const sample = (): MessageRow[] =>
  accounts.length
    ? SAMPLE.map(([role, who, subject, hours, seen, attachments, snippet, count, list], i) => ({
        id: i + 1,
        account: ownerOf(i).id,
        folder: role,
        uid: i + 1,
        date: Math.floor(Date.now() / 1000 - hours * 3600),
        who,
        subject,
        flags: { seen, flagged: flaggedIds.has(i + 1), answered: false },
        attachments,
        snippet,
        count,
        role,
        place: role,
        message_id: `demo-${i + 1}@example.com`,
        list,
        encrypted: SEALED.has(subject),
      }))
      // Отложенное пропадает из своей папки и лежит в «Отложенных».
      .filter((r) => !snoozes.some((z) => z.message_id === r.message_id))
    : [];
const sampleAll = (): MessageRow[] => {
  const keep = snoozes;
  snoozes = [];
  const all = sample();
  snoozes = keep;
  return all;
};

/** Ранние письма цепочки «Отчёт за ноябрь» (последнее — письмо 1 из SAMPLE). */
const EARLIER: { id: number; who: string; addr: string; role: string; hours: number; subject: string; text: string }[] = [
  { id: 101, who: 'Вы', addr: 'me@example.com', role: 'sent', hours: 50, subject: 'Отчёт за ноябрь', text: 'Андрей, пришлите, пожалуйста, отчёт за ноябрь до пятницы.' },
  { id: 102, who: 'Андрей Щукин', addr: 'shchukin@example.com', role: 'inbox', hours: 26, subject: 'Re: Отчёт за ноябрь', text: 'Добрый день! Пришлю завтра к вечеру, сейчас сверяю цифры.' },
];
const TITLES = { yandex: 'Яндекс', gmail: 'Gmail', mailru: 'Mail.ru', other: 'Другая почта' } as const;

const now = () => Math.floor(Date.now() / 1000);
const noSync = () => Promise.reject(new Error('В демо в браузере связи с другими устройствами нет'));
const quiet = async () => () => undefined;

export const demo: Api = {
  lockStatus: async () => lockView(),
  pinUnlock: async (code) => {
    if (code !== pin) return lockView('Неверный PIN-код');
    locked = false;
    return lockView();
  },
  pinSet: async (code, current) => {
    if (pin && !recovering && current !== pin) return lockView('Неверный PIN-код');
    pin = code;
    recovering = false;
    return lockView();
  },
  pinOff: async (current) => {
    if (current !== pin) return lockView('Неверный PIN-код');
    pin = null;
    locked = false;
    return lockView();
  },
  bioUnlock: async () => lockView('В демо вход по отпечатку недоступен'),
  bioSet: async () => lockView('В демо вход по отпечатку недоступен'),
  pinRecover: async () => {
    locked = false;
    recovering = true;
    return { ...lockView(), recovery: true };
  },
  lockNow: async () => {
    if (pin) locked = true;
    return lockView();
  },
  appVisible: async () => lockView(),
  onLocked: quiet,
  lanStatus: async () => ({ ...lan }),
  lanScan: async () => ({ ...lan }),
  lanCodeStart: async () => {
    lan = { ...lan, code: { code: 'DEMO2026', secs: 300, left: 5, wrong: 0, qr_svg: '', hosts: lan.hosts, port: 0 } };
    return { ...lan };
  },
  lanCodeStop: async () => {
    lan = { ...lan, code: null };
    return { ...lan };
  },
  lanPair: noSync,
  lanPairQr: noSync,
  lanSyncNow: noSync,
  lanUnpair: async () => ({ ...lan }),
  onLan: quiet,
  cloudStatus: async () => ({ ...cloud }),
  cloudDavLogin: async (kind, url, user) => {
    const host = url ? new URL(url).host : 'webdav.yandex.ru';
    cloud = { ...cloud, state: 'password', provider: kind, title: kind === 'yadisk' ? 'Яндекс Диск' : 'Сервер WebDAV', dav: { url: url ?? 'https://webdav.yandex.ru', host, user: user.trim() }, error: null };
    return { ...cloud };
  },
  cloudAppPasswords: async () => undefined,
  cloudPassword: async () => {
    const last = { at: now(), received: 0, sent: 0, files_received: 0, files_sent: 0, files_waiting: 0, whole_received: 0, whole_sent: 0, whole_waiting: 0, problems: [] };
    cloud = { ...cloud, state: 'ready', cloud_exists: true, backup_password: true, last };
    return { ...cloud };
  },
  cloudSyncNow: async () => {
    cloud = { ...cloud, last: cloud.last ? { ...cloud.last, at: now() } : null };
    return { ...cloud };
  },
  cloudEvery: async (every) => {
    cloud = { ...cloud, every };
    return { ...cloud };
  },
  cloudDisconnect: async () => {
    cloud = { ...CLOUD_OFF };
    return { ...cloud };
  },
  onCloud: quiet,
  updateCurrent: async () => __APP_VERSION__,
  updateCheck: async () => ({ current: __APP_VERSION__, update: null }),
  updateInstall: async () => {
    throw 'в демо обновлений нет';
  },
  onUpdateProgress: quiet,
  about: async () => ({ version: __APP_VERSION__, key_method: 'demo', device: 'демо', records: 0 }),
  accounts: async () => [...accounts],
  accountAdd: async (input) => {
    const email = input.email.trim();
    const id = email.toLowerCase();
    if (!/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(email)) throw 'Похоже, в адресе ошибка: нужен вид имя@домен.ru';
    if (accounts.some((a) => a.id === id)) throw `${email} уже подключён`;
    if (input.password.trim() === 'wrong') throw 'Сервер не пустил: неверный пароль приложения (демо).';
    const provider = input.provider ?? providerOf(email);
    const imap = { yandex: 'imap.yandex.ru', gmail: 'imap.gmail.com', mailru: 'imap.mail.ru', other: input.imap.trim() || `imap.${email.split('@')[1]}` }[provider];
    const account: AccountView = { id, email, name: input.name.trim(), provider, title: TITLES[provider], imap };
    accounts = [...accounts, account];
    return { account, folders: 7 };
  },
  accountRemove: async (id) => {
    accounts = accounts.filter((a) => a.id !== id);
  },
  accountUpdate: async ({ id, name, password }) => {
    if (password.trim() === 'wrong') throw 'Сервер не пустил: неверный пароль приложения (демо).';
    accounts = accounts.map((a) => (a.id === id ? { ...a, name: name.trim() } : a));
    const a = accounts.find((x) => x.id === id);
    if (!a) throw 'Этот ящик уже отключён';
    return a;
  },
  mailPage: async () => undefined,
  messages: async (place, query, _before, filter) => {
    if (place.kind === 'folder') {
      // «Отложенные» демо — отложенные письма; другие свои папки — пусто.
      const all = accounts.length ? SAMPLE.map((_, i) => i + 1) : [];
      const hidden = all.map((i) => `demo-${i}@example.com`).filter((m) => snoozes.some((z) => z.message_id === m));
      const rows = place.name.startsWith('&BB4') ? sampleAll().filter((r) => hidden.includes(r.message_id ?? '')) : [];
      return { rows, switched: null };
    }
    const role = place.kind === 'role' ? place.role : '';
    const q = query.trim().toLowerCase();
    const f = filter ?? {};
    const rows = sample().filter(
      (r) =>
        (f.everywhere ? !['junk', 'trash'].includes(r.folder) : r.folder === role) &&
        (!q || `${r.who} ${r.subject} ${r.snippet}`.toLowerCase().includes(q)) &&
        (!f.unread || !r.flags.seen) &&
        (!f.flagged || r.flags.flagged) &&
        (!f.attachments || r.attachments) &&
        (!f.since || r.date >= f.since) &&
        (f.lists == null || (r.list !== null) === f.lists) &&
        (!f.account || r.account === f.account),
    );
    return { rows, switched: null };
  },
  // На «сервере» демо — одно старое письмо, которого целиком на устройстве нет.
  messagesServer: async (_place, query) => {
    if (!accounts.length || !/отч|счёт|счет|report/i.test(query)) return { rows: [], failed: [] };
    const old: MessageRow = { id: 900, account: accounts[0].id, folder: 'inbox', uid: 900, date: Math.floor(Date.now() / 1000 - 400 * 86400), who: 'Андрей Щукин', subject: 'Отчёт за третий квартал 2025', flags: { seen: true, flagged: false, answered: false }, attachments: true, snippet: '', count: 1, role: 'inbox', place: 'inbox', message_id: 'demo-900@example.com', list: null, encrypted: false };
    return { rows: [old], failed: [] };
  },
  unread: async (account) => {
    const out: Record<string, number> = listsApart ? { newsletters: 0 } : {};
    for (const r of sample()) {
      if (r.flags.seen || (account && r.account !== account)) continue;
      const key = listsApart && r.folder === 'inbox' && r.list ? 'newsletters' : r.folder;
      out[key] = (out[key] ?? 0) + 1;
    }
    return out;
  },
  mailStatus: async () => ({ running: false, progress: null, last: now(), new: 0, errors: [], waiting: { letters: 0, actions: 0 }, refused: [] }),
  storageGet: async () => ({ keep, letters: accounts.length ? 1_240 : 0, bodies: accounts.length ? 312 : 0, body_bytes: accounts.length ? 48_300_000 : 0, db_bytes: accounts.length ? 61_000_000 : 4_000_000 }),
  storageSet: async (k) => {
    keep = k;
  },
  listsGet: async () => listsApart,
  listsSet: async (apart) => {
    listsApart = apart;
  },
  mailSyncNow: async () => undefined,
  onMail: quiet,
  threadOpen: async (id) => {
    const r = sample().find((x) => x.id === id);
    if (!r) throw 'Письма нет';
    const of = (x: MessageRow) => ({ id: x.id, account: accounts[0]?.email ?? '', role: x.folder, date: x.date, from: { name: x.who, addr: 'demo@example.com' }, recipients: 'Вы', subject: x.subject, flags: x.flags, attachments: x.attachments, snippet: x.snippet });
    if (id !== 1) return [of(r)];
    const earlier = EARLIER.map((e) => ({ id: e.id, account: accounts[0]?.email ?? '', role: e.role, date: Math.floor(Date.now() / 1000 - e.hours * 3600), from: { name: e.who, addr: e.addr }, recipients: e.role === 'sent' ? 'Андрей Щукин' : 'Вы', subject: e.subject, flags: { seen: true, flagged: false, answered: false }, attachments: false, snippet: e.text }));
    return [...earlier, of(r)];
  },
  letterOpen: async (id, asked, auto) => {
    const e = EARLIER.find((x) => x.id === id);
    const r =
      sample().find((x) => x.id === id) ??
      (e && { id: e.id, account: '', folder: e.role, uid: e.id, date: Math.floor(Date.now() / 1000 - e.hours * 3600), who: e.who, subject: e.subject, flags: { seen: true, flagged: false, answered: false }, attachments: false, snippet: e.text, count: 3 });
    if (!r) throw 'Письма нет';
    // Открытое письмо прочитано — и в списке тоже.
    if (SAMPLE[id - 1]) SAMPLE[id - 1][4] = true;
    // Картинки: попросили — или по настройке сразу, кроме «Спама».
    const images = asked || (!!auto && r.folder !== 'junk');
    const html =
      id === 1
        ? `<p>Добрый день!</p><p>Во вложении — <b>отчёт за ноябрь</b>. Итоги — в таблице:</p><table border="1" cellpadding="6"><tr><td>Выручка</td><td>1,2 млн</td></tr></table>${images ? '<img src="https://placehold.co/240x60/png" alt="">' : ''}<p>С уважением,<br>Андрей</p>`
        : id === 7
          ? DEMO_DESIGNED
          : id === 2
            ? DEMO_DARK
            : null;
    const letter: LetterView = {
      id,
      account: accounts[0]?.email ?? '',
      role: r.folder,
      flags: { ...r.flags, seen: true },
      subject: r.subject,
      from: { name: r.who, addr: e ? e.addr : 'demo@example.com' },
      to: e?.role === 'sent' ? [{ name: 'Андрей Щукин', addr: 'shchukin@example.com' }] : [{ name: 'Вы', addr: accounts[0]?.email ?? 'me@example.com' }],
      cc: [],
      bcc: [],
      reply_to: [],
      date: r.date,
      date_text: new Date(r.date * 1000).toLocaleString('ru-RU'),
      message_id: `demo-${id}@example.com`,
      references: [],
      text: e ? e.text : 'Добрый день!\n\nПисьмо-образец демо: в приложении здесь будет текст настоящего письма — https://example.com\n\nС уважением,\n' + r.who,
      html,
      images_blocked: id === 1 && !images,
      attachments: r.attachments ? [{ index: 0, name: 'отчёт.pdf', mime: 'application/pdf', size: 184_320 }] : [],
      seal: SEALED.has(r.subject) ? { encrypted: true, signature: { kind: 'valid', fingerprint: peers[0].fingerprint.replace(/\s/g, '') }, error: null } : { encrypted: false, signature: null, error: null },
      trust: SEALED.has(r.subject) && peers[0]?.verified ? 'verified' : null,
      setup: null,
      list: 'list' in r && r.list ? { name: r.list, way: r.list.startsWith('Хабр') ? 'mail' : 'one_click', to: r.list.startsWith('Хабр') ? 'unsubscribe@habr.example' : null, unsubscribed: unsubscribed[r.list] ?? null } : null,
    };
    return letter;
  },
  letterSnooze: async (id, until) => {
    const r = sample().find((x) => x.id === id);
    if (!r || !r.message_id) throw 'Письма нет';
    snoozes = [...snoozes, { account: r.account, message_id: r.message_id, folder: 'Отложенные', back_to: r.folder, until, subject: r.subject }];
  },
  letterUnsnooze: async (_account, messageId) => {
    snoozes = snoozes.filter((z) => z.message_id !== messageId);
  },
  composeSendLater: async (d, at) => {
    if (!d.to.trim() && !d.cc.trim() && !d.bcc.trim()) throw 'Кому отправить? Впишите адрес';
    laters = [...laters, { account: d.account, message_id: `later-${at}@example.com`, at, device: 'demo', drafts: 'drafts', sent: 'sent', subject: d.subject }];
    return at;
  },
  laterCancel: async (_account, messageId) => {
    laters = laters.filter((l) => l.message_id !== messageId);
  },
  plans: async () => ({ snoozes, laters }),
  backgroundGet: async () => background,
  claudeStatus: async () => claude(),
  claudeSet: async (on, write, boxes) => {
    claudeOn = on;
    claudeWrite = on && write;
    claudeBoxes = boxes;
    return claude();
  },
  claudeBundle: async () => 'Загрузки/Ящик для Claude.mcpb',
  onClaude: quiet,
  archiveMake: async (account) => {
    await new Promise((r) => setTimeout(r, 500));
    return { path: `Загрузки/Ящик — ${account} — ${new Date().toISOString().slice(0, 10)}.zip`, letters: 1240, folders: 7, bytes: 214_000_000 };
  },
  archivePick: async () => `Загрузки/Ящик — ${accounts[0]?.email ?? 'ivan@yandex.ru'} — 2026-11-29.zip`,
  archiveCheck: async () => ({ account: accounts[0]?.email ?? 'ivan@yandex.ru', made: Math.floor(Date.now() / 1000) - 3600, letters: 1240, folders: 7, bad: [] }),
  archiveInfo: async () => ({ account: accounts[0]?.email ?? 'ivan@yandex.ru', made: Math.floor(Date.now() / 1000) - 3600, letters: 1240, folders: 7 }),
  archiveRestore: async () => {
    await new Promise((r) => setTimeout(r, 500));
    return { added: 3, skipped: 1237 };
  },
  archiveReveal: async () => undefined,
  onArchive: quiet,
  backupStatus: async () => backupView(),
  backupPassword: async (password) => {
    if ([...password].length < 8) throw new Error('Пароль копий — не короче 8 символов');
    backup.password = true;
    return backupView();
  },
  backupEvery: async (every) => {
    backup.every = every;
    return backupView();
  },
  backupDir: async (path) => {
    backup = { ...backup, dir: path ?? BACKUP_DIR, chosen: !!path };
    return backupView();
  },
  backupPickDir: async () => backupView(),
  backupNow: async () => {
    await new Promise((r) => setTimeout(r, 400));
    const at = Math.floor(Date.now() / 1000);
    const d = new Date();
    const stamp = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')} ${String(d.getHours()).padStart(2, '0')}${String(d.getMinutes()).padStart(2, '0')}`;
    const last: BackupLast = { at, path: `${backup.dir}/Ящик копия ${stamp}.yashik`, auto: false, bytes: 18_400, events: 42, accounts: accounts.length };
    backup = { ...backup, last, shared: `${at}|Демо` };
    return last;
  },
  backupUpload: async () => {
    throw new Error(NO_RESTORE);
  },
  backupInspect: async () => {
    throw new Error(NO_RESTORE);
  },
  backupRestore: async () => {
    throw new Error(NO_RESTORE);
  },
  backupDiscard: async () => undefined,
  onBackup: quiet,
  backgroundSet: async (change) => {
    const tray = change.tray ?? background.tray;
    background = { notify: change.notify ?? background.notify, tray, autostart: tray === false ? false : (change.autostart ?? background.autostart), mode: change.mode ?? background.mode };
    return background;
  },
  boxFolders: async () =>
    accounts.length
      ? [
          { email: accounts[0].email, account: accounts[0].id, name: 'Work', title: 'Работа', role: 'other', total: 12, unread: 2 },
          { email: accounts[0].email, account: accounts[0].id, name: '&BB4EQgQ7BD4ENgQ1BD0EPQRLBDU-', title: 'Отложенные', role: 'other', total: snoozes.length, unread: 0 },
          ...(accounts[1] ? [{ email: accounts[1].email, account: accounts[1].id, name: 'Projects', title: 'Проекты', role: 'other', total: 4, unread: 0 }] : []),
          // Служебные папки Яндекса — как их отдаёт сервер: их можно скрыть контекстным меню.
          ...accounts
            .filter((a) => a.provider === 'yandex')
            .flatMap((a) => [
              { email: a.email, account: a.id, name: 'Outbox', title: 'Outbox', role: 'other', total: 0, unread: 0 },
              { email: a.email, account: a.id, name: 'Drafts|template', title: 'Drafts|template', role: 'other', total: 0, unread: 0 },
            ]),
          ...demoFolders
            .filter((f) => accounts.some((a) => a.id === f.account))
            .map((f) => ({ email: accounts.find((a) => a.id === f.account)?.email ?? f.account, account: f.account, name: f.name, title: f.title, role: 'other', total: 0, unread: 0 })),
        ]
          .map((f) => ({ ...f, hidden: demoHidden.has(`${f.account}|${f.name}`) }))
          .sort((a, b) => a.account.localeCompare(b.account) || a.title.localeCompare(b.title, 'ru'))
      : [],
  // Правописание в демо: несколько частых опечаток и слов для подсказок (в приложении — словари и отправленные письма).
  spellCheck: async (words) => words.filter((w) => w.toLowerCase() in DEMO_TYPOS),
  spellSuggest: async (word) => DEMO_TYPOS[word.toLowerCase()] ?? [],
  wordHints: async (prefix) => {
    const p = prefix.toLowerCase();
    const upper = prefix[0] !== prefix[0].toLowerCase();
    return DEMO_WORDS.filter((w) => w.toLowerCase().startsWith(p) && w.length >= prefix.length + 2)
      .slice(0, 3)
      .map((w) => (upper ? w[0].toUpperCase() + w.slice(1) : w));
  },
  folderHide: async (account, folder, hidden) => {
    if (hidden) demoHidden.add(`${account}|${folder}`);
    else demoHidden.delete(`${account}|${folder}`);
  },
  folderCreate: async (account, title) => {
    const t = title.trim();
    if (!t) throw 'Впишите название папки.';
    if (t.includes('/')) throw 'Знак «/» в названии папки нельзя: им сервер отделяет вложенные папки.';
    const taken = ['работа', 'отложенные', 'проекты', ...demoFolders.filter((f) => f.account === account).map((f) => f.title.toLowerCase())];
    if (taken.includes(t.toLowerCase())) throw `Папка «${t}» уже есть.`;
    const name = `demo-${demoFolders.length + 1}`;
    demoFolders = [...demoFolders, { account, name, title: t }];
    return name;
  },
  // В демо снимков профиля нет — значки-буквы.
  accountAvatar: async () => null,
  boxSettings: async (account) => ({ notify: !demoMuted.has(account) }),
  boxSettingsSet: async (account, notify) => {
    if (notify) demoMuted.delete(account);
    else demoMuted.add(account);
    return { notify };
  },
  letterLink: async () => undefined,
  claudeLog: async () => [],
  claudeLogClear: async () => undefined,
  signatures: async () => accounts.map((a) => ({ account: a.id, email: a.email, text: demoSignatures[a.id] ?? '' })),
  signatureSet: async (account, text) => {
    demoSignatures[account] = text;
  },
  templateList: async () => [...demoTemplates].sort((a, b) => a.title.localeCompare(b.title)),
  templateSave: async (id, title, subject, body) => {
    if (!title.trim() && !subject.trim() && !body.trim()) throw 'Шаблон пустой: впишите название или текст';
    const t = { id: id ?? `t${Date.now()}`, title: title.trim() || subject.trim() || body.trim().split('\n')[0].slice(0, 40), subject, body, updated: now() };
    demoTemplates = [...demoTemplates.filter((x) => x.id !== t.id), t];
    return t;
  },
  templateDelete: async (id) => {
    demoTemplates = demoTemplates.filter((x) => x.id !== id);
  },
  composeKeys: async (account, to, cc, bcc) => {
    const addrs = [to, cc, bcc]
      .join(',')
      .split(/[,;]/)
      .map((x) => (x.match(/<([^>]+)>/)?.[1] ?? x).trim().toLowerCase())
      .filter((x) => x.includes('@'));
    const known = addrs.filter((a) => peers.some((p) => p.addr === a));
    return {
      own: !!ownKeys[account],
      missing: addrs.filter((a) => !known.includes(a)),
      mutual: addrs.length > 0 && known.length === addrs.length && known.every((a) => peers.find((p) => p.addr === a)?.mutual),
      changed: known.filter((a) => peers.find((p) => p.addr === a)?.changed),
    };
  },
  cryptStatus: async () => ({ boxes: accounts.map((a) => ({ account: a.id, email: a.email, key: ownKeys[a.id] ?? null })), peers }),
  cryptGenerate: async (account) => {
    ownKeys[account] = { fingerprint: demoFingerprint(), created: now() };
  },
  cryptImport: async (account, path, text, password) => {
    if (!path && !text?.trim()) throw 'Выберите файл ключа или вставьте ключ текстом';
    if (text && !text.includes('PRIVATE KEY')) throw 'В файле нет закрытого ключа OpenPGP';
    if (password === 'wrong') throw 'Пароль ключа не подошёл';
    ownKeys[account] = { fingerprint: demoFingerprint(), created: now() };
  },
  cryptPick: async () => 'C:\\Users\\demo\\Documents\\key.asc',
  cryptExport: async (account, secret, password) => {
    if (secret && password.length < 8) throw 'Закрытый ключ сохраняется только с паролем — не короче 8 знаков';
    const email = accounts.find((a) => a.id === account)?.email ?? account;
    return `C:\\Users\\demo\\Downloads\\${email}${secret ? ' — закрытый ключ' : ''}.asc`;
  },
  cryptDelete: async (account) => {
    delete ownKeys[account];
  },
  cryptForget: async (addr) => {
    peers = peers.filter((p) => p.addr !== addr);
  },
  cryptQr: async (account) => {
    const key = ownKeys[account];
    if (!key) throw 'У ящика нет ключа';
    return { email: accounts.find((a) => a.id === account)?.email ?? account, fingerprint: key.fingerprint, svg: DEMO_QR };
  },
  cryptVerify: async (addr) => {
    peers = peers.map((p) => (p.addr === addr ? { ...p, verified: true, changed: false } : p));
  },
  cryptUnverify: async (addr) => {
    peers = peers.map((p) => (p.addr === addr ? { ...p, verified: false, changed: false } : p));
  },
  cryptScan: async () => {
    throw 'В демо камеры нет';
  },
  cryptSetupSend: async (account) => {
    if (!ownKeys[account]) throw 'У ящика нет ключа';
    await new Promise((r) => setTimeout(r, 400));
    const digits = Array.from({ length: 36 }, () => Math.floor(Math.random() * 10)).join('');
    return { code: (digits.match(/.{4}/g) ?? []).join('-'), queued: false };
  },
  cryptSetupImport: async () => {
    throw 'В демо писем-переносов ключа нет';
  },
  lettersAct: async (ids, _place, action) => {
    const undo: number[] = [];
    for (const id of ids) {
      const i = id - 1;
      const row = SAMPLE[i];
      if (!row) continue;
      if (action === 'read' || action === 'unread') row[4] = action === 'read';
      else if (action === 'flag' || action === 'unflag') void (action === 'flag' ? flaggedIds.add(id) : flaggedIds.delete(id));
      else {
        undo.push(demoJob(i, row[0]));
        row[0] = action === 'delete' ? 'trash' : action === 'move' ? 'archive' : action === 'spam' ? 'junk' : 'inbox';
      }
    }
    return { n: ids.length, undo };
  },
  lettersUndo: async (jobs) => {
    let n = 0;
    for (const j of jobs) {
      const back = demoJobs.get(j);
      if (!back || !SAMPLE[back[0]]) continue;
      SAMPLE[back[0]][0] = back[1];
      demoJobs.delete(j);
      n++;
    }
    return n;
  },
  folderReadAll: async (place, _lists, account) => {
    let n = 0;
    SAMPLE.forEach((row, i) => {
      if (place.kind === 'role' && row[0] === place.role && !row[4] && (!account || ownerOf(i).id === account)) (row[4] = true), n++;
    });
    return n;
  },
  moveTargets: async () => [
    { name: 'inbox', title: 'Входящие', role: 'inbox' },
    { name: 'Archive', title: 'Архив', role: 'other' },
    { name: 'Work', title: 'Работа', role: 'other' },
  ],
  letterUnsubscribe: async (id) => {
    const r = sample().find((x) => x.id === id);
    if (!r?.list) throw 'Это письмо — не из рассылки';
    unsubscribed[r.list] = now();
    return r.list.startsWith('Хабр') ? { kind: 'sent', to: 'unsubscribe@habr.example', queued: false } : { kind: 'done' };
  },
  attachmentSave: async () => 'Загрузки/отчёт.pdf',
  composeAttach: async (file) => ({ id: `demo-${Math.random().toString(16).slice(2)}`, name: file.name, mime: file.type || 'application/octet-stream', size: file.size }),
  composeAttachPaths: async () => [],
  composeDetach: async () => undefined,
  letterDelete: async (id) => {
    const row = SAMPLE[id - 1];
    if (!row) return [];
    const job = demoJob(id - 1, row[0]);
    row[0] = 'trash';
    return [job];
  },
  attachmentOpen: async () => {
    throw 'В демо вложения не открываются — в приложении откроется программа компьютера.';
  },
  letterSave: async () => 'Загрузки/Письмо.eml (демо)',
  letterFlag: async (id, flag, on) => {
    if (flag === 'flagged') void (on ? flaggedIds.add(id) : flaggedIds.delete(id));
    return { seen: true, flagged: flaggedIds.has(id), answered: false };
  },
  composeNew: async (account) => {
    const d = { ...blank(), account: (account && accounts.find((a) => a.id === account)?.id) || accounts[0]?.id || '' };
    const sig = demoSignatures[d.account] ?? '';
    return { ...d, body: sig.trim() ? `\n\n-- \n${sig.trimEnd()}` : '' };
  },
  composeReply: async (id, mode) => {
    const r = sample().find((x) => x.id === id);
    const fwd = mode === 'forward';
    // Адрес отправителя: у Бориса и Андрея есть ключи (Борис просит шифровать).
    const addr = r?.who === 'Борис Соколов' ? 'boris@example.com' : r?.who === 'Андрей Щукин' ? 'shchukin@example.com' : 'demo@example.com';
    const sealed = !!r && SEALED.has(r.subject);
    return { ...blank(), to: fwd ? '' : `${r?.who ?? ''} <${addr}>`, subject: `${fwd ? 'Fwd' : 'Re'}: ${r?.subject ?? ''}`, body: `\n\n${r?.who ?? ''} пишет:\n> Письмо-образец демо`, forward: fwd ? id : null, answers: fwd ? null : id, encrypt: sealed && !fwd };
  },
  composeDraft: async (id) => ({ ...blank(), subject: sample().find((x) => x.id === id)?.subject ?? '', replaces: id }),
  composeSend: async (d) => {
    if (!d.to.trim() && !d.cc.trim() && !d.bcc.trim()) throw 'Кому отправить? Впишите адрес';
    return { queued: false };
  },
  composeSave: async () => undefined,
  contacts: async (prefix) => {
    const p = prefix.toLowerCase();
    return [
      { name: 'Андрей Щукин', addr: 'shchukin@example.com' },
      { name: 'Юлия Петрова', addr: 'julia@example.com' },
    ].filter((c) => c.name.toLowerCase().includes(p) || c.addr.includes(p));
  },
};

function blank(): Draft {
  return { account: accounts[0]?.id ?? '', to: '', cc: '', bcc: '', subject: '', body: '', in_reply_to: null, references: [], forward: null, answers: null, replaces: null };
}
