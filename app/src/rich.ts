// Оформление нового письма: простой текст ⇄ HTML редактора, чистка вставленного, подпись при смене ящика.

const esc = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

/** Простой текст — в HTML редактора: строки — абзацами, «> » — цитатой, адреса сайтов — ссылками. */
export function textToHtml(text: string): string {
  const lines = text.replace(/\r\n/g, '\n').split('\n');
  const out: string[] = [];
  let quote: string[] = [];
  const link = (s: string) => esc(s).replace(/(https?:\/\/[^\s<>"«»]+)/g, (u) => `<a href="${u.replace(/[.,;:!?)]+$/, '')}">${u}</a>`);
  const flush = () => {
    if (quote.length) out.push(`<blockquote>${quote.map((l) => (l ? link(l) : '<br>')).join('<br>')}</blockquote>`);
    quote = [];
  };
  for (const line of lines) {
    if (line.startsWith('>')) {
      quote.push(line.replace(/^>\s?/, ''));
      continue;
    }
    flush();
    out.push(line ? `<div>${link(line)}</div>` : '<div><br></div>');
  }
  flush();
  return out.join('');
}

/** HTML редактора — простым текстом (для «без оформления» и шаблонов): цитата — «> », список — «• ». */
export function htmlToText(html: string): string {
  const doc = new DOMParser().parseFromString(`<body>${html}</body>`, 'text/html');
  const lines: string[] = [];
  let cur = '';
  const br = (quote: number) => {
    lines.push('> '.repeat(quote) + cur.trimEnd());
    cur = '';
  };
  const block = (quote: number) => {
    if (cur.trim()) br(quote);
    else cur = '';
  };
  const walk = (node: Node, quote: number, list: { ordered: boolean; n: number } | null) => {
    for (const child of Array.from(node.childNodes)) {
      if (child.nodeType === Node.TEXT_NODE) {
        cur += (child.textContent ?? '').replace(/\s+/g, ' ');
        continue;
      }
      if (child.nodeType !== Node.ELEMENT_NODE) continue;
      const el = child as HTMLElement;
      const tag = el.tagName.toLowerCase();
      if (tag === 'br') {
        br(quote);
      } else if (tag === 'blockquote') {
        block(quote);
        walk(el, quote + 1, list);
        block(quote + 1);
      } else if (tag === 'ul' || tag === 'ol') {
        block(quote);
        walk(el, quote, { ordered: tag === 'ol', n: 0 });
        block(quote);
      } else if (tag === 'li') {
        block(quote);
        if (list) list.n += 1;
        cur += list?.ordered ? `${list.n}. ` : '• ';
        walk(el, quote, list);
        block(quote);
      } else if (tag === 'a') {
        walk(el, quote, list);
        const href = el.getAttribute('href') ?? '';
        const shown = (el.textContent ?? '').trim();
        const bare = href.replace(/^mailto:/, '');
        if (href && shown && shown !== bare && shown !== href) cur += ` (${bare})`;
      } else if (['div', 'p', 'h1', 'h2', 'h3', 'pre'].includes(tag)) {
        block(quote);
        walk(el, quote, list);
        block(quote);
        if (tag === 'p') lines.push('> '.repeat(quote).trimEnd());
      } else {
        walk(el, quote, list);
      }
    }
  };
  walk(doc.body, 0, null);
  block(0);
  // Не больше одной пустой строки подряд.
  return lines
    .map((l) => (l.trim() === '--' ? '-- ' : l.trimEnd()))
    .filter((l, i, all) => l !== '' || (i > 0 && all[i - 1] !== ''))
    .join('\n')
    .trim();
}

const KEEP = new Set(['b', 'strong', 'i', 'em', 'u', 's', 'strike', 'a', 'ul', 'ol', 'li', 'br', 'p', 'div', 'blockquote', 'pre', 'code', 'h1', 'h2', 'h3']);
const DROP = new Set(['script', 'style', 'head', 'title', 'meta', 'link', 'iframe', 'object', 'svg', 'img', 'video', 'audio']);

/** Вставленное из Word или сайта — только оформление текста: без стилей, картинок и скриптов. */
export function cleanPaste(html: string): string {
  const doc = new DOMParser().parseFromString(html, 'text/html');
  const clean = (node: Node): string =>
    Array.from(node.childNodes)
      .map((child) => {
        if (child.nodeType === Node.TEXT_NODE) return esc(child.textContent ?? '');
        if (child.nodeType !== Node.ELEMENT_NODE) return '';
        const el = child as HTMLElement;
        const tag = el.tagName.toLowerCase();
        if (DROP.has(tag)) return '';
        const inner = clean(el);
        if (!KEEP.has(tag)) return inner;
        if (tag === 'br') return '<br>';
        if (tag === 'a') {
          const href = el.getAttribute('href') ?? '';
          return /^(https?:|mailto:)/i.test(href) ? `<a href="${esc(href)}">${inner}</a>` : inner;
        }
        return `<${tag}>${inner}</${tag}>`;
      })
      .join('');
  return clean(doc.body);
}

/** Блок подписи в простом тексте: «-- » на отдельной строке (по ней почтовые программы узнают подпись). */
export const signatureBlock = (sig: string) => (sig.trim() ? `\n\n-- \n${sig.trimEnd()}` : '');

/** Сменили ящик — сменить подпись в тексте, если прежняя там на месте (как `templates::swap` в ядре). */
export function swapSignature(body: string, oldSig: string, newSig: string): string {
  const oldBlock = signatureBlock(oldSig);
  const newBlock = signatureBlock(newSig);
  if (oldBlock) {
    const pos = body.indexOf(oldBlock);
    return pos < 0 ? body : body.slice(0, pos) + newBlock + body.slice(pos + oldBlock.length);
  }
  if (!newBlock) return body;
  if (!body.trim()) return newBlock;
  const lines = body.split('\n');
  let offset = 0;
  for (const line of lines) {
    const t = line.trim();
    if (t.endsWith('пишет:') || t.startsWith('---------- Пересланное')) {
      const before = body.slice(0, offset).replace(/\n+$/, '');
      return before.trimEnd() + newBlock + body.slice(before.length);
    }
    offset += line.length + 1;
  }
  return body.trimEnd() + newBlock;
}

/** Где в тексте кончается своё и начинается подпись или цитата (пересланное письмо). */
export function ownEnd(body: string, sig: string): number {
  const block = signatureBlock(sig);
  const atSig = block ? body.indexOf(block) : -1;
  if (atSig >= 0) return atSig;
  let offset = 0;
  for (const line of body.split('\n')) {
    const t = line.trim();
    if (t === '--' || t.endsWith('пишет:') || t.startsWith('---------- Пересланное')) return body.slice(0, offset).replace(/\n+$/, '').length;
    offset += line.length + 1;
  }
  return body.length;
}

/** Вставить текст шаблона: после своего текста, перед подписью и цитатой. */
export function insertTemplate(body: string, sig: string, text: string): string {
  const cut = ownEnd(body, sig);
  const own = body.slice(0, cut).trimEnd();
  return `${own ? `${own}\n\n` : ''}${text.trimEnd()}${body.slice(cut)}`;
}
