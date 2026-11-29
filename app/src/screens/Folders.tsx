import { useEffect, useState } from 'react';
import { api, type BoxFolder } from '../api';
import { shownFolders, type FolderId } from '../folders';
import { Icon } from '../ui';

type Props = {
  wide: boolean;
  /** Сколько ящиков подключено. */
  accounts: number;
  synced: number;
  /** С каждой загрузкой писем — перечитать счётчики. */
  mailRev: number;
  /** Рассылки отдельно — у них своя папка. */
  apart: boolean;
  /** Непрочитанные по общим папкам. */
  unread: Record<string, number>;
  onOpen: (id: FolderId) => void;
  /** Своя папка ящика: адрес ящика (номер), имя на сервере, название. */
  onOpenBox: (account: string, folder: string, title: string) => void;
};

/** Папки. На телефоне сверху — общие папки, кроме «Входящих» (они на нижней панели); на компьютере
 * общие папки в меню слева. Ниже — свои папки каждого ящика, в том числе «Отложенные». */
export default function Folders({ wide, accounts, synced, mailRev, apart, unread, onOpen, onOpenBox }: Props) {
  const [boxes, setBoxes] = useState<BoxFolder[] | null>(null);

  useEffect(() => {
    if (!accounts) return setBoxes([]);
    api.boxFolders().then(setBoxes, () => setBoxes([]));
  }, [accounts, synced, mailRev]);

  // По ящикам: у каждого — свои папки; если ящик один, его адрес не нужен.
  const emails = [...new Set((boxes ?? []).map((b) => b.email))];
  return (
    <div className="stack">
      <h1 className="screen-title">Папки</h1>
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
        {!accounts && <p className="muted">Появятся, когда подключите ящик: у каждого ящика — свои.</p>}
        {accounts > 0 && boxes?.length === 0 && <p className="muted">Своих папок у ящиков нет — они появятся после проверки почты, если они есть на сервере.</p>}
        {emails.map((email) => (
          <div key={email} className="stack-s">
            {emails.length > 1 && <p className="small muted">{email}</p>}
            <nav className="folder-list" aria-label={`Папки ${email}`}>
              {(boxes ?? [])
                .filter((b) => b.email === email)
                .map((b) => (
                  <button key={b.name} type="button" className="folder-row" onClick={() => onOpenBox(b.account, b.name, b.title)}>
                    <Icon name={b.title === 'Отложенные' ? 'clock' : 'folder'} />
                    <span>{b.title}</span>
                    {b.unread > 0 ? <span className="navcount">{b.unread}</span> : <Icon name="right" size={18} stroke={2} style={{ color: 'var(--ink3)' }} />}
                  </button>
                ))}
            </nav>
          </div>
        ))}
      </section>
    </div>
  );
}
