import { useState } from 'react';
import { api, message, type LetterView } from '../api';

const day = (ts: number) => new Date(ts * 1000).toLocaleDateString('ru-RU', { day: 'numeric', month: 'long' });

/** Что произойдёт при отписке — до того, как её подтвердят. */
function explain(list: NonNullable<LetterView['list']>, account: string): string {
  if (list.way === 'one_click') return '«Ящик» сообщит рассылке, что вы больше не хотите её получать, — одним запросом, без перехода на сайт.';
  if (list.way === 'mail') return `«Ящик» отправит на ${list.to} письмо с просьбой об отписке — от ящика ${account}.`;
  return 'Рассылка принимает отписку только на своей странице — она откроется в браузере.';
}

type Props = {
  id: number;
  account: string;
  list: NonNullable<LetterView['list']>;
  toast: (text: string) => void;
  /** Отписались (не страницей): когда. */
  onDone: (at: number) => void;
};

/** Рассылка письма: её имя и «Отписаться» — с подтверждением, в котором сказано, что именно произойдёт. */
export default function ListBand({ id, account, list, toast, onDone }: Props) {
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);

  const unsubscribe = () => {
    setBusy(true);
    api
      .letterUnsubscribe(id)
      .then((r) => {
        setAsking(false);
        if (r.kind === 'web') return toast('Страница отписки открыта в браузере');
        onDone(Math.floor(Date.now() / 1000));
        toast(r.kind === 'done' ? `Вы отписались от «${list.name}»` : r.queued ? 'Письмо с отпиской уйдёт, когда появится связь' : `Письмо с отпиской отправлено на ${r.to}`);
      })
      .catch((e) => toast(message(e)))
      .finally(() => setBusy(false));
  };

  return (
    <div className="letter-list">
      <span className="small muted">
        Рассылка «{list.name}»{list.unsubscribed && ` · вы отписались ${day(list.unsubscribed)}; письма могут приходить ещё несколько дней`}
      </span>
      {list.way && !asking && (
        <button type="button" className="link-btn" onClick={() => setAsking(true)}>
          {list.unsubscribed ? 'Отписаться ещё раз' : 'Отписаться'}
        </button>
      )}
      {asking && (
        <>
          <span className="small">{explain(list, account)}</span>
          <span className="key-actions">
            <button type="button" className="btn primary small" disabled={busy} onClick={unsubscribe}>
              {busy ? 'Отписываю…' : list.way === 'web' ? 'Открыть страницу' : 'Отписаться'}
            </button>
            <button type="button" className="btn line small" disabled={busy} onClick={() => setAsking(false)}>
              Отмена
            </button>
          </span>
        </>
      )}
    </div>
  );
}
