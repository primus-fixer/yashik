import { useEffect, useRef, useState } from 'react';
import { api, message, type LetterView, type Person } from '../api';
import { Header, Icon } from '../ui';

const fullDate = (ts: number) => new Date(ts * 1000).toLocaleString('ru-RU', { day: 'numeric', month: 'long', year: 'numeric', hour: '2-digit', minute: '2-digit' });

const size = (n: number) => (n < 1024 ? `${n} Б` : n < 1024 * 1024 ? `${Math.round(n / 1024)} КБ` : `${(n / 1024 / 1024).toFixed(1).replace('.', ',')} МБ`);

const who = (p: Person) => p.name || p.addr;

/** Текст письма со ссылками, которые открываются в браузере. */
function Text({ text }: { text: string }) {
  const parts = text.split(/(https?:\/\/[^\s<>"«»]+)/g);
  return (
    <div className="letter-text">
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

/** HTML письма — в изолированной рамке: без скриптов, загрузки только картинок, если их разрешили. */
function Html({ html, images }: { html: string; images: boolean }) {
  const frame = useRef<HTMLIFrameElement>(null);
  const doc = `<!doctype html><html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:${images ? ' https:' : ''}; style-src 'unsafe-inline'; font-src data:">
<style>html,body{margin:0;padding:0;background:#fff;color:#15232d;font:15px/1.5 'Golos Text','Segoe UI',Roboto,Arial,sans-serif;overflow-wrap:anywhere}
body{padding:16px}img{max-width:100%;height:auto}table{max-width:100%}a{color:#0e5a8a}</style></head><body>${html}</body></html>`;
  const fit = () => {
    const f = frame.current;
    const d = f?.contentDocument;
    if (!f || !d) return;
    f.style.height = `${d.documentElement.scrollHeight}px`;
    // Ссылки — в браузер, а не в рамку.
    d.addEventListener('click', (e) => {
      const a = (e.target as HTMLElement | null)?.closest?.('a');
      if (!a) return;
      e.preventDefault();
      const href = a.getAttribute('href') ?? '';
      if (href) api.letterLink(href).catch(() => undefined);
    });
    // Картинки догружаются — высота меняется.
    d.querySelectorAll('img').forEach((img) => img.addEventListener('load', () => (f.style.height = `${d.documentElement.scrollHeight}px`)));
  };
  return <iframe ref={frame} className="letter-frame" title="Письмо" sandbox="allow-same-origin" srcDoc={doc} onLoad={fit} />;
}

type Props = {
  id: number;
  onBack: () => void;
  /** Ответить, ответить всем, переслать — открыть новое письмо. */
  onCompose: (mode: 'reply' | 'all' | 'forward') => void;
  /** Письмо удалено — вернуться к списку. */
  onDeleted: () => void;
  toast: (text: string) => void;
  /** Подключено несколько ящиков — показать, в каком письмо. */
  several: boolean;
};

/** Открытое письмо: от кого и кому, текст или безопасный HTML, вложения, ответ и пересылка. */
export default function Letter({ id, onBack, onCompose, onDeleted, toast, several }: Props) {
  const [l, setL] = useState<LetterView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [images, setImages] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let live = true;
    api.letterOpen(id, images).then(
      (v) => live && setL(v),
      (e) => live && setError(message(e)),
    );
    return () => {
      live = false;
    };
  }, [id, images]);

  const act = (f: () => Promise<unknown>, done?: () => void) => {
    setBusy(true);
    f()
      .then(() => done?.())
      .catch((e) => toast(message(e)))
      .finally(() => setBusy(false));
  };

  const others = l ? [...l.to, ...l.cc].filter((p) => p.addr.toLowerCase() !== l.account.toLowerCase()) : [];
  return (
    <div className="stack letter">
      <Header
        title=""
        onBack={onBack}
        right={
          l && (
            <span className="topbar-tools">
              <button
                type="button"
                className="icon-btn"
                aria-label={l.flags.flagged ? 'Снять отметку «важное»' : 'Отметить важным'}
                aria-pressed={l.flags.flagged}
                disabled={busy}
                onClick={() => act(() => api.letterFlag(id, 'flagged', !l.flags.flagged).then((flags) => setL({ ...l, flags })))}
              >
                <Icon name="star" size={22} style={l.flags.flagged ? { color: 'var(--work)', fill: 'currentColor' } : undefined} />
              </button>
              <button type="button" className="icon-btn" aria-label={l.role === 'trash' ? 'Удалить насовсем' : 'Удалить'} disabled={busy} onClick={() => act(() => api.letterDelete(id), onDeleted)}>
                <Icon name="trash" size={22} />
              </button>
            </span>
          )
        }
      />
      {error && <p className="warn-text">{error}</p>}
      {!l && !error && <p className="muted">Открываю письмо…</p>}
      {l && (
        <>
          <div className="stack-s">
            <h1 className="letter-subject">{l.subject || '(без темы)'}</h1>
            <div className="letter-meta">
              <p>
                <b>{who(l.from)}</b>
                {l.from.name && <span className="muted"> {l.from.addr}</span>}
              </p>
              {l.to.length > 0 && <p className="small muted">кому: {l.to.map(who).join(', ')}</p>}
              {l.cc.length > 0 && <p className="small muted">копия: {l.cc.map(who).join(', ')}</p>}
              <p className="small muted">
                {l.date ? fullDate(l.date) : ''}
                {several && ` · ${l.account}`}
              </p>
            </div>
          </div>

          {l.images_blocked && (
            <div className="letter-images">
              <span className="small muted">Картинки из интернета скрыты: по ним отправитель узнаёт, что письмо открыто.</span>
              <button type="button" className="link-btn" onClick={() => setImages(true)}>
                Показать картинки
              </button>
            </div>
          )}

          {l.html ? <Html html={l.html} images={images} /> : <Text text={l.text} />}

          {l.attachments.length > 0 && (
            <div className="folder-list">
              {l.attachments.map((a) => (
                <div key={a.index} className="folder-row attach-row">
                  <Icon name="clip" />
                  <span className="lines">
                    <span className="title">{a.name}</span>
                    <span className="sub">{size(a.size)}</span>
                  </span>
                  <button type="button" className="link-btn" disabled={busy} onClick={() => act(() => api.attachmentSave(id, a.index).then((path) => toast(`Сохранено: ${path}`)))}>
                    Сохранить
                  </button>
                </div>
              ))}
            </div>
          )}

          <div className="key-actions letter-actions">
            <button type="button" className="btn primary small" onClick={() => onCompose('reply')}>
              Ответить
            </button>
            {others.length > 1 && (
              <button type="button" className="btn line small" onClick={() => onCompose('all')}>
                Ответить всем
              </button>
            )}
            <button type="button" className="btn line small" onClick={() => onCompose('forward')}>
              Переслать
            </button>
          </div>
        </>
      )}
    </div>
  );
}
