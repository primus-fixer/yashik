// Демо в браузере (`npm run dev`): те же команды, что у приложения, но в памяти — для разработки экранов
// без Tauri. Связи по Wi-Fi и облака здесь нет: разделы показывают, как они выглядят.
import type { AccountView, Api, Draft, LetterView, LockStatus, MessageRow } from './api';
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

// Письма-образцы для экранов: появляются, когда подключён хотя бы один ящик.
const SAMPLE: [string, string, string, number, boolean, boolean][] = [
  ['inbox', 'Андрей Щукин', 'Отчёт за ноябрь', 0.1, false, true],
  ['inbox', 'Юлия Петрова', 'Встреча в пятницу переносится', 3, false, false],
  ['inbox', 'Яндекс 360', 'Безопасность аккаунта: новый вход', 26, true, false],
  ['inbox', 'Ozon', 'Ваш заказ доставлен', 50, true, false],
  ['inbox', 'Сергей', 'Re: Фотографии с дачи', 120, true, true],
  ['sent', 'Андрей Щукин', 'Re: Отчёт за октябрь', 30, true, false],
  ['drafts', 'Юлия Петрова', 'Список на субботу', 5, true, false],
  ['junk', 'Lottery Winner', 'Вы выиграли миллион!', 70, false, false],
];
const sample = (): MessageRow[] =>
  accounts.length
    ? SAMPLE.map(([role, who, subject, hours, seen, attachments], i) => ({
        id: i + 1,
        account: accounts[0].id,
        folder: role,
        uid: i + 1,
        date: Math.floor(Date.now() / 1000 - hours * 3600),
        who,
        subject,
        flags: { seen, flagged: false, answered: false },
        attachments,
      }))
    : [];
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
  about: async () => ({ version: __APP_VERSION__, key_method: 'demo', device: 'демо', records: 0 }),
  accounts: async () => [...accounts],
  accountAdd: async (input) => {
    const email = input.email.trim();
    const id = email.toLowerCase();
    if (!/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(email)) throw 'Похоже, в адресе ошибка: нужен вид имя@домен.ru';
    if (accounts.some((a) => a.id === id)) throw `${email} уже подключён`;
    if (input.password.trim() === 'wrong') throw 'Сервер не пустил: неверный пароль приложения (демо).';
    const provider = input.provider ?? providerOf(email);
    const imap = { yandex: 'imap.yandex.ru', gmail: 'imap.gmail.com', mailru: 'imap.mail.ru', other: input.imap.trim() || 'imap.example.ru' }[provider];
    const account: AccountView = { id, email, name: input.name.trim(), provider, title: TITLES[provider], imap };
    accounts = [...accounts, account];
    return { account, folders: 7 };
  },
  accountRemove: async (id) => {
    accounts = accounts.filter((a) => a.id !== id);
  },
  mailPage: async () => undefined,
  messages: async (place, query) => {
    const role = place.kind === 'role' ? place.role : '';
    const q = query.trim().toLowerCase();
    const rows = sample().filter((r) => r.folder === role && (!q || `${r.who} ${r.subject}`.toLowerCase().includes(q)));
    return { rows, switched: null };
  },
  unread: async () => {
    const out: Record<string, number> = {};
    for (const r of sample()) if (!r.flags.seen) out[r.folder] = (out[r.folder] ?? 0) + 1;
    return out;
  },
  mailStatus: async () => ({ running: false, progress: null, last: now(), new: 0, errors: [] }),
  mailSyncNow: async () => undefined,
  onMail: quiet,
  letterOpen: async (id, images) => {
    const r = sample().find((x) => x.id === id);
    if (!r) throw 'Письма нет';
    const html =
      id === 1
        ? `<p>Добрый день!</p><p>Во вложении — <b>отчёт за ноябрь</b>. Итоги — в таблице:</p><table border="1" cellpadding="6"><tr><td>Выручка</td><td>1,2 млн</td></tr></table>${images ? '<img src="https://placehold.co/240x60/png" alt="">' : ''}<p>С уважением,<br>Андрей</p>`
        : null;
    const letter: LetterView = {
      id,
      account: accounts[0]?.email ?? '',
      role: r.folder,
      flags: { ...r.flags, seen: true },
      subject: r.subject,
      from: { name: r.who, addr: 'demo@example.com' },
      to: [{ name: 'Вы', addr: accounts[0]?.email ?? 'me@example.com' }],
      cc: [],
      bcc: [],
      reply_to: [],
      date: r.date,
      date_text: new Date(r.date * 1000).toLocaleString('ru-RU'),
      message_id: `demo-${id}@example.com`,
      references: [],
      text: 'Добрый день!\n\nПисьмо-образец демо: в приложении здесь будет текст настоящего письма — https://example.com\n\nС уважением,\n' + r.who,
      html,
      images_blocked: id === 1 && !images,
      attachments: r.attachments ? [{ index: 0, name: 'отчёт.pdf', mime: 'application/pdf', size: 184_320 }] : [],
    };
    return letter;
  },
  letterLink: async () => undefined,
  attachmentSave: async () => 'Загрузки/отчёт.pdf',
  letterDelete: async () => undefined,
  letterFlag: async (_id, flag, on) => ({ seen: true, flagged: flag === 'flagged' ? on : false, answered: false }),
  composeNew: async () => blank(),
  composeReply: async (id, mode) => {
    const r = sample().find((x) => x.id === id);
    const fwd = mode === 'forward';
    return { ...blank(), to: fwd ? '' : `${r?.who ?? ''} <demo@example.com>`, subject: `${fwd ? 'Fwd' : 'Re'}: ${r?.subject ?? ''}`, body: `\n\n${r?.who ?? ''} пишет:\n> Письмо-образец демо`, forward: fwd ? id : null, answers: fwd ? null : id };
  },
  composeDraft: async (id) => ({ ...blank(), subject: sample().find((x) => x.id === id)?.subject ?? '', replaces: id }),
  composeSend: async (d) => {
    if (!d.to.trim() && !d.cc.trim() && !d.bcc.trim()) throw 'Кому отправить? Впишите адрес';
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
