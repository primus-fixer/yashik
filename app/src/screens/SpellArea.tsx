import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ClipboardEvent, type KeyboardEvent, type MouseEvent, type RefObject } from 'react';
import { api } from '../api';
import { openMenu, type MenuItem } from '../menu';
import { checkable, flagged, hintsFor, hintsOn, learnWord, misspelled, skipWord, spellMode } from '../spell';

/** Слово в тексте поля: начало и конец (номера знаков). */
type Place = { word: string; start: number; end: number };

const WORD = /[\p{L}][\p{L}\p{M}'’-]*/gu;
const GLUE = /[\p{N}@_/\\]/u;
const LETTER = /\p{L}/u;

/** Слова текста для проверки: без строк цитаты («> …»), адресов, чисел и сокращений (правила — как в `spell.ts`). */
function placesIn(text: string): Place[] {
  const out: Place[] = [];
  let line = 0;
  for (const row of text.split('\n')) {
    if (!row.trimStart().startsWith('>'))
      for (const m of row.matchAll(WORD)) {
        const word = m[0].replace(/['’-]+$/, '');
        const s = m.index ?? 0;
        const e = s + word.length;
        if (GLUE.test(row[s - 1] ?? '') || GLUE.test(row[e] ?? '') || (row[e] === '.' && LETTER.test(row[e + 1] ?? '')) || !checkable(word)) continue;
        out.push({ word, start: line + s, end: line + e });
      }
    line += row.length + 1;
  }
  return out;
}

/** Свойства поля, от которых зависит, где окажутся буквы, — их повторяет подложка с подчёркиваниями. */
const LAYOUT = ['fontFamily', 'fontSize', 'fontWeight', 'fontStyle', 'letterSpacing', 'wordSpacing', 'lineHeight', 'textIndent', 'textTransform', 'tabSize', 'paddingTop', 'paddingLeft', 'paddingBottom', 'borderTopWidth', 'borderRightWidth', 'borderBottomWidth', 'borderLeftWidth'] as const;

/** Подложка повторяет поле: размеры, отступы, шрифт; справа — ещё и ширина полосы прокрутки. */
function copyLayout(from: HTMLTextAreaElement, to: HTMLElement) {
  const cs = getComputedStyle(from);
  for (const k of LAYOUT) to.style[k] = cs[k];
  const bar = from.offsetWidth - from.clientWidth - parseFloat(cs.borderLeftWidth) - parseFloat(cs.borderRightWidth);
  to.style.paddingRight = `${parseFloat(cs.paddingRight) + Math.max(0, bar)}px`;
  to.style.width = `${from.offsetWidth}px`;
  to.style.height = `${from.offsetHeight}px`;
}

/** Где в окне курсор поля: невидимая копия текста до курсора и метка в его конце. */
function caretPoint(ta: HTMLTextAreaElement, at: number): { x: number; y: number } {
  const probe = document.createElement('div');
  copyLayout(ta, probe);
  probe.style.cssText += ';position:fixed;visibility:hidden;white-space:pre-wrap;overflow-wrap:break-word;overflow:hidden;border-style:solid;box-sizing:border-box';
  const r = ta.getBoundingClientRect();
  probe.style.left = `${r.left}px`;
  probe.style.top = `${r.top}px`;
  probe.textContent = ta.value.slice(0, at);
  const mark = document.createElement('span');
  mark.textContent = '\u200b';
  probe.append(mark);
  document.body.append(probe);
  const m = mark.getBoundingClientRect();
  probe.remove();
  return { x: m.left, y: m.bottom - ta.scrollTop };
}

type Props = {
  areaRef: RefObject<HTMLTextAreaElement | null>;
  value: string;
  onChange: (v: string) => void;
  disabled: boolean;
  onPaste?: (e: ClipboardEvent<HTMLTextAreaElement>) => void;
};

/**
 * Текст письма без оформления — поле ввода с правописанием: слова с ошибкой подчёркнуты на прозрачной подложке
 * поверх поля (сам текст поля не меняется), правая кнопка мыши или касание слова — варианты исправления;
 * под курсором — подсказки слов (Tab — первая).
 */
export default function SpellArea({ areaRef, value, onChange, disabled, onPaste }: Props) {
  const [mode] = useState(spellMode);
  const [hinting] = useState(hintsOn);
  const mirror = useRef<HTMLDivElement>(null);
  const places = useMemo(() => (mode === 'own' ? placesIn(value) : []), [mode, value]);
  // Слова с ошибкой и слово, которое ещё печатают (его — не сразу).
  const [bad, setBad] = useState<{ words: Set<string>; typing: number } | null>(null);
  const [hints, setHints] = useState<{ list: string[]; x: number; y: number; start: number; end: number; prefix: string } | null>(null);
  const hintSeq = useRef(0);
  const touch = useRef(false);

  useEffect(() => {
    if (mode !== 'own' || !places.length) return setBad(null);
    const t = window.setTimeout(() => {
      misspelled(places.map((p) => p.word)).then(
        (words) => setBad({ words, typing: areaRef.current && areaRef.current.selectionStart === areaRef.current.selectionEnd ? areaRef.current.selectionStart : -1 }),
        () => undefined,
      );
    }, 450);
    return () => window.clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [places]);

  // Подложка — того же размера и с той же прокруткой, что поле (поле можно растянуть, окно — сузить).
  const sync = () => {
    const ta = areaRef.current;
    const mi = mirror.current;
    if (!ta || !mi) return;
    copyLayout(ta, mi);
    mi.scrollTop = ta.scrollTop;
  };
  useLayoutEffect(sync);
  useEffect(() => {
    const ta = areaRef.current;
    if (!ta || mode !== 'own') return;
    const ro = new ResizeObserver(sync);
    ro.observe(ta);
    return () => ro.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mode]);

  const marked = (p: Place) => !!bad && bad.words.has(p.word) && flagged(p.word) && p.end !== bad.typing;
  const parts: (string | Place)[] = [];
  let at = 0;
  for (const p of places)
    if (marked(p)) {
      parts.push(value.slice(at, p.start), p);
      at = p.end;
    }
  parts.push(`${value.slice(at)}\n`);

  /** Заменить кусок текста — через правку (Ctrl+Z её отменяет), поле получает новый текст обычным путём. */
  const replace = (start: number, end: number, text: string) => {
    const ta = areaRef.current;
    if (!ta) return;
    ta.focus();
    ta.setSelectionRange(start, end);
    document.execCommand('insertText', false, text);
  };
  const recheck = () => setBad((b) => (b ? { ...b } : b));
  const suggest = (p: Place, x: number, y: number) =>
    api.spellSuggest(p.word).then(
      (list) => {
        const items: MenuItem[] = [
          ...(list.length
            ? list.map(
                (w): MenuItem => ({
                  label: w,
                  strong: true,
                  run: () => {
                    if (areaRef.current?.value.slice(p.start, p.end) === p.word) replace(p.start, p.end, w);
                  },
                }),
              )
            : [{ label: 'Вариантов нет', off: true, run: () => undefined }]),
          'sep',
          {
            label: 'Добавить в словарь',
            icon: 'plus',
            run: () => {
              learnWord(p.word);
              recheck();
            },
          },
          {
            label: 'Пропустить',
            icon: 'x',
            run: () => {
              skipWord(p.word);
              recheck();
            },
          },
        ];
        openMenu({ clientX: x, clientY: y }, `Слово «${p.word}»`, items);
      },
      () => undefined,
    );
  /** Подчёркнутое слово под точкой окна — по прямоугольникам подложки. */
  const markAt = (x: number, y: number): Place | null => {
    const el = [...(mirror.current?.querySelectorAll<HTMLElement>('mark') ?? [])].find((m) => [...m.getClientRects()].some((r) => x >= r.left - 1 && x <= r.right + 1 && y >= r.top && y <= r.bottom));
    const start = Number(el?.dataset.start ?? NaN);
    return places.find((p) => p.start === start && marked(p)) ?? null;
  };
  const onMenu = (e: MouseEvent<HTMLTextAreaElement>) => {
    if (mode !== 'own' || touch.current) return;
    const p = markAt(e.clientX, e.clientY);
    if (!p) return;
    e.preventDefault();
    e.stopPropagation();
    void suggest(p, e.clientX, e.clientY);
  };
  // На телефоне — касание подчёркнутого слова: варианты под ним.
  const onTap = () => {
    const ta = areaRef.current;
    if (!touch.current || !ta || mode !== 'own' || ta.selectionStart !== ta.selectionEnd) return;
    const p = places.find((x) => x.start <= ta.selectionStart && ta.selectionStart <= x.end && marked(x));
    const el = p && mirror.current?.querySelector<HTMLElement>(`mark[data-start="${p.start}"]`);
    if (!p || !el) return;
    const r = el.getBoundingClientRect();
    void suggest(p, r.left, r.bottom + 4);
  };

  // Подсказки: курсор в конце слова не короче двух букв (не в цитате) — слова отправленных писем.
  const hint = (ta: HTMLTextAreaElement) => {
    const seq = ++hintSeq.current;
    const caret = ta.selectionStart;
    const before = ta.value.slice(0, caret);
    const m = /[\p{L}][\p{L}'’-]*$/u.exec(before);
    const line = before.slice(before.lastIndexOf('\n') + 1);
    if (!hinting || ta.selectionStart !== ta.selectionEnd || !m || m[0].length < 2 || LETTER.test(ta.value.charAt(caret)) || GLUE.test(before[m.index - 1] ?? '') || line.trimStart().startsWith('>')) return setHints(null);
    const prefix = m[0];
    window.setTimeout(() => {
      if (seq !== hintSeq.current) return;
      hintsFor(prefix).then((list) => {
        if (seq !== hintSeq.current || !list.length) return seq === hintSeq.current && setHints(null);
        const pt = caretPoint(ta, caret);
        setHints({ list, x: pt.x, y: pt.y, start: caret - prefix.length, end: caret, prefix });
      }, () => undefined);
    }, 60);
  };
  const accept = (word: string) => {
    const h = hints;
    setHints(null);
    hintSeq.current++;
    if (h && areaRef.current?.value.slice(h.start, h.end) === h.prefix) replace(h.start, h.end, `${word} `);
  };
  const onKey = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (!hints) return;
    if (e.key === 'Tab' && !e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey) {
      e.preventDefault();
      accept(hints.list[0]);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      hintSeq.current++;
      setHints(null);
    } else if (['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End', 'PageUp', 'PageDown'].includes(e.key)) setHints(null);
  };

  return (
    <div className="spell-area">
      <textarea
        ref={areaRef}
        className="input compose-body"
        rows={14}
        aria-label="Текст"
        lang="ru"
        spellCheck={mode === 'system'}
        value={value}
        disabled={disabled}
        onChange={(e) => {
          onChange(e.target.value);
          hint(e.target);
        }}
        onScroll={() => {
          sync();
          setHints(null);
        }}
        onKeyDown={onKey}
        onBlur={() => setHints(null)}
        onPointerDown={(e) => {
          touch.current = e.pointerType === 'touch';
          setHints(null);
        }}
        onClick={onTap}
        onContextMenu={onMenu}
        onPaste={onPaste}
      />
      {mode === 'own' && (
        <div ref={mirror} className="spell-mirror" aria-hidden="true">
          {parts.map((x, i) =>
            typeof x === 'string' ? (
              x
            ) : (
              <mark key={i} data-start={x.start}>
                {value.slice(x.start, x.end)}
              </mark>
            ),
          )}
        </div>
      )}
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
