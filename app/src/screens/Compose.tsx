import { useEffect, useRef, useState } from 'react';
import { store, stored } from '@primus-fixer/kit/ui';
import { api, message, type AccountView, type Draft, type KeysView, type Later, type Person, type Template } from '../api';
import { htmlToText, insertTemplate, ownEnd, swapSignature, textToHtml } from '../rich';
import { Header, Icon } from '../ui';
import Editor from './Editor';
import When, { whenText } from './When';

type Props = {
  draft: Draft;
  /** Черновик запланирован «отправить позже» — показать срок и дать отменить. */
  planned: Later | null;
  onClose: () => void;
  toast: (text: string) => void;
};

/** Последний адрес в строке «Кому» — то, что сейчас набирают. */
const lastChunk = (s: string) => s.split(/[,;]/).pop()?.trim() ?? '';

const line = (p: Person) => (p.name ? `${p.name} <${p.addr}>` : p.addr);

/** Поле адресов с подсказками из переписки. */
function Addresses({ label, value, onChange, disabled, autoFocus }: { label: string; value: string; onChange: (v: string) => void; disabled: boolean; autoFocus?: boolean }) {
  const [hints, setHints] = useState<Person[]>([]);
  const [focused, setFocused] = useState(false);
  useEffect(() => {
    const q = lastChunk(value);
    if (!focused || q.length < 2) {
      setHints([]);
      return;
    }
    let live = true;
    const t = window.setTimeout(() => api.contacts(q).then((h) => live && setHints(h), () => undefined), 150);
    return () => {
      live = false;
      window.clearTimeout(t);
    };
  }, [value, focused]);
  const pick = (p: Person) => {
    const parts = value.split(/[,;]/);
    parts[parts.length - 1] = ` ${line(p)}`;
    onChange(`${parts.join(',').replace(/^\s+/, '')}, `);
    setHints([]);
  };
  return (
    <label className="field compose-field">
      <span>{label}</span>
      <input
        type="text"
        inputMode="email"
        autoCapitalize="none"
        spellCheck={false}
        autoFocus={autoFocus}
        value={value}
        disabled={disabled}
        onChange={(e) => onChange(e.target.value)}
        onFocus={() => setFocused(true)}
        onBlur={() => window.setTimeout(() => setFocused(false), 150)}
      />
      {hints.length > 0 && (
        <div className="hints" role="listbox" aria-label="Подсказки адресов">
          {hints.map((h) => (
            <button key={h.addr} type="button" role="option" aria-selected={false} className="hint" onMouseDown={(e) => e.preventDefault()} onClick={() => pick(h)}>
              <span className="lines">
                <span className="title">{h.name || h.addr}</span>
                {h.name && <span className="sub">{h.addr}</span>}
              </span>
            </button>
          ))}
        </div>
      )}
    </label>
  );
}

/** Новое письмо, ответ или пересылка: от какого ящика, кому, тема, текст. Простой текст; оформление — позже. */
export default function Compose({ draft, planned: plannedAt, onClose, toast }: Props) {
  const [planned, setPlanned] = useState<Later | null>(plannedAt);
  const [picking, setPicking] = useState(false);
  // Оформление: черновик с HTML — с ним; иначе — как в прошлый раз (на этом устройстве).
  const [d, setD] = useState<Draft>(() => (draft.html == null && stored('yashik.rich', '0') === '1' ? { ...draft, html: textToHtml(draft.body) } : draft));
  // Редактор оформления хранит текст сам: при смене режима или шаблоне — открыть его заново.
  const [editorKey, setEditorKey] = useState(0);
  const [signatures, setSignatures] = useState<Record<string, string>>({});
  const [templates, setTemplates] = useState<Template[] | null>(null);
  const [accounts, setAccounts] = useState<AccountView[]>([]);
  const [more, setMore] = useState(!!(draft.cc || draft.bcc));
  const [busy, setBusy] = useState<'send' | 'save' | 'later' | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Шифрование: есть ли ключи у получателей; включали ли «Зашифровать» руками (тогда сами не трогаем).
  const [keys, setKeys] = useState<KeysView | null>(null);
  const touched = useRef(draft.encrypt === true);
  const body = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    api.accounts().then(setAccounts, () => undefined);
    api.signatures().then((list) => setSignatures(Object.fromEntries(list.map((x) => [x.account, x.text]))), () => undefined);
    // Ответ: курсор — в начало текста, над цитатой.
    if (draft.answers && body.current) {
      body.current.focus();
      body.current.setSelectionRange(0, 0);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const set = (patch: Partial<Draft>) => setD((cur) => ({ ...cur, ...patch }));
  const rich = d.html != null;
  const text = () => (rich ? htmlToText(d.html ?? '') : d.body);

  /** Оформление включить или выключить: текст переносится, режим запоминается на этом устройстве. */
  const toggleRich = () => {
    store('yashik.rich', rich ? '0' : '1');
    set(rich ? { body: htmlToText(d.html ?? ''), html: null } : { html: textToHtml(d.body) });
    setEditorKey((k) => k + 1);
  };
  /** Другой ящик — и подпись его (если прежняя на месте). */
  const changeAccount = (account: string) => {
    if (rich) return set({ account });
    set({ account, body: swapSignature(d.body, signatures[d.account] ?? '', signatures[account] ?? '') });
  };
  const applyTemplate = (t: Template) => {
    setTemplates(null);
    const patch: Partial<Draft> = d.subject.trim() ? {} : { subject: t.subject };
    if (rich) {
      patch.html = textToHtml(t.body) + (d.html ?? '');
      setEditorKey((k) => k + 1);
    } else patch.body = insertTemplate(d.body, signatures[d.account] ?? '', t.body);
    set(patch);
  };
  const saveTemplate = () => {
    const all = text();
    const own = all.slice(0, ownEnd(all, signatures[d.account] ?? '')).trim();
    api.templateSave(null, d.subject, d.subject, own).then(
      (t) => {
        setTemplates(null);
        toast(`Шаблон «${t.title}» сохранён`);
      },
      (e) => setError(message(e)),
    );
  };

  // Ключи получателей — когда перестали печатать адреса. Все получатели просят шифровать (Autocrypt) —
  // «Зашифровать» включается само, пока его не трогали.
  useEffect(() => {
    let live = true;
    const t = window.setTimeout(() => {
      api.composeKeys(d.account, d.to, d.cc, d.bcc).then(
        (k) => {
          if (!live) return;
          setKeys(k);
          if (!touched.current) set({ encrypt: k.own && k.mutual && k.missing.length === 0 });
        },
        () => undefined,
      );
    }, 300);
    return () => {
      live = false;
      window.clearTimeout(t);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [d.account, d.to, d.cc, d.bcc]);
  const recipients = [d.to, d.cc, d.bcc].some((x) => x.trim() !== '');
  const canEncrypt = !!keys && keys.own && recipients && keys.missing.length === 0;
  const lockHint = !keys
    ? ''
    : !keys.own
      ? 'Чтобы шифровать, нужен ключ ящика: Настройки → Шифрование.'
      : !recipients
        ? 'Сначала впишите, кому письмо.'
        : keys.missing.length > 0
          ? `Нет ключа у ${keys.missing.join(', ')}: он появится, когда от них придёт письмо из программы с Autocrypt.`
          : d.encrypt
            ? 'Текст, тема и вложения зашифрованы: прочитают только получатели и вы.'
            : 'У всех получателей есть ключи — письмо можно зашифровать.';
  const title = d.forward && !d.replaces ? 'Пересылка' : d.answers ? 'Ответ' : d.replaces ? 'Черновик' : 'Новое письмо';

  const run = (kind: 'send' | 'save') => {
    setBusy(kind);
    setError(null);
    const out: Draft = rich ? { ...d, body: htmlToText(d.html ?? '') } : { ...d, html: null };
    (kind === 'send' ? api.composeSend(out) : api.composeSave(out).then(() => null))
      .then((sent) => {
        toast(!sent ? 'Черновик сохранён' : sent.queued ? 'Нет связи — письмо уйдёт, когда она появится' : 'Письмо отправлено');
        onClose();
      })
      .catch((e) => setError(message(e)))
      .finally(() => setBusy(null));
  };

  const later = (at: number) => {
    setBusy('later');
    setError(null);
    api
      .composeSendLater(rich ? { ...d, body: htmlToText(d.html ?? '') } : { ...d, html: null }, at)
      .then(() => {
        toast(`Письмо отправится ${whenText(at)}`);
        onClose();
      })
      .catch((e) => setError(message(e)))
      .finally(() => setBusy(null));
  };

  const cancelPlan = () => {
    if (!planned) return;
    api.laterCancel(planned.account, planned.message_id).then(
      () => {
        setPlanned(null);
        toast('Отправка отменена — письмо осталось в черновиках');
      },
      (e) => setError(message(e)),
    );
  };

  const locked = busy !== null;
  return (
    <div className="stack compose">
      <Header title={title} onBack={onClose} backLabel="Закрыть" />
      {planned && (
        <div className="letter-images">
          <span className="small muted">Письмо отправится {whenText(planned.at)} — с любого вашего устройства.</span>
          <button type="button" className="link-btn" onClick={cancelPlan}>
            Отменить отправку
          </button>
        </div>
      )}
      <form
        className="stack-s"
        onSubmit={(e) => {
          e.preventDefault();
          run('send');
        }}
      >
        {accounts.length > 1 && (
          <label className="field">
            <span>От кого</span>
            <select className="input" value={d.account} disabled={locked || !!d.answers} onChange={(e) => changeAccount(e.target.value)}>
              {accounts.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name ? `${a.name} <${a.email}>` : a.email}
                </option>
              ))}
            </select>
          </label>
        )}
        <Addresses label="Кому" value={d.to} onChange={(to) => set({ to })} disabled={locked} autoFocus={!d.answers && !d.to} />
        {more ? (
          <>
            <Addresses label="Копия" value={d.cc} onChange={(cc) => set({ cc })} disabled={locked} />
            <Addresses label="Скрытая копия" value={d.bcc} onChange={(bcc) => set({ bcc })} disabled={locked} />
          </>
        ) : (
          <button type="button" className="link-btn compose-more" onClick={() => setMore(true)}>
            Копия и скрытая копия
          </button>
        )}
        <label className="field">
          <span>Тема</span>
          <input type="text" value={d.subject} disabled={locked} onChange={(e) => set({ subject: e.target.value })} />
        </label>
        <div className="field">
          <div className="compose-text-head">
            <span>Текст</span>
            <span className="compose-text-tools">
              <button type="button" className={`link-btn${rich ? ' on' : ''}`} aria-pressed={rich} disabled={locked} onClick={toggleRich}>
                <Icon name="type" size={16} /> {rich ? 'Без оформления' : 'Оформление'}
              </button>
              <button type="button" className="link-btn" aria-expanded={templates !== null} disabled={locked} onClick={() => (templates ? setTemplates(null) : api.templateList().then(setTemplates, (e) => setError(message(e))))}>
                <Icon name="template" size={16} /> Шаблоны
              </button>
            </span>
          </div>
          {templates && (
            <div className="compose-templates">
              {templates.length === 0 && <p className="small muted">Шаблонов пока нет: сохраните это письмо как шаблон — или добавьте шаблоны в Настройках.</p>}
              {templates.map((t) => (
                <button key={t.id} type="button" className="hint" onClick={() => applyTemplate(t)}>
                  <span className="lines">
                    <span className="title">{t.title}</span>
                    <span className="sub">{t.body.split('\n').find((l) => l.trim()) ?? ''}</span>
                  </span>
                </button>
              ))}
              <button type="button" className="link-btn" onClick={saveTemplate}>
                Сохранить это письмо как шаблон
              </button>
            </div>
          )}
          {rich ? (
            <Editor key={editorKey} html={d.html ?? ''} disabled={locked} focusStart={!!d.answers} onChange={(html) => set({ html })} />
          ) : (
            <textarea ref={body} className="input compose-body" rows={14} aria-label="Текст" value={d.body} disabled={locked} onChange={(e) => set({ body: e.target.value })} />
          )}
        </div>
        {d.forward && <p className="small muted">Вложения исходного письма уйдут вместе с этим.</p>}
        {keys && (keys.own || d.encrypt) && (
          <label className="cloud-check compose-lock">
            <input
              type="checkbox"
              role="switch"
              aria-label="Зашифровать"
              checked={!!d.encrypt}
              disabled={locked || (!d.encrypt && !canEncrypt)}
              onChange={(e) => {
                touched.current = true;
                set({ encrypt: e.target.checked });
              }}
            />
            <span className="row-label">
              <span>
                <Icon name="lock" size={16} /> Зашифровать
              </span>
              <span className={`small ${d.encrypt && !canEncrypt ? 'warn-text' : 'muted'}`}>{lockHint}</span>
            </span>
          </label>
        )}
        {error && <p className="small warn-text">{error}</p>}
        <div className="key-actions">
          <button type="submit" className="btn primary small" disabled={locked}>
            {busy === 'send' ? 'Отправляю…' : 'Отправить'}
          </button>
          <button type="button" className="btn line small" disabled={locked} aria-expanded={picking} onClick={() => setPicking(!picking)}>
            {busy === 'later' ? 'Планирую…' : 'Позже'}
          </button>
          <button type="button" className="btn line small" disabled={locked} onClick={() => run('save')}>
            {busy === 'save' ? 'Сохраняю…' : 'В черновики'}
          </button>
          <button type="button" className="link-btn" disabled={locked} onClick={onClose}>
            Отмена
          </button>
        </div>
        {picking && <When title="Отправить письмо" busy={locked} onCancel={() => setPicking(false)} onPick={later} />}
      </form>
    </div>
  );
}
