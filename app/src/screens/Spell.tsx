import { useState } from 'react';
import { isMobileApp } from '../api';
import { forgetWord, hintsOn, ownWords, setHintsOn, setSpellMode, spellMode, type SpellMode } from '../spell';
import { Cut, Icon, Seg } from '../ui';

const MODES: Record<SpellMode, string> = { own: 'русский и английский', system: 'системная', off: 'выключена' };

/** Настройки → «Правописание»: чья проверка, подсказки при наборе, свой словарь. Настройки устройства. */
export default function SpellSection() {
  const [mode, setMode] = useState<SpellMode>(spellMode);
  const [hints, setHints] = useState(hintsOn);
  const [words, setWords] = useState(ownWords);
  return (
    <Cut id="spell" title="Правописание" hint={`проверка: ${MODES[mode]}${hints ? ', подсказки слов' : ''}`}>
      <div className="stack-s">
        <p className="small">Проверка правописания в новом письме</p>
        <Seg
          cols
          small
          label="Проверка правописания"
          value={mode}
          options={[
            ['own', 'Словари «Ящика»'],
            ['system', 'Системная'],
            ['off', 'Выключена'],
          ]}
          onChange={(m) => {
            setSpellMode(m);
            setMode(m);
          }}
        />
        <p className="small muted">
          {mode === 'own'
            ? `Русский и английский словари — внутри приложения, на любом языке системы. Слова с ошибкой подчёркиваются; ${isMobileApp ? 'коснитесь слова' : 'правая кнопка мыши на слове'} — варианты исправления, «Добавить в словарь» и «Пропустить».`
            : mode === 'system'
              ? isMobileApp
                ? 'Проверяет клавиатура телефона — на её языках.'
                : 'Проверяет Windows — только на языке системы: при английской Windows русские слова будут подчёркнуты. Варианты — правой кнопкой мыши.'
              : 'Слова не проверяются.'}
        </p>
      </div>
      <div className="stack-s">
        <p className="small">Подсказки слов при наборе</p>
        <Seg
          cols
          small
          label="Подсказки слов при наборе"
          value={hints ? 'on' : 'off'}
          options={[
            ['on', 'Подсказывать'],
            ['off', 'Не подсказывать'],
          ]}
          onChange={(v) => {
            setHintsOn(v === 'on');
            setHints(v === 'on');
          }}
        />
        <p className="small muted">
          {hints
            ? `Слова из ваших отправленных писем и своего словаря — под курсором${isMobileApp ? '' : ': Tab вставляет первую подсказку, Esc убирает'}.`
            : isMobileApp
              ? 'Слова подсказывает клавиатура телефона.'
              : 'Подсказок под курсором нет.'}
        </p>
      </div>
      {words.length > 0 && (
        <div className="stack-s">
          <p className="small">Свой словарь — {words.length}</p>
          <div className="chips" role="group" aria-label="Свой словарь">
            {words.map((w) => (
              <button
                key={w}
                type="button"
                className="chip"
                aria-label={`Убрать «${w}» из словаря`}
                title="Убрать из словаря"
                onClick={() => {
                  forgetWord(w);
                  setWords(ownWords());
                }}
              >
                {w} <Icon name="x" size={14} stroke={2} />
              </button>
            ))}
          </div>
        </div>
      )}
      <p className="small muted3">Словари: русский — А. И. Лебедев (лицензия BSD), английский — SCOWL (MIT и BSD).</p>
    </Cut>
  );
}
