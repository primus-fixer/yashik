// Команды приложения: вход, связь по Wi-Fi, облако и обновления — общие, из kit; свои команды — ниже.
// В браузере (`npm run dev`) вместо них — демо в памяти (demo.ts).
import { cloudCommands, lockCommands, updateCommands, wifiCommands } from '@primus-fixer/kit/ui';
import { demo } from './demo';

export { LOCKED, type LockStatus } from '@primus-fixer/kit/ui';

/** Запущено внутри приложения (Tauri), а не в браузере. */
export const inApp = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

/** О приложении — для экрана настроек. */
export type About = { version: string; key_method: string; device: string; records: number };

/** Почтовая служба ящика. */
export type Provider = 'yandex' | 'gmail' | 'mailru' | 'other';

/** Подключённый ящик (без пароля). */
export type AccountView = { id: string; email: string; name: string; provider: Provider; title: string; imap: string };

/** Настройки ящика на этом устройстве: уведомлять ли о его новых письмах. */
export type BoxSettings = { notify: boolean };

/** Новый ящик: для «другой» почты — ещё серверы IMAP и SMTP. */
export type NewAccount = { email: string; password: string; name: string; provider: Provider; imap: string; smtp: string };

/** Строка списка писем: в «Отправленных» и «Черновиках» who — кому, в остальных — от кого. */
export type MessageRow = {
  id: number;
  account: string;
  folder: string;
  uid: number;
  date: number;
  who: string;
  subject: string;
  flags: { seen: boolean; flagged: boolean; answered: boolean };
  attachments: boolean;
  /** Начало текста, если письмо уже загружено целиком. */
  snippet: string;
  /** Сколько писем в цепочке; у одиночного письма — 1. */
  count: number;
  /** Папка письма: назначение (inbox, sent…) и название — для поиска «везде». */
  role: string;
  place: string;
  /** По нему у строки видно, что письмо отложено или запланировано. */
  message_id: string | null;
  /** Рассылка: её имя; у личных писем — null. */
  list: string | null;
  /** Письмо зашифровано. */
  encrypted: boolean;
};

/** Отложенное письмо: вернётся в back_to в until (секунды Unix). */
export type Snooze = { account: string; message_id: string; folder: string; back_to: string; until: number; subject: string };
/** Письмо на потом: отправится в at. */
export type Later = { account: string; message_id: string; at: number; device: string; drafts: string; sent: string | null; subject: string };
export type Plans = { snoozes: Snooze[]; laters: Later[] };

/** Работа в фоне: уведомления о новых письмах; tray и autostart — только на компьютере (иначе null). */
/** Проверка почты, когда «Ящик» закрыт (только телефон): только открытым, раз в 15 минут, сразу (служба). */
export type BgMode = 'open' | 'every15' | 'instant';
export type Background = { notify: boolean; tray: boolean | null; autostart: boolean | null; mode?: BgMode | null };

/** Ход долгой работы (загрузка писем, архив): папка, сколько сделано из скольких. */
export type Progress = { account: string; folder: string; done: number; total: number; bodies: boolean };

/** Архив ящика: готовый, проверенный, что в нём, итог восстановления. */
export type ArchiveDone = { path: string; letters: number; folders: number; bytes: number };
export type ArchiveChecked = { account: string; made: number; letters: number; folders: number; bad: string[] };
export type ArchiveInfo = { account: string; made: number; letters: number; folders: number };
export type Restored = { added: number; skipped: number };

/** Резервная копия: ящики, пароли, ключи, подписи и шаблоны, сроки — файлом, зашифрованным паролем копий. */
export type BackupEvery = 'day' | 'week' | 'off';
export type BackupLast = { at: number; path: string; auto: boolean; bytes: number; events: number; accounts: number };
export type BackupStatus = {
  /** Копии делает это устройство (компьютер). */
  desktop: boolean;
  password: boolean;
  dir: string;
  /** Папку выбрали, а не папка по умолчанию. */
  chosen: boolean;
  every: BackupEvery;
  keep: number;
  last: BackupLast | null;
  /** Последняя копия с любого устройства: «секунды|устройство». */
  shared: string | null;
  error: string | null;
  running: boolean;
  /** Подключено облако: оно зашифровано тем же паролем. */
  cloud: boolean;
};
export type BackupInfo = { created: number; device: string; app: string; accounts: number; events: number; bytes: number };
export type BackupRestored = { events: number; accounts: number };

/** Коннектор для приложения Claude: включён ли, можно ли черновики, какие ящики видит, что делал. */
export type ClaudeAction = { id: number; at: number; tool: string; text: string };
/** Подпись ящика и шаблон письма (записи на всех устройствах). */
export type SignatureView = { account: string; email: string; text: string };
export type Template = { id: string; title: string; subject: string; body: string; updated: number };
export type ClaudeStatus = { desktop: boolean; on: boolean; write: boolean; boxes: { account: string; email: string; visible: boolean }[]; actions: ClaudeAction[] };

/** Своя папка ящика: имя на сервере и для экрана, сколько писем и непрочитанных. */
/** Своя папка ящика; hidden — скрыта по желанию из меню и «Папок» (настройка устройства). */
export type BoxFolder = { email: string; account: string; name: string; title: string; role: string; total: number; unread: number; hidden: boolean };

/** Фильтры списка и поиска: везде (кроме «Спама» и «Корзины»), непрочитанные, важные, с вложениями, новее since. */
/** lists: true — только рассылки, false — без них, null — все. */
/** account — только письма этого ящика (переключатель ящиков); null — все ящики. */
export type Filter = { everywhere?: boolean; unread?: boolean; flagged?: boolean; attachments?: boolean; since?: number | null; lists?: boolean | null; account?: string | null };

/** Найденное поиском на сервере и ящики, где искать не получилось. */
export type ServerFound = { rows: MessageRow[]; failed: [string, string][] };

/** Письмо цепочки: кто, когда, начало текста; целиком — letterOpen. */
export type ThreadLetter = {
  id: number;
  account: string;
  role: string;
  date: number;
  from: Person;
  recipients: string;
  subject: string;
  flags: { seen: boolean; flagged: boolean; answered: boolean };
  attachments: boolean;
  snippet: string;
};

/** Страница писем; switched — запрос в другой раскладке, если нашлось только по нему. */
export type MessagePage = { rows: MessageRow[]; switched: string | null };

/** Где искать письма: общая папка всех ящиков или папка одного ящика. */
export type Place = { kind: 'role'; role: string } | { kind: 'folder'; account: string; name: string };

/** Человек в письме. */
export type Person = { name: string; addr: string };

/** Открытое письмо. */
export type LetterView = {
  id: number;
  account: string;
  role: string;
  /** Папка на сервере. */
  folder?: string;
  flags: { seen: boolean; flagged: boolean; answered: boolean };
  subject: string;
  from: Person;
  to: Person[];
  cc: Person[];
  bcc: Person[];
  reply_to: Person[];
  date: number;
  date_text: string;
  message_id: string | null;
  references: string[];
  text: string;
  html: string | null;
  images_blocked: boolean;
  attachments: { index: number; name: string; mime: string; size: number }[];
  /** Письмо рассылки: её имя и как отписаться (one_click — одним запросом, mail — письмом на to, web — на её странице). */
  list: { name: string; way: 'one_click' | 'mail' | 'web' | null; to: string | null; unsubscribed: number | null } | null;
  seal: Seal;
  /** Подпись верна, а ключ отправителя подтверждён при встрече (verified) или сменился после проверки (changed). */
  trust?: 'verified' | 'changed' | null;
  /** Письмо — перенос своего ключа из другой программы: первые цифры кода и нынешний ключ ящика. */
  setup?: { begin: string | null; own: string | null } | null;
};

/** Действия с письмами списка и письма. */
export type LetterAction = 'read' | 'unread' | 'flag' | 'unflag' | 'delete' | 'spam' | 'notspam' | 'move';
/** Итог действия с письмами: сколько затронуто и номера действий для «Отменить» (у удаления и переноса). */
export type Acted = { n: number; undo: number[] };
/** Папка ящика, куда можно перенести письмо. */
export type MoveTarget = { name: string; title: string; role: string };

/** Итог отписки: рассылка приняла запрос; ушло письмо (queued — уйдёт, когда появится связь); открыта её страница. */
export type Unsubscribed = { kind: 'done' } | { kind: 'sent'; to: string; queued: boolean } | { kind: 'web' };

/** Письмо в работе: адреса — строкой через запятую. */
export type Draft = {
  account: string;
  to: string;
  cc: string;
  bcc: string;
  subject: string;
  body: string;
  in_reply_to: string | null;
  references: string[];
  forward: number | null;
  answers: number | null;
  replaces: number | null;
  /** Зашифровать (у всех получателей должны быть ключи). */
  encrypt?: boolean;
  /** Оформленный текст (HTML редактора); null — простой текст. */
  html?: string | null;
  /** Вложения: файлы, которые лежат в базе до отправки (у пересылки и черновика — их собственные). */
  files?: FileRef[];
};

/** Вложение нового письма. */
export type FileRef = { id: string; name: string; mime: string; size: number };

/** Подпись письма: верна (ключом с этим отпечатком), проверить нечем, не сходится. */
export type SignatureCheck = { kind: 'valid'; fingerprint: string } | { kind: 'unknown' } | { kind: 'bad' };
/** Зашифровано ли письмо, подписано ли, почему не расшифровалось. */
export type Seal = { encrypted: boolean; signature: SignatureCheck | null; error: string | null };
/** Можно ли зашифровать письмо этим получателям. */
export type KeysView = { own: boolean; missing: string[]; mutual: boolean; changed?: string[] };
/** Настройки шифрования: ключи ящиков и собеседников. */
export type CryptStatus = {
  boxes: { account: string; email: string; key: { fingerprint: string; created: number } | null }[];
  /** verified — отпечаток сверен при встрече; changed — сверяли другой ключ, он сменился после проверки. */
  peers: { addr: string; fingerprint: string; mutual: boolean; at: number; verified: boolean; changed: boolean }[];
};
/** Свой отпечаток и QR-код ключа для собеседника. */
export type OwnQr = { email: string; fingerprint: string; svg: string };
/** Что вышло из QR-кода ключа собеседника. */
export type Scanned =
  | { kind: 'verified' | 'already' | 'mismatch'; addr: string }
  | { kind: 'no_key'; addr: string | null }
  | { kind: 'own'; email: string };

/** Загрузка писем — приходит и событием «mail». */
export type MailStatus = {
  running: boolean;
  /** bodies — загружаются письма целиком (для чтения без сети), а не заголовки. */
  progress: { account: string; folder: string; done: number; total: number; bodies: boolean } | null;
  last: number | null;
  new: number;
  errors: [string, string][];
  /** Ждёт связи: письма к отправке и другие действия. */
  waiting: { letters: number; actions: number };
  /** Что сервер не принял: письмо не отправилось, не удалилось… */
  refused: string[];
};

/** Сколько писем хранить целиком на устройстве и сколько места занимает почта. */
export type Keep = 'month' | 'half' | 'year' | 'all';
export type Storage = { keep: Keep; letters: number; bodies: number; body_bytes: number; db_bytes: number };

const call = async <T,>(cmd: string, args?: Record<string, unknown>) => (await import('@tauri-apps/api/core')).invoke<T>(cmd, args);
/** Файл копии уходит в ядро кусками по 4 МБ. */
const UPLOAD_CHUNK = 4 << 20;

const real = {
  // Вход по PIN-коду, отпечатку и Windows Hello — команды kit-tauri.
  ...lockCommands(),
  // Связь по Wi-Fi и облако — команды kit-tauri.
  ...wifiCommands(),
  ...cloudCommands(),
  // Обновления из выпусков на GitHub — плагин kit-update.
  ...updateCommands(),
  about: () => call<About>('about'),
  // Ящики.
  accounts: () => call<AccountView[]>('accounts'),
  accountAdd: (input: NewAccount) => call<{ account: AccountView; folders: number }>('account_add', { input }),
  accountRemove: (id: string) => call<void>('account_remove', { id }),
  /** Имя в письмах и новый пароль приложения (пустой — не менять). */
  accountUpdate: (change: { id: string; name: string; password: string }) => call<AccountView>('account_update', { change }),
  mailPage: (provider: Provider, page: 'password' | 'settings') => call<void>('mail_page', { provider, page }),
  // Письма.
  messages: (place: Place, query: string, before: [number, number] | null, filter?: Filter) => call<MessagePage>('messages', { place, query, before, filter }),
  /** Поиск по тексту писем на серверах — и тех, что целиком на устройстве не хранятся. */
  messagesServer: (place: Place, query: string, filter?: Filter) => call<ServerFound>('messages_server', { place, query, filter }),
  /** Непрочитанные по общим папкам; account — только этого ящика. */
  unread: (account?: string | null) => call<Record<string, number>>('unread', { account: account ?? null }),
  /** Новая своя папка ящика на сервере; возвращает её имя на сервере. */
  folderCreate: (account: string, title: string) => call<string>('folder_create', { account, title }),
  folderHide: (account: string, folder: string, hidden: boolean) => call<void>('folder_hide', { account, folder, hidden }),
  /** Правописание: какие слова написаны с ошибкой, варианты исправления, подсказки к началу слова. */
  spellCheck: (words: string[]) => call<string[]>('spell_check', { words }),
  spellSuggest: (word: string) => call<string[]>('spell_suggest', { word }),
  wordHints: (prefix: string) => call<string[]>('word_hints', { prefix }),
  /** Значок ящика — снимок профиля, если служба его отдаёт (Mail.ru); иначе null — экран рисует букву. */
  accountAvatar: (id: string) => call<string | null>('account_avatar', { id }),
  /** Настройки ящика на этом устройстве: уведомления о его новых письмах. */
  boxSettings: (account: string) => call<BoxSettings>('box_settings', { account }),
  boxSettingsSet: (account: string, notify: boolean) => call<BoxSettings>('box_settings_set', { account, notify }),
  mailStatus: () => call<MailStatus>('mail_status'),
  storageGet: () => call<Storage>('storage_get'),
  storageSet: (keep: Keep) => call<void>('storage_set', { keep }),
  /** Рассылки отдельно от личных писем — в своей папке, без уведомлений. */
  listsGet: () => call<boolean>('lists_get'),
  listsSet: (apart: boolean) => call<void>('lists_set', { apart }),
  mailSyncNow: () => call<void>('mail_sync_now'),
  onMail: async (listener: (st: MailStatus) => void) => (await import('@tauri-apps/api/event')).listen<MailStatus>('mail', (ev) => listener(ev.payload)),
  // Письмо: открыть, ссылки, вложения, удалить, отметки.
  threadOpen: (id: number) => call<ThreadLetter[]>('thread_open', { id }),
  /** images — показать картинки из интернета; auto — показывать сразу (кроме «Спама»). */
  letterOpen: (id: number, images: boolean, auto = false) => call<LetterView>('letter_open', { id, images, auto }),
  /** Отложить до until (секунды Unix); вернуть сейчас. */
  letterSnooze: (id: number, until: number) => call<void>('letter_snooze', { id, until }),
  letterUnsnooze: (account: string, messageId: string) => call<void>('letter_unsnooze', { account, messageId }),
  /** Отправить позже — в at; отменить. */
  composeSendLater: (draft: Draft, at: number) => call<number>('compose_send_later', { draft, at }),
  laterCancel: (account: string, messageId: string) => call<void>('later_cancel', { account, messageId }),
  plans: () => call<Plans>('plans'),
  boxFolders: () => call<BoxFolder[]>('box_folders'),
  backgroundGet: () => call<Background>('background_get'),
  claudeStatus: () => call<ClaudeStatus>('claude_status'),
  claudeSet: (on: boolean, write: boolean, boxes: string[]) => call<ClaudeStatus>('claude_set', { on, write, boxes }),
  claudeBundle: () => call<string>('claude_bundle'),
  /** Журнал обращений Claude — раньше записи before; очистить. */
  claudeLog: (before: number) => call<ClaudeAction[]>('claude_log', { before }),
  claudeLogClear: () => call<void>('claude_log_clear'),
  // Подписи ящиков и шаблоны писем.
  signatures: () => call<SignatureView[]>('signatures'),
  signatureSet: (account: string, text: string) => call<void>('signature_set', { account, text }),
  templateList: () => call<Template[]>('template_list'),
  templateSave: (id: string | null, title: string, subject: string, body: string) => call<Template>('template_save', { id, title, subject, body }),
  templateDelete: (id: string) => call<void>('template_delete', { id }),
  onClaude: async (listener: (a: ClaudeAction) => void) => (await import('@tauri-apps/api/event')).listen<ClaudeAction>('claude', (ev) => listener(ev.payload)),
  // Архив ящика: сделать, выбрать файл, проверить, что в нём, восстановить, показать в папке.
  archiveMake: (account: string, password: string) => call<ArchiveDone>('archive_make', { account, password }),
  archivePick: () => call<string | null>('archive_pick'),
  archiveCheck: (path: string, password: string) => call<ArchiveChecked>('archive_check', { path, password }),
  archiveInfo: (path: string, password: string) => call<ArchiveInfo>('archive_info', { path, password }),
  archiveRestore: (account: string, path: string, password: string) => call<Restored>('archive_restore', { account, path, password }),
  archiveReveal: (path: string) => call<void>('archive_reveal', { path }),
  backupStatus: () => call<BackupStatus>('backup_status'),
  backupPassword: (password: string) => call<BackupStatus>('backup_password', { password }),
  backupEvery: (every: BackupEvery) => call<BackupStatus>('backup_every', { every }),
  /** Папка копий: путь или null — папка по умолчанию. */
  backupDir: (path: string | null) => call<BackupStatus>('backup_dir', { path }),
  backupPickDir: () => call<BackupStatus>('backup_pick_dir'),
  backupNow: () => call<BackupLast>('backup_now'),
  /** Загружает файл копии кусками (на телефоне его иначе не прочитать) и возвращает номер загрузки. */
  backupUpload: async (file: File, progress?: (done: number) => void): Promise<string> => {
    const { invoke } = await import('@tauri-apps/api/core');
    let id = 'new';
    for (let at = 0; at < file.size || at === 0; at += UPLOAD_CHUNK) {
      const part = new Uint8Array(await file.slice(at, at + UPLOAD_CHUNK).arrayBuffer());
      const r = await invoke<{ id: string; size: number }>('backup_upload', part, { headers: { 'x-upload': id, 'x-offset': String(at) } });
      id = r.id;
      progress?.(r.size);
      if (file.size === 0) break;
    }
    return id;
  },
  /** Что в копии: проверяет пароль и файл целиком, ничего не меняя. */
  backupInspect: (id: string, password: string) => call<BackupInfo>('backup_inspect', { id, password }),
  backupRestore: (id: string, password: string) => call<BackupRestored>('backup_restore', { id, password }),
  backupDiscard: (id: string) => call<void>('backup_discard', { id }),
  /** Автокопия сделана или не получилась — обновить раздел копий. */
  onBackup: async (listener: () => void) => (await import('@tauri-apps/api/event')).listen('backup', () => listener()),
  onArchive: async (listener: (p: Progress) => void) => (await import('@tauri-apps/api/event')).listen<Progress>('archive', (ev) => listener(ev.payload)),
  backgroundSet: (change: { notify?: boolean; tray?: boolean; autostart?: boolean; mode?: BgMode }) => call<Background>('background_set', change),
  letterLink: (url: string) => call<void>('letter_link', { url }),
  letterUnsubscribe: (id: number) => call<Unsubscribed>('letter_unsubscribe', { id }),
  /** Действие с письмами: в списке папки (place) строка — вся цепочка в этом месте. Возвращает, сколько писем затронуто. */
  lettersAct: (ids: number[], place: Place | null, action: LetterAction, folder?: string) => call<Acted>('letters_act', { ids, place, action, folder: folder ?? null }),
  /** «Отменить» удаление или перенос: сколько отменено (0 — поздно, действие ушло на сервер). */
  lettersUndo: (jobs: number[]) => call<number>('letters_undo', { jobs }),
  folderReadAll: (place: Place, lists: boolean | null, account?: string | null) => call<number>('folder_read_all', { place, lists, account: account ?? null }),
  moveTargets: (account: string) => call<MoveTarget[]>('move_targets', { account }),
  attachmentSave: (id: number, index: number) => call<string>('attachment_save', { id, index }),
  /** Открыть вложение программой компьютера (файлы, которые запускают программу, — нельзя). */
  attachmentOpen: (id: number, index: number) => call<void>('attachment_open', { id, index }),
  /** Письмо целиком файлом .eml в «Загрузки»; возвращает путь. */
  letterSave: (id: number) => call<string>('letter_save', { id }),
  /** Удалить письмо; возвращает номера действий для «Отменить». */
  letterDelete: (id: number) => call<number[]>('letter_delete', { id }),
  letterFlag: (id: number, flag: 'seen' | 'flagged', on: boolean) => call<LetterView['flags']>('letter_flag', { id, flag, on }),
  // Новое письмо, ответ, пересылка, черновик.
  /** Новое письмо от ящика account (переключатель ящиков), без него — от первого. */
  composeNew: (account?: string | null) => call<Draft>('compose_new', { account: account ?? null }),
  composeReply: (id: number, mode: 'reply' | 'all' | 'forward') => call<Draft>('compose_reply', { id, mode }),
  composeDraft: (id: number) => call<Draft>('compose_draft', { id }),
  /** queued — связи нет, письмо уйдёт, когда она появится. */
  composeSend: (draft: Draft) => call<{ queued: boolean }>('compose_send', { draft }),
  composeSave: (draft: Draft) => call<void>('compose_save', { draft }),
  /** Вложить файл: содержимое уходит телом запроса, имя и тип — заголовками. */
  composeAttach: async (file: File) => {
    const data = new Uint8Array(await file.arrayBuffer());
    const { invoke } = await import('@tauri-apps/api/core');
    return invoke<FileRef>('compose_attach', data, { headers: { 'x-name': encodeURIComponent(file.name), 'x-mime': file.type } });
  },
  /** Вложить файлы с диска — их перетащили в окно (на компьютере). */
  composeAttachPaths: (paths: string[]) => call<FileRef[]>('compose_attach_paths', { paths }),
  composeDetach: (id: string) => call<void>('compose_detach', { id }),
  contacts: (prefix: string) => call<Person[]>('contacts', { prefix }),
  // Шифрование: ключи получателей письма, свои ключи ящиков, ключи собеседников.
  composeKeys: (account: string, to: string, cc: string, bcc: string) => call<KeysView>('compose_keys', { account, to, cc, bcc }),
  cryptStatus: () => call<CryptStatus>('crypt_status'),
  cryptGenerate: (account: string) => call<void>('crypt_generate', { account }),
  cryptImport: (account: string, path: string | null, text: string | null, password: string) => call<void>('crypt_import', { account, path, text, password }),
  cryptPick: () => call<string | null>('crypt_pick'),
  /** secret — закрытый ключ (только с паролем); иначе открытый. Возвращает путь к файлу. */
  cryptExport: (account: string, secret: boolean, password: string) => call<string>('crypt_export', { account, secret, password }),
  cryptDelete: (account: string) => call<void>('crypt_delete', { account }),
  cryptForget: (addr: string) => call<void>('crypt_forget', { addr }),
  // Подтверждение ключа собеседника: свой отпечаток и QR, «отпечатки совпадают», QR собеседника.
  cryptQr: (account: string) => call<OwnQr>('crypt_qr', { account }),
  cryptVerify: (addr: string, fingerprint: string) => call<void>('crypt_verify', { addr, fingerprint }),
  cryptUnverify: (addr: string) => call<void>('crypt_unverify', { addr }),
  cryptScan: (text: string) => call<Scanned>('crypt_scan', { text }),
  /** Перенести ключ ящика в другую программу письмом себе; код установки — в ответе. */
  cryptSetupSend: (account: string) => call<{ code: string; queued: boolean }>('crypt_setup_send', { account }),
  /** Ключ из письма-переноса — ключом ящика; replace — заменить другой ключ ящика. */
  cryptSetupImport: (id: number, code: string, replace: boolean) => call<{ fingerprint: string; same: boolean }>('crypt_setup_import', { id, code, replace }),
};

export type Api = typeof real;

export const api: Api = inApp ? real : demo;

/** Телефон: в приложении на Android. */
export const isMobileApp = inApp && /android|iphone|ipad/i.test(navigator.userAgent);

/** Знаки, меняющие направление текста: ими подделывают имена файлов («счёт\u202Efdp.exe» — как «счётexe.pdf»). */
const BIDI = /[\u200E\u200F\u061C\u202A-\u202E\u2066-\u2069]/g;
/** Расширения файлов, которые запускают программу, — как в ядре (`letter::runs_code`): такие вложения не открываются. */
const RUNS_CODE = new Set(
  'exe com scr pif bat cmd msi msp mst msix msixbundle appx appxbundle ps1 psm1 psd1 vbs vbe js jse wsf wsh wsc hta cpl lnk url scf inf reg chm msc jar dll sys ocx gadget application appref-ms iso img vhd vhdx xll sh bash run bin command desktop appimage apk'.split(' '),
);
export const runsCode = (name: string): boolean => {
  const n = name.replace(BIDI, '').trim().replace(/[. ]+$/, '');
  const dot = n.lastIndexOf('.');
  return dot > 0 && RUNS_CODE.has(n.slice(dot + 1).toLowerCase());
};

/** QR-код связи по Wi-Fi — камерой телефона. */
export async function scanQr(): Promise<string> {
  const scanner = await import('@tauri-apps/plugin-barcode-scanner');
  let perm = await scanner.checkPermissions();
  if (perm !== 'granted') perm = await scanner.requestPermissions();
  if (perm !== 'granted') throw new Error('Нет доступа к камере. Разрешите его в настройках телефона');
  const res = await scanner.scan({ windowed: false, formats: [scanner.Format.QRCode] });
  return res.content;
}

export function message(e: unknown): string {
  if (typeof e === 'string') return e;
  if (e instanceof Error) return e.message;
  return String(e);
}
