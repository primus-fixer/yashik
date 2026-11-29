import { useEffect, useState } from 'react';
import { api, message, type MoveTarget } from '../api';
import { roleLabel } from '../folders';
import { Icon } from '../ui';

type Props = {
  /** Ящик писем (адрес): у каждого ящика свои папки. */
  account: string;
  /** Папка, где письма сейчас, — её в списке нет. */
  current?: string;
  busy: boolean;
  onPick: (t: MoveTarget, title: string) => void;
  onCancel: () => void;
};

const ICONS: Record<string, string> = { inbox: 'inbox', sent: 'send', junk: 'spam', trash: 'trash' };

/** «В папку…»: папки ящика, куда можно перенести письма, — карточкой, как выбор срока. */
export default function MovePicker({ account, current, busy, onPick, onCancel }: Props) {
  const [targets, setTargets] = useState<MoveTarget[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const key = (e: KeyboardEvent) => e.key === 'Escape' && !busy && onCancel();
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  }, [busy, onCancel]);

  useEffect(() => {
    setTargets(null);
    setError(null);
    api.moveTargets(account).then(setTargets, (e) => setError(message(e)));
  }, [account]);

  const title = (t: MoveTarget) => (t.role !== 'other' ? (roleLabel(t.role) ?? t.title) : t.title);
  const list = targets?.filter((t) => t.name !== current) ?? [];
  return (
    <div className="paircard stack-s when" role="group" aria-label="Перенести в папку">
      <p className="small">Перенести в папку</p>
      {error && <p className="small warn-text">{error}</p>}
      {targets && list.length === 0 && <p className="small muted">Других папок у ящика нет.</p>}
      {list.length > 0 && (
        <div className="when-list move-list">
          {list.map((t) => (
            <button key={t.name} type="button" className="when-item" disabled={busy} onClick={() => onPick(t, title(t))}>
              <span className="move-name">
                <Icon name={ICONS[t.role] ?? 'folder'} size={18} />
                {title(t)}
              </span>
            </button>
          ))}
        </div>
      )}
      <div className="key-actions">
        <button type="button" className="link-btn" disabled={busy} onClick={onCancel}>
          Отмена
        </button>
      </div>
    </div>
  );
}
