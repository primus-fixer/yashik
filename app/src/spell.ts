import { store, stored } from '@primus-fixer/kit/ui';
import { api, isMobileApp } from './api';

/**
 * Правописание в новом письме. Проверяют словари «Ящика» (русский и английский — в ядре, одинаково на Windows и
 * Android), «системная» — проверка WebView (на Windows — только на языке системы) или клавиатуры телефона.
 * Свой словарь («Добавить в словарь») и выбор — настройки устройства.
 */
export type SpellMode = 'own' | 'system' | 'off';

const MODE_KEY = 'yashik.spell';
const HINTS_KEY = 'yashik.hints';
const WORDS_KEY = 'yashik.words';

export const spellMode = (): SpellMode => {
  const v = stored(MODE_KEY, 'own');
  return v === 'system' || v === 'off' ? v : 'own';
};
export const setSpellMode = (m: SpellMode) => store(MODE_KEY, m);

/** Подсказки слов при наборе: на компьютере — по умолчанию, на телефоне подсказывает клавиатура. */
export const hintsOn = (): boolean => stored(HINTS_KEY, isMobileApp ? 'off' : 'on') === 'on';
export const setHintsOn = (on: boolean) => store(HINTS_KEY, on ? 'on' : 'off');

/** Свой словарь: слова, которые проверка не подчёркивает (и подсказывает при наборе). */
export function ownWords(): string[] {
  try {
    const v = JSON.parse(stored(WORDS_KEY, '[]'));
    return Array.isArray(v) ? v.filter((w) => typeof w === 'string') : [];
  } catch {
    return [];
  }
}
const saveWords = (words: string[]) => store(WORDS_KEY, JSON.stringify([...new Set(words)].sort((a, b) => a.localeCompare(b, 'ru'))));
export const learnWord = (w: string) => saveWords([...ownWords(), w]);
export const forgetWord = (w: string) => saveWords(ownWords().filter((x) => x !== w));
const owned = (w: string) => ownWords().some((x) => x.toLowerCase() === w.toLowerCase());

/** Слова, пропущенные до конца работы приложения («Пропустить»). */
const skipped = new Set<string>();
export const skipWord = (w: string) => skipped.add(w);

/** Уже проверенные слова: правильно ли написано. */
const known = new Map<string, boolean>();

/** Подчеркнуть ли слово: словарь его не знает, и его не добавили в свой словарь и не пропустили. */
export const flagged = (w: string) => known.get(w) === false && !skipped.has(w) && !owned(w);

const CYR = /^[Ѐ-ӿ'’-]+$/;
const LAT = /^[A-Za-z'’-]+$/;

/** Слово для проверки: буквы одной письменности, не сокращение заглавными и без заглавных внутри (как в ядре). */
export function checkable(w: string): boolean {
  const letters = w.replace(/['’-]/g, '');
  if (letters.length < 2 || !(CYR.test(w) || LAT.test(w))) return false;
  return letters.slice(1) === letters.slice(1).toLowerCase();
}

/** Из присланных — слова с ошибкой (непроверенные спрашиваются у ядра одним вызовом). */
export async function misspelled(words: string[]): Promise<Set<string>> {
  const ask = [...new Set(words)].filter((w) => !known.has(w));
  if (ask.length) {
    const bad = new Set(await api.spellCheck(ask));
    for (const w of ask) known.set(w, !bad.has(w));
  }
  return new Set(words.filter(flagged));
}

/** Слово в тексте: узел, начало и конец. */
export type Spot = { word: string; node: Text; start: number; end: number };

const WORD = /[\p{L}][\p{L}\p{M}'’-]*/gu;
/** Рядом с этим — не слово, а адрес, файл или число: mail.ru, отчёт_2, user@site. */
const GLUE = /[\p{N}@_/\\]/u;
const LETTER = /\p{L}/u;

/** Цитата, ссылка и код — не проверяются: цитату писал не человек, ссылки и код — не слова. */
const skippedIn = (n: Node, root: HTMLElement) => {
  const el = n.parentElement?.closest('blockquote, a, code, pre');
  return !!el && root.contains(el);
};

/** Оформление внутри строки: слово может продолжаться в соседнем узле («пр<b>ив</b>ет»). */
const INLINE = new Set(['B', 'I', 'U', 'S', 'STRONG', 'EM', 'SPAN', 'A', 'CODE', 'FONT', 'STRIKE', 'SUB', 'SUP', 'MARK', 'SMALL']);

/** Текст рядом с узлом в той же строке (до или после); за границей абзаца, строки или списка — пусто. */
function neighbor(node: Node, dir: -1 | 1, root: HTMLElement): string {
  let cur: Node = node;
  for (;;) {
    const sib = dir < 0 ? cur.previousSibling : cur.nextSibling;
    if (sib) {
      if (sib.nodeType === Node.TEXT_NODE) return (sib as Text).data;
      return sib.nodeType === Node.ELEMENT_NODE && INLINE.has((sib as Element).tagName) ? ((sib as Element).textContent ?? '') : '';
    }
    const parent = cur.parentNode;
    if (!parent || parent === root || parent.nodeType !== Node.ELEMENT_NODE || !INLINE.has((parent as Element).tagName)) return '';
    cur = parent;
  }
}

/** Слова текста в элементе — по текстовым узлам, без цитат, ссылок и адресов; слово, разорванное оформлением
 *  («пр<b>ив</b>ет»), не проверяется. */
export function spotsIn(root: HTMLElement): Spot[] {
  const nodes: Text[] = [];
  const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let n = walk.nextNode(); n; n = walk.nextNode()) nodes.push(n as Text);
  const out: Spot[] = [];
  nodes.forEach((node) => {
    if (skippedIn(node, root)) return;
    const text = node.data;
    for (const m of text.matchAll(WORD)) {
      const raw = m[0];
      const word = raw.replace(/['’-]+$/, '');
      const start = m.index ?? 0;
      const end = start + word.length;
      const before = start > 0 ? text[start - 1] : neighbor(node, -1, root).slice(-1);
      const after = end < text.length ? text[end] : neighbor(node, 1, root).charAt(0);
      if (GLUE.test(before) || GLUE.test(after)) continue;
      // Слово продолжается в соседнем узле (часть выделена жирным) или это домен (mail.ru).
      if ((start === 0 && LETTER.test(before)) || (end === text.length && LETTER.test(after))) continue;
      if (after === '.' && LETTER.test(text[end + 1] ?? '')) continue;
      if (!checkable(word)) continue;
      out.push({ word, node, start, end });
    }
  });
  return out;
}

/** Слово под точкой окна (правая кнопка, касание) внутри элемента. */
export function spotAt(root: HTMLElement, x: number, y: number): Spot | null {
  const r = document.caretRangeFromPoint?.(x, y);
  if (!r || r.startContainer.nodeType !== Node.TEXT_NODE || !root.contains(r.startContainer)) return null;
  return spotAround(root, r.startContainer as Text, r.startOffset);
}

/** Слово вокруг места в текстовом узле. */
export function spotAround(root: HTMLElement, node: Text, offset: number): Spot | null {
  if (skippedIn(node, root)) return null;
  return spotsIn(root).find((s) => s.node === node && s.start <= offset && offset <= s.end) ?? null;
}

/** Подсказки к началу слова: слова отправленных писем (из ядра) и свой словарь. */
export async function hintsFor(prefix: string): Promise<string[]> {
  const p = prefix.toLowerCase();
  const own = ownWords().filter((w) => w.toLowerCase().startsWith(p) && w.length >= prefix.length + 2);
  const list = await api.wordHints(prefix);
  const upper = prefix[0] !== prefix[0].toLowerCase();
  const all = [...list, ...own.map((w) => (upper ? w[0].toUpperCase() + w.slice(1) : w))];
  return [...new Map(all.map((w) => [w.toLowerCase(), w])).values()].slice(0, 3);
}
