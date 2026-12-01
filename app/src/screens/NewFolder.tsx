import { useEffect, useRef, useState } from 'react';
import { api, message, type AccountView } from '../api';
import { Icon } from '../ui';

type Props = {
  accounts: AccountView[];
  /** Ящик, который показан переключателем ящиков: папка создаётся в нём. */
  scope: string | null;
  onClose: () => void;
  /** Папка создана: ящик, имя на сервере и название. */
  onDone: (account: string, name: string, title: string) => void;
};

/** «Новая папка»: в каком ящике (если их несколько) и название. Папка создаётся на сервере — нужна связь. */
export default function NewFolder({ accounts, scope, onClose, onDone }: Props) {
  const [account, setAccount] = useState(scope ?? accounts[0]?.id ?? '');
  const [title, setTitle] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    input.current?.focus();
  }, []);
  // Esc — как «Отмена» (пока папка не создаётся).
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || busy) return;
      e.preventDefault();
      onClose();
    };
    window.addEventListener('keydown', key, true);
    return () => window.removeEventListener('keydown', key, true);
  }, [busy, onClose]);

  const submit = () => {
    const name = title.trim();
    if (!name || !account || busy) return;
    setBusy(true);
    setError(null);
    api.folderCreate(account, name).then(
      (created) => onDone(account, created, name),
      (e) => {
        setError(message(e));
        setBusy(false);
      },
    );
  };

  return (
    <div className="sheet-back" onClick={() => !busy && onClose()}>
      <form
        className="sheet new-folder"
        role="dialog"
        aria-label="Новая папка"
        onClick={(e) => e.stopPropagation()}
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
      >
        <div className="sheet-head">
          <h2 className="sec">Новая папка</h2>
          <button type="button" className="icon-btn" aria-label="Закрыть" disabled={busy} onClick={onClose}>
            <Icon name="x" />
          </button>
        </div>
        {accounts.length > 1 && (
          <label className="field">
            <span>Ящик</span>
            <select className="input" value={account} disabled={busy} onChange={(e) => setAccount(e.target.value)}>
              {accounts.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.email}
                </option>
              ))}
            </select>
          </label>
        )}
        <label className="field">
          <span>Название</span>
          <input ref={input} className="input" value={title} maxLength={120} placeholder="Например, Работа" disabled={busy} onChange={(e) => setTitle(e.target.value)} />
        </label>
        <p className="small muted">Папка появится на сервере ящика — её увидят и другие почтовые программы. Перенести в неё письмо — «В папку…» в письме или в списке.</p>
        {error && <p className="small warn-text">{error}</p>}
        <div className="key-actions">
          <button type="submit" className="btn primary small" disabled={busy || !title.trim() || !account}>
            {busy ? 'Создаю…' : 'Создать'}
          </button>
          <button type="button" className="link-btn" disabled={busy} onClick={onClose}>
            Отмена
          </button>
        </div>
      </form>
    </div>
  );
}
