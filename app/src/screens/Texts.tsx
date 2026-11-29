import { useEffect, useState } from 'react';
import { api, message, type SignatureView, type Template } from '../api';
import { Cut } from '../ui';

type Editing = { id: string | null; title: string; subject: string; body: string };

/** Подписи ящиков и шаблоны писем — на всех ваших устройствах. */
export default function TextsSection({ toast, synced, accounts }: { toast: (text: string) => void; synced: number; accounts: number }) {
  const [sigs, setSigs] = useState<SignatureView[] | null>(null);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [templates, setTemplates] = useState<Template[]>([]);
  const [editing, setEditing] = useState<Editing | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = () => {
    api.signatures().then((list) => {
      setSigs(list);
      setDrafts(Object.fromEntries(list.map((s) => [s.account, s.text])));
    }, (e) => toast(message(e)));
    api.templateList().then(setTemplates, (e) => toast(message(e)));
  };
  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [synced, accounts]);

  const saveSig = (s: SignatureView) =>
    api.signatureSet(s.account, drafts[s.account] ?? '').then(
      () => {
        toast(drafts[s.account]?.trim() ? `Подпись ${s.email} сохранена` : `Подпись ${s.email} убрана`);
        load();
      },
      (e) => toast(message(e)),
    );
  const saveTemplate = () => {
    if (!editing) return;
    setError(null);
    api.templateSave(editing.id, editing.title, editing.subject, editing.body).then(
      (t) => {
        toast(`Шаблон «${t.title}» сохранён`);
        setEditing(null);
        load();
      },
      (e) => setError(message(e)),
    );
  };

  const withSig = sigs?.filter((s) => s.text.trim()).length ?? 0;
  return (
    <Cut id="texts" title="Подписи и шаблоны" hint={sigs ? [withSig ? `подписей: ${withSig}` : '', templates.length ? `шаблонов: ${templates.length}` : ''].filter(Boolean).join(', ') || 'нет' : undefined}>
      <p className="small muted">Подпись добавляется в новое письмо, ответ и пересылку — после вашего текста, перед цитатой. Шаблон — готовое письмо: в новом письме его вставляет кнопка «Шаблоны».</p>
      {sigs?.length === 0 && <p className="small muted">Подписи появятся у ящиков, когда вы их подключите.</p>}
      {sigs?.map((s) => (
        <label key={s.account} className="field">
          <span>Подпись {s.email}</span>
          <textarea className="input" rows={3} value={drafts[s.account] ?? ''} placeholder="Например: Иван Петров, +7 900 000-00-00" onChange={(e) => setDrafts({ ...drafts, [s.account]: e.target.value })} />
          {(drafts[s.account] ?? '') !== s.text && (
            <span className="key-actions">
              <button type="button" className="btn primary small" onClick={() => saveSig(s)}>
                Сохранить подпись
              </button>
              <button type="button" className="link-btn" onClick={() => setDrafts({ ...drafts, [s.account]: s.text })}>
                Отмена
              </button>
            </span>
          )}
        </label>
      ))}
      <h3 className="sec">Шаблоны</h3>
      {templates.length > 0 && (
        <div className="folder-list">
          {templates.map((t) => (
            <div key={t.id} className="folder-row peer-row">
              <span className="lines">
                <span className="title">{t.title}</span>
                <span className="sub">{t.body.split('\n').find((l) => l.trim()) ?? ''}</span>
              </span>
              <span className="key-actions">
                <button type="button" className="link-btn" onClick={() => setEditing({ id: t.id, title: t.title, subject: t.subject, body: t.body })}>
                  Изменить
                </button>
                <button type="button" className="link-btn warn-text" onClick={() => api.templateDelete(t.id).then(load, (e) => toast(message(e)))}>
                  Удалить
                </button>
              </span>
            </div>
          ))}
        </div>
      )}
      {editing ? (
        <form
          className="stack-s key-form"
          onSubmit={(e) => {
            e.preventDefault();
            saveTemplate();
          }}
        >
          <label className="field">
            <span>Название</span>
            <input type="text" value={editing.title} onChange={(e) => setEditing({ ...editing, title: e.target.value })} />
          </label>
          <label className="field">
            <span>Тема письма</span>
            <input type="text" value={editing.subject} onChange={(e) => setEditing({ ...editing, subject: e.target.value })} />
          </label>
          <label className="field">
            <span>Текст</span>
            <textarea className="input" rows={6} value={editing.body} onChange={(e) => setEditing({ ...editing, body: e.target.value })} />
          </label>
          {error && <p className="small warn-text">{error}</p>}
          <div className="key-actions">
            <button type="submit" className="btn primary small">
              Сохранить шаблон
            </button>
            <button type="button" className="link-btn" onClick={() => setEditing(null)}>
              Отмена
            </button>
          </div>
        </form>
      ) : (
        <div className="key-actions">
          <button type="button" className="btn line small" onClick={() => setEditing({ id: null, title: '', subject: '', body: '' })}>
            Новый шаблон
          </button>
        </div>
      )}
    </Cut>
  );
}
