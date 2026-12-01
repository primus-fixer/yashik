import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type MouseEvent as ReactMouseEvent } from 'react';
import { api } from '../api';
import { openMenu, type MenuItem } from '../menu';
import { cleanPaste } from '../rich';
import { flagged, hintsFor, hintsOn, learnWord, misspelled, skipWord, spellMode, spotAround, spotAt, spotsIn, type Spot } from '../spell';
import { Icon } from '../ui';

/** Подчёркивание слов с ошибкой — CSS Custom Highlight API (WebView2, Android WebView): текст письма не меняется. */
const canMark = typeof CSS !== 'undefined' && 'highlights' in CSS && typeof Highlight !== 'undefined';

/** Подсказки к слову, которое печатают: где показать и какой кусок текста заменить. */
type Hints = { list: string[]; x: number; y: number; node: Text; start: number; end: number; prefix: string };

/** Диапазон слова в тексте — если текст с тех пор не изменился. */
function rangeOf(node: Text, start: number, end: number, word: string): Range | null {
  if (!node.isConnected || end > node.length || node.data.slice(start, end) !== word) return null;
  const r = document.createRange();
  r.setStart(node, start);
  r.setEnd(node, end);
  return r;
}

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
  // Правописание и подсказки — по настройкам устройства на момент открытия письма.
  const [mode] = useState(spellMode);
  const [hinting] = useState(hintsOn);
  const checkTimer = useRef(0);
  const hintTimer = useRef(0);
  const hintSeq = useRef(0);
  const [hints, setHints] = useState<Hints | null>(null);
  const touch = useRef(false);

  /** Проверить слова (без цитаты): слова с ошибкой — волнистой чертой; слово, которое ещё печатают, — не сразу. */
  const check = () => {
    const el = box.current;
    if (!el || mode !== 'own') return;
    const spots = spotsIn(el);
    misspelled(spots.map((x) => x.word)).then(
      (bad) => {
        if (!canMark || !box.current) return;
        const sel = window.getSelection();
        const caret = sel?.isCollapsed ? { node: sel.focusNode, at: sel.focusOffset } : null;
        const marks = spots
          .filter((x) => bad.has(x.word) && !(caret && caret.node === x.node && caret.at === x.end))
          .map((x) => rangeOf(x.node, x.start, x.end, x.word))
          .filter((r): r is Range => r !== null);
        CSS.highlights.set('spell', new Highlight(...marks));
      },
      () => undefined,
    );
  };
  const schedule = () => {
    window.clearTimeout(checkTimer.current);
    checkTimer.current = window.setTimeout(check, 450);
  };
  useEffect(() => {
    schedule();
    return () => {
      window.clearTimeout(checkTimer.current);
      window.clearTimeout(hintTimer.current);
      if (canMark) CSS.highlights.delete('spell');
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  /** Заменить слово (вариант исправления, подсказка): через правку текста — Ctrl+Z её отменяет. */
  const replace = (r: Range, text: string) => {
    box.current?.focus();
    const sel = window.getSelection();
    sel?.removeAllRanges();
    sel?.addRange(r);
    document.execCommand('insertText', false, text);
  };
  /** Меню слова с ошибкой: варианты исправления, «Добавить в словарь», «Пропустить». */
  const suggest = (x: Spot, at: { clientX: number; clientY: number }) =>
    api.spellSuggest(x.word).then(
      (list) => {
        const items: MenuItem[] = [
          ...(list.length
            ? list.map(
                (w): MenuItem => ({
                  label: w,
                  strong: true,
                  run: () => {
                    const r = rangeOf(x.node, x.start, x.end, x.word);
                    if (r) replace(r, w);
                  },
                }),
              )
            : [{ label: 'Вариантов нет', off: true, run: () => undefined }]),
          'sep',
          {
            label: 'Добавить в словарь',
            icon: 'plus',
            run: () => {
              learnWord(x.word);
              check();
            },
          },
          {
            label: 'Пропустить',
            icon: 'x',
            run: () => {
              skipWord(x.word);
              check();
            },
          },
        ];
        openMenu(at, `Слово «${x.word}»`, items);
      },
      () => undefined,
    );
  // Правая кнопка по слову с ошибкой — свои варианты; в остальном тексте — меню системы (вырезать, вставить).
  const onMenu = (e: ReactMouseEvent) => {
    const el = box.current;
    if (!el || mode !== 'own' || touch.current) return;
    const x = spotAt(el, e.clientX, e.clientY);
    if (!x || !flagged(x.word)) return;
    e.preventDefault();
    e.stopPropagation();
    void suggest(x, { clientX: e.clientX, clientY: e.clientY });
  };
  // На телефоне — касание слова с ошибкой, как в системе: варианты под словом.
  const onTap = () => {
    const el = box.current;
    const sel = window.getSelection();
    if (!touch.current || !el || mode !== 'own' || !sel?.isCollapsed || sel.focusNode?.nodeType !== Node.TEXT_NODE) return;
    const x = spotAround(el, sel.focusNode as Text, sel.focusOffset);
    const r = x && flagged(x.word) ? rangeOf(x.node, x.start, x.end, x.word) : null;
    if (!x || !r) return;
    const rect = r.getBoundingClientRect();
    void suggest(x, { clientX: rect.left, clientY: rect.bottom + 4 });
  };

  /** Подсказки к слову, которое печатают (курсор в конце слова не короче двух букв), — после короткой паузы. */
  const hint = () => {
    window.clearTimeout(hintTimer.current);
    const seq = ++hintSeq.current;
    const el = box.current;
    const sel = window.getSelection();
    if (!hinting || !el || !sel?.isCollapsed || sel.focusNode?.nodeType !== Node.TEXT_NODE || !el.contains(sel.focusNode)) return setHints(null);
    const node = sel.focusNode as Text;
    const at = sel.focusOffset;
    const m = /[\p{L}][\p{L}'’-]*$/u.exec(node.data.slice(0, at));
    const glued = m && m.index > 0 && /[\p{N}@_/\\.]/u.test(node.data[m.index - 1]);
    if (!m || m[0].length < 2 || glued || /\p{L}/u.test(node.data.charAt(at)) || node.parentElement?.closest('blockquote, a, code, pre')) return setHints(null);
    const prefix = m[0];
    const rect = sel.getRangeAt(0).getClientRects()[0] ?? node.parentElement?.getBoundingClientRect();
    hintTimer.current = window.setTimeout(() => {
      hintsFor(prefix).then(
        (list) => seq === hintSeq.current && rect && setHints(list.length ? { list, x: rect.left, y: rect.bottom, node, start: at - prefix.length, end: at, prefix } : null),
        () => undefined,
      );
    }, 60);
  };
  const accept = (word: string) => {
    const h = hints;
    setHints(null);
    hintSeq.current++;
    const r = h && rangeOf(h.node, h.start, h.end, h.prefix);
    if (r) replace(r, `${word} `);
  };
  // Tab — первая подсказка, Esc — убрать подсказки (письмо при этом не закрывается).
  const onKey = (e: ReactKeyboardEvent) => {
    if (!hints) return;
    if (e.key === 'Tab' && !e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey) {
      e.preventDefault();
      accept(hints.list[0]);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      hintSeq.current++;
      setHints(null);
    }
  };
  // Курсор ушёл с этого места, прокрутили или ушли из поля — подсказки больше не к месту.
  useEffect(() => {
    if (!hints) return;
    const moved = () => {
      const sel = window.getSelection();
      if (!sel?.isCollapsed || sel.focusNode !== hints.node || sel.focusOffset !== hints.end) setHints(null);
    };
    const gone = () => setHints(null);
    document.addEventListener('selectionchange', moved);
    document.addEventListener('scroll', gone, true);
    window.addEventListener('resize', gone);
    return () => {
      document.removeEventListener('selectionchange', moved);
      document.removeEventListener('scroll', gone, true);
      window.removeEventListener('resize', gone);
    };
  }, [hints]);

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
        lang="ru"
        // Своя проверка — свои подчёркивания; системная — WebView или клавиатура телефона.
        spellCheck={mode === 'system'}
        onInput={() => {
          changed();
          schedule();
          hint();
        }}
        onKeyDown={onKey}
        onBlur={() => setHints(null)}
        onPointerDown={(e) => (touch.current = e.pointerType === 'touch')}
        onClick={onTap}
        onContextMenu={onMenu}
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
      {hints && (
        <div className="word-hints" role="listbox" aria-label="Подсказки слов" style={{ left: Math.max(8, Math.min(hints.x, window.innerWidth - 340)), top: hints.y + 6 }} onMouseDown={(e) => e.preventDefault()}>
          {hints.list.map((w, i) => (
            <button key={w} type="button" role="option" aria-selected={i === 0} className={i === 0 ? 'on' : undefined} onClick={() => accept(w)}>
              {w}
              {i === 0 && <span className="hint-key">Tab</span>}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
