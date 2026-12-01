import { useEffect, useState } from 'react';
import { api, type AccountView, type BoxFolder } from '../api';
import { shownFolders, type FolderId } from '../folders';
import { openMenu, type MenuItem } from '../menu';
import { Icon } from '../ui';
import { ScopeList } from './Boxes';

type Props = {
  wide: boolean;
  /** Подключённые ящики и их значки. */
  boxes: AccountView[];
  avatars: Record<string, string | null>;
  /** Какой ящик показан; null — все вместе. */
  scope: string | null;
  onScope: (id: string | null) => void;
  synced: number;
  /** С каждой загрузкой писем — перечитать счётчики. */
  mailRev: number;
  /** Создали папку — перечитать список. */
  rev: number;
  /** Рассылки отдельно — у них своя папка. */
  apart: boolean;
  /** Непрочитанные по общим папкам. */
  unread: Record<string, number>;
  onOpen: (id: FolderId) => void;
  /** Своя папка ящика: адрес ящика (номер), имя на сервере, название. */
  onOpenBox: (account: string, folder: string, title: string) => void;
  /** «Новая папка». */
  onNew: () => void;
  /** Пункты контекстного меню своей папки: долгое нажатие на телефоне, правая кнопка мыши на компьютере. */
  menuFor: (b: BoxFolder) => MenuItem[];
  /** Скрыть папку из списка или вернуть её. */
  onHide: (b: BoxFolder, hidden: boolean) => void;
};

/** Папки. На телефоне сверху — какой ящик показать (если их несколько) и общие папки, кроме «Входящих» (они на
 * нижней панели); на компьютере всё это в меню слева. Ниже — свои папки каждого ящика, в том числе «Отложенные». */
export default function Folders({ wide, boxes: accounts, avatars, scope, onScope, synced, mailRev, rev, apart, unread, onOpen, onOpenBox, onNew, menuFor, onHide }: Props) {
  const [boxes, setBoxes] = useState<BoxFolder[] | null>(null);
  // Скрытые папки — серыми в конце списка, с «Вернуть», когда их попросили показать.
  const [showHidden, setShowHidden] = useState(false);

  useEffect(() => {
    if (!accounts.length) {
      setBoxes([]);
      return;
    }
    api.boxFolders().then(setBoxes, () => setBoxes([]));
  }, [accounts.length, synced, mailRev, rev]);

  // По ящикам: у каждого — свои папки; если ящик один (или показан один), его адрес не нужен.
  const scoped = (boxes ?? []).filter((b) => !scope || b.account === scope);
  const hidden = scoped.filter((b) => b.hidden).length;
  const shown = scoped.filter((b) => !b.hidden || showHidden);
  const emails = [...new Set(shown.map((b) => b.email))];
  const hiddenToggle =
    hidden > 0 ? (
      <button type="button" className="folder-row" aria-pressed={showHidden} onClick={() => setShowHidden(!showHidden)}>
        <Icon name={showHidden ? 'eyeoff' : 'eye'} />
        <span>{showHidden ? 'Не показывать скрытые' : `Показать скрытые (${hidden})`}</span>
        <span />
      </button>
    ) : null;
  return (
    <div className="stack">
      <h1 className="screen-title">Папки</h1>
      {!wide && accounts.length > 1 && (
        <section className="stack-s">
          <h2 className="sec">Ящики</h2>
          <ScopeList accounts={accounts} avatars={avatars} scope={scope} onScope={onScope} />
        </section>
      )}
      {!wide && (
        <nav className="folder-list" aria-label="Общие папки">
          {shownFolders(apart)
            .filter((f) => f.id !== 'inbox')
            .map((f) => {
              // Непрочитанные — у «Рассылок» и «Спама».
              const n = f.id === 'newsletters' ? unread.newsletters ?? 0 : f.id === 'spam' ? unread.junk ?? 0 : 0;
              return (
                <button key={f.id} type="button" className="folder-row" onClick={() => onOpen(f.id)}>
                  <Icon name={f.icon} />
                  <span>{f.label}</span>
                  {n > 0 ? <span className="navcount num">{n > 999 ? '999+' : n}</span> : <Icon name="right" size={18} stroke={2} style={{ color: 'var(--ink3)' }} />}
                </button>
              );
            })}
        </nav>
      )}
      <section className="stack-s">
        <h2 className="sec">Папки ящиков</h2>
        {!accounts.length && <p className="muted">Появятся, когда подключите ящик: у каждого ящика — свои.</p>}
        {accounts.length > 0 && boxes !== null && scoped.length === 0 && <p className="muted">Своих папок у ящика нет — создайте первую или они появятся после проверки почты, если они есть на сервере.</p>}
        {emails.map((email) => (
          <div key={email} className="stack-s">
            {emails.length > 1 && <p className="small muted">{email}</p>}
            <nav className="folder-list" aria-label={`Папки ${email}`}>
              {shown
                .filter((b) => b.email === email)
                .map((b) =>
                  b.hidden ? (
                    <div key={b.name} className="folder-row hid-row" onContextMenu={(e) => openMenu(e, b.title, menuFor(b))}>
                      <Icon name="eyeoff" />
                      <button type="button" className="hid-open" title={`${b.title} — скрыта`} onClick={() => onOpenBox(b.account, b.name, b.title)}>
                        {b.title}
                      </button>
                      <button type="button" className="link-btn" onClick={() => onHide(b, false)}>
                        Вернуть
                      </button>
                    </div>
                  ) : (
                    <button key={b.name} type="button" className="folder-row" onClick={() => onOpenBox(b.account, b.name, b.title)} onContextMenu={(e) => openMenu(e, b.title, menuFor(b))}>
                      <Icon name={b.title === 'Отложенные' ? 'clock' : 'folder'} />
                      <span>{b.title}</span>
                      {b.unread > 0 ? <span className="navcount">{b.unread}</span> : <Icon name="right" size={18} stroke={2} style={{ color: 'var(--ink3)' }} />}
                    </button>
                  ),
                )}
              {/* «Показать скрытые» — последней строкой последнего ящика. */}
              {email === emails[emails.length - 1] && hiddenToggle}
            </nav>
          </div>
        ))}
        {emails.length === 0 && hiddenToggle && (
          <nav className="folder-list" aria-label="Скрытые папки">
            {hiddenToggle}
          </nav>
        )}
        {accounts.length > 0 && hidden === 0 && shown.length > 0 && <p className="small muted">Ненужную папку можно скрыть — {wide ? 'правой кнопкой мыши' : 'долгим нажатием'} на ней.</p>}
        {accounts.length > 0 && (
          <div className="key-actions">
            <button type="button" className="btn line small" onClick={onNew}>
              <Icon name="plus" size={18} stroke={2} /> Новая папка
            </button>
          </div>
        )}
      </section>
    </div>
  );
}
