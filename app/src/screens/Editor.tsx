import { useEffect, useRef, useState } from 'react';
import { cleanPaste } from '../rich';
import { Icon } from '../ui';

type Props = {
  /** HTML в начале; дальше редактор хранит текст сам (каретка не прыгает), изменения — через onChange. */
  html: string;
  onChange: (html: string) => void;
  disabled: boolean;
  /** Поставить курсор в начало (ответ: писать над цитатой). */
  focusStart?: boolean;
  /** Вставили файлы (снимок экрана, картинку) — они становятся вложениями. */
  onFiles?: (files: File[]) => void;
};

/** Кнопки оформления: выделение, списки, цитата, ссылка, «без оформления». */
const TOOLS: { cmd: string; icon: string; label: string; value?: string }[] = [
  { cmd: 'bold', icon: 'bold', label: 'Жирный' },
  { cmd: 'italic', icon: 'italic', label: 'Курсив' },
  { cmd: 'underline', icon: 'underline', label: 'Подчёркнутый' },
  { cmd: 'insertUnorderedList', icon: 'list', label: 'Список' },
  { cmd: 'insertOrderedList', icon: 'listnum', label: 'Нумерованный список' },
  { cmd: 'formatBlock', icon: 'quote', label: 'Цитата', value: 'blockquote' },
];

/** Текст письма с оформлением. Вставленное из Word или сайта чистится: только оформление текста. */
export default function Editor({ html, onChange, disabled, focusStart, onFiles }: Props) {
  const box = useRef<HTMLDivElement>(null);
  const range = useRef<Range | null>(null);
  const [linking, setLinking] = useState(false);
  const [url, setUrl] = useState('');

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    el.innerHTML = html;
    if (focusStart) {
      el.focus();
      const r = document.createRange();
      r.setStart(el, 0);
      r.collapse(true);
      const sel = window.getSelection();
      sel?.removeAllRanges();
      sel?.addRange(r);
    }
    // Только при открытии: дальше текст — в самом редакторе.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const changed = () => onChange(box.current?.innerHTML ?? '');
  const run = (cmd: string, value?: string) => {
    box.current?.focus();
    // «Цитата» второй раз — снять цитату.
    if (cmd === 'formatBlock' && value === 'blockquote' && document.queryCommandValue('formatBlock').toLowerCase() === 'blockquote') document.execCommand('formatBlock', false, 'div');
    else document.execCommand(cmd, false, value);
    changed();
  };
  const startLink = () => {
    const sel = window.getSelection();
    range.current = sel && sel.rangeCount && box.current?.contains(sel.anchorNode) ? sel.getRangeAt(0).cloneRange() : null;
    setUrl('https://');
    setLinking(true);
  };
  const addLink = () => {
    let href = url.trim();
    setLinking(false);
    if (!href || href === 'https://') return;
    if (!/^(https?:|mailto:)/i.test(href)) href = href.includes('@') && !href.includes('/') ? `mailto:${href}` : `https://${href}`;
    box.current?.focus();
    const sel = window.getSelection();
    if (range.current && sel) {
      sel.removeAllRanges();
      sel.addRange(range.current);
    }
    if (sel && !sel.isCollapsed) document.execCommand('createLink', false, href);
    else {
      const a = document.createElement('a');
      a.href = href;
      a.textContent = href.replace(/^mailto:/, '');
      document.execCommand('insertHTML', false, a.outerHTML);
    }
    changed();
  };

  return (
    <div className={`editor${disabled ? ' off' : ''}`}>
      <div className="editor-tools" role="toolbar" aria-label="Оформление" onMouseDown={(e) => (e.target as HTMLElement).closest('button') && e.preventDefault()}>
        {TOOLS.map((t) => (
          <button key={t.label} type="button" className="icon-btn" title={t.label} aria-label={t.label} disabled={disabled} onClick={() => run(t.cmd, t.value)}>
            <Icon name={t.icon} size={18} />
          </button>
        ))}
        <button type="button" className="icon-btn" title="Ссылка" aria-label="Ссылка" disabled={disabled} onClick={startLink}>
          <Icon name="link" size={18} />
        </button>
        <button type="button" className="icon-btn" title="Убрать оформление" aria-label="Убрать оформление" disabled={disabled} onClick={() => (run('removeFormat'), run('unlink'))}>
          <Icon name="clearformat" size={18} />
        </button>
      </div>
      {linking && (
        <div className="editor-link">
          <input
            className="input"
            type="url"
            autoFocus
            aria-label="Адрес ссылки"
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                e.preventDefault();
                addLink();
              } else if (e.key === 'Escape') setLinking(false);
            }}
          />
          <button type="button" className="btn primary small" onClick={addLink}>
            Добавить
          </button>
          <button type="button" className="link-btn" onClick={() => setLinking(false)}>
            Отмена
          </button>
        </div>
      )}
      <div
        ref={box}
        className="editor-body input"
        contentEditable={!disabled}
        suppressContentEditableWarning
        role="textbox"
        aria-multiline="true"
        aria-label="Текст"
        onInput={changed}
        onPaste={(e) => {
          const files = [...e.clipboardData.files];
          if (files.length && onFiles) {
            e.preventDefault();
            onFiles(files);
            return;
          }
          const pasted = e.clipboardData.getData('text/html');
          if (!pasted) return;
          e.preventDefault();
          document.execCommand('insertHTML', false, cleanPaste(pasted));
          changed();
        }}
      />
    </div>
  );
}
