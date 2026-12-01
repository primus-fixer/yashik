/** Общие папки: у каждого ящика они свои, в «Ящике» — одним списком из всех ящиков. */
export type FolderId = 'inbox' | 'flagged' | 'newsletters' | 'sent' | 'drafts' | 'spam' | 'trash';

/** `role` — назначение папки в ядре; `empty` — пока ящиков нет, `nothing` — ящики есть, а писем нет.
 *  `lists` — папка рассылок: письма из «Входящих», которые пришли от рассылок (она есть, пока рассылки отдельно).
 *  `flagged` — «Важное»: письма со звёздочкой из всех папок, кроме «Спама» и «Корзины». */
export type Folder = { id: FolderId; role: string; label: string; icon: string; empty: string; nothing: string; lists?: boolean; flagged?: boolean };

export const FOLDERS: Folder[] = [
  { id: 'inbox', role: 'inbox', label: 'Входящие', icon: 'inbox', empty: 'Ящиков пока нет. Подключите первый — письма из всех ящиков будут здесь, одним списком.', nothing: 'Во «Входящих» пусто.' },
  {
    id: 'flagged',
    role: 'inbox',
    flagged: true,
    label: 'Важное',
    icon: 'star',
    empty: 'Здесь будут письма со звёздочкой «Важное» из всех ящиков и папок.',
    nothing: 'Важных писем нет. Отметьте письмо звёздочкой — оно появится здесь.',
  },
  {
    id: 'newsletters',
    role: 'inbox',
    lists: true,
    label: 'Рассылки',
    icon: 'news',
    empty: 'Здесь будут рассылки из всех ящиков: магазины, сервисы, новости. Во «Входящих» останутся личные письма.',
    nothing: 'Рассылок нет: письма магазинов, сервисов и новостей будут здесь, а не во «Входящих».',
  },
  { id: 'sent', role: 'sent', label: 'Отправленные', icon: 'send', empty: 'Здесь будут письма, отправленные из всех ящиков.', nothing: 'Отправленных писем нет.' },
  { id: 'drafts', role: 'drafts', label: 'Черновики', icon: 'draft', empty: 'Здесь будут недописанные письма из всех ящиков.', nothing: 'Черновиков нет.' },
  { id: 'spam', role: 'junk', label: 'Спам', icon: 'spam', empty: 'Сюда попадают письма, которые почтовые сервисы сочли спамом.', nothing: 'Спама нет.' },
  { id: 'trash', role: 'trash', label: 'Корзина', icon: 'trash', empty: 'Сюда попадают удалённые письма.', nothing: 'Корзина пуста.' },
];

export const folder = (id: FolderId): Folder => FOLDERS.find((f) => f.id === id) ?? FOLDERS[0];

/** Общие папки на экране: «Рассылки» — только когда они отдельно от личных писем. */
export const shownFolders = (apart: boolean): Folder[] => FOLDERS.filter((f) => apart || !f.lists);

/** Папка письма по назначению — по-русски (у «Входящих», «Важного» и «Рассылок» оно одно). */
export const roleLabel = (role: string): string | undefined => FOLDERS.find((f) => f.role === role && !f.lists && !f.flagged)?.label;
