import { useEffect, useRef } from 'react';
import { isMobileApp } from './api';

/**
 * Клавиши на компьютере. Клавиша — по месту на клавиатуре (`KeyboardEvent.code`), а не по букве: в русской
 * раскладке R — это «К», и «ответить» срабатывает в любой раскладке. С Shift — «Shift+KeyU».
 */
export const keyOf = (e: KeyboardEvent): string => (e.shiftKey ? 'Shift+' : '') + e.code;

/** Печатают ли сейчас: поле, список, текст письма — тогда клавиши остаются полю. */
export const typing = (e: KeyboardEvent): boolean => {
  const t = e.target as HTMLElement | null;
  return !!t && (t.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(t.tagName));
};

/** Открыто ли поверх что-то своё (меню, выбор папки или срока, окно) — Esc закрывает его, а не экран. */
export const overlayOpen = (): boolean => !!document.querySelector('.menu, .when, .sheet-back');

/**
 * Клавиши экрана: `map` — клавиша → действие. Не срабатывают на телефоне, пока печатают и с Ctrl, Alt, Cmd
 * (это клавиши системы и программы). Действие, которое вернуло false, клавишу не забирает.
 */
export function useKeys(map: Record<string, (e: KeyboardEvent) => boolean | void>, on = true) {
  const ref = useRef(map);
  ref.current = map;
  useEffect(() => {
    if (!on || isMobileApp) return;
    const handle = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey || e.repeat || typing(e)) return;
      const f = ref.current[keyOf(e)];
      if (!f) return;
      if (f(e) !== false) e.preventDefault();
    };
    window.addEventListener('keydown', handle);
    return () => window.removeEventListener('keydown', handle);
  }, [on]);
}

/** Клавиша для подсказки: варианты («↓» или «J»), вариант — одна клавиша или сочетание (Shift + I). */
type Keys = string[][];
const k = (...alts: string[]): Keys => alts.map((a) => a.split('+'));

/** Подсказка «Клавиши»: группы и строки — клавиши (как на клавиатуре) и что делают. */
export const KEYS: { title: string; note?: string; rows: [Keys, string][] }[] = [
  {
    title: 'Везде',
    rows: [
      [k('C'), 'Написать письмо'],
      [k('Z'), 'Отменить удаление или перенос (пока внизу «Отменить»)'],
      [k('?'), 'Эта подсказка'],
    ],
  },
  {
    title: 'Список писем',
    note: 'Действия — с выбранными письмами, а если ничего не выбрано — с письмом, на котором стоите.',
    rows: [
      [k('↓', 'J'), 'Следующее письмо'],
      [k('↑', 'K'), 'Предыдущее письмо'],
      [k('Enter', 'O'), 'Открыть'],
      [k('X'), 'Выбрать письмо'],
      [k('Shift+I'), 'Отметить прочитанным'],
      [k('Shift+U'), 'Отметить непрочитанным'],
      [k('S'), 'Важное — поставить или снять'],
      [k('V'), 'В папку…'],
      [k('!'), 'Это спам'],
      [k('Delete', '#'), 'Удалить'],
      [k('/'), 'Поиск'],
      [k('Esc'), 'Снять выбор'],
    ],
  },
  {
    title: 'Письмо',
    note: 'В цепочке R, A и F отвечают на последнее письмо; остальное — у каждого письма своими кнопками. Когда письмо открыто рядом со списком, S, Shift + U, V, ! и Delete работают как в списке: со строкой, на которой стоите, а если ни на одной — с открытым письмом.',
    rows: [
      [k('R'), 'Ответить'],
      [k('A'), 'Ответить всем'],
      [k('F'), 'Переслать'],
      [k('S'), 'Важное — поставить или снять'],
      [k('Shift+U'), 'Отметить непрочитанным'],
      [k('V'), 'В папку…'],
      [k('!'), 'Это спам'],
      [k('Delete', '#'), 'Удалить'],
      [k('U', 'Esc'), 'К списку (рядом со списком — закрыть письмо)'],
    ],
  },
  {
    title: 'Новое письмо',
    note: 'Правой кнопкой мыши по подчёркнутому слову — варианты исправления.',
    rows: [
      [k('Tab'), 'Вставить подсказку слова'],
      [k('Esc'), 'Убрать подсказки'],
    ],
  },
  {
    title: 'Меню (правая кнопка мыши)',
    rows: [
      [k('↓', '↑'), 'Пункты меню'],
      [k('Enter'), 'Выбрать'],
      [k('Esc'), 'Закрыть меню'],
      [k('Shift+F10'), 'Меню того, что в фокусе'],
    ],
  },
];
