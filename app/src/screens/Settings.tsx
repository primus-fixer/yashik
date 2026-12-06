import { useEffect, useState } from 'react';
import { SCHEMES, UpdateSection, store, type ThemeMode } from '@primus-fixer/kit/ui';
import type { Nav, Reading } from '../App';
import { api, inApp, isMobileApp, message, type About } from '../api';
import Keys from './Keys';
import { IMAGES_KEY, LOOK_KEY, letterLook, picturesMode, type Look, type Pictures } from './Letter';
import { Cut, Icon, NAME, Seg } from '../ui';
import AccountsSection from './Accounts';
import CloudSection from './Cloud';
import SecuritySection, { type Security } from './Security';
import StorageSection from './Storage';
import BackgroundSection from './Background';
import ListsSection from './Lists';
import CryptoSection from './Crypto';
import TextsSection from './Texts';
import SpellSection from './Spell';
import ArchiveSection from './Archive';
import BackupSection from './Backup';
import ClaudeSection from './Claude';
import WifiSection from './Wifi';

type Props = {
  scheme: string;
  setScheme: (s: string) => void;
  mode: ThemeMode;
  setMode: (m: ThemeMode) => void;
  nav: Nav;
  /** Вход по PIN-коду и отпечатку. */
  security: Security;
  /** Пришли записи с другого устройства — перечитать. */
  onSynced: () => void;
  /** Счётчик обновлений с других устройств: разделы перечитывают данные. */
  synced: number;
  /** Ящики подключили или отключили. */
  onAccounts: () => void;
  /** Сколько ящиков подключено: разделы с ящиками перечитывают данные, когда это меняется. */
  accounts: number;
  /** Рассылки отдельно от личных писем. */
  apart: boolean;
  onApart: (apart: boolean) => void;
  /** Где открывается письмо на компьютере: поверх списка или рядом с ним. */
  reading: Reading;
  onReading: (r: Reading) => void;
};

const METHOD: Record<string, string> = {
  dpapi: 'ключ базы защищён учётной записью Windows',
  'android-keystore': 'ключ базы — в хранилище ключей Android',
  file: 'ключ базы — в файле рядом с базой (режим разработки)',
  demo: 'демо в браузере: данные не сохраняются',
};

/** Настройки — один экран из разделов под катом. */
export default function Settings({ scheme, setScheme, mode, setMode, nav, security, onSynced, synced, onAccounts, accounts, apart, onApart, reading, onReading }: Props) {
  const [about, setAbout] = useState<About | null>(null);
  const dark = mode === 'dark' || (mode === 'system' && window.matchMedia('(prefers-color-scheme: dark)').matches);

  useEffect(() => {
    api.about().then(setAbout, (e) => nav.toast(message(e)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const [keys, setKeys] = useState(false);
  // Картинки из интернета в письмах — настройка устройства.
  const [pictures, setPicturesState] = useState<Pictures>(picturesMode);
  const setPictures = (p: Pictures) => {
    store(IMAGES_KEY, p);
    setPicturesState(p);
  };
  // Письма с оформлением в тёмной теме — тёмные или как прислали (настройка устройства).
  const [look, setLookState] = useState<Look>(letterLook);
  const setLook = (v: Look) => {
    store(LOOK_KEY, v);
    setLookState(v);
  };

  return (
    <div className="stack settings">
      <h1 className="screen-title">Настройки</h1>

      <AccountsSection onChange={onAccounts} toast={nav.toast} synced={synced} />

      <BackgroundSection toast={nav.toast} />

      <ListsSection apart={apart} onChange={onApart} />

      <TextsSection toast={nav.toast} synced={synced} accounts={accounts} />

      <SpellSection />

      <CryptoSection toast={nav.toast} synced={synced} accounts={accounts} />

      <StorageSection toast={nav.toast} synced={synced} />

      <ArchiveSection toast={nav.toast} synced={synced} />

      <ClaudeSection toast={nav.toast} synced={synced} />

      <Cut id="look" title="Вид" hint={`${SCHEMES[scheme]?.name ?? ''}, ${mode === 'dark' ? 'тёмная' : mode === 'light' ? 'светлая' : 'как в системе'}${!isMobileApp && reading === 'side' ? ', письмо рядом' : ''}`}>
        <div className="schemes" role="group" aria-label="Расцветка">
          {Object.entries(SCHEMES).map(([id, s]) => {
            const t = dark ? s.dark : s.light;
            return (
              <button key={id} type="button" className={`scheme${id === scheme ? ' on' : ''}`} aria-pressed={id === scheme} onClick={() => setScheme(id)}>
                <span className="swatch" style={{ background: `linear-gradient(90deg, ${t.own} 50%, ${t.work} 50%)` }} />
                <span>{s.name}</span>
              </button>
            );
          })}
        </div>
        <Seg
          cols
          small
          label="Тема"
          value={mode}
          options={[
            ['light', 'Светлая'],
            ['dark', 'Тёмная'],
            ['system', 'Как в системе'],
          ]}
          onChange={setMode}
        />
        {!isMobileApp && (
          <div className="stack-s">
            <p className="small">Письмо открывается</p>
            <Seg
              cols
              small
              label="Письмо открывается"
              value={reading}
              options={[
                ['over', 'Поверх списка'],
                ['side', 'Рядом со списком'],
              ]}
              onChange={onReading}
            />
            <p className="small muted">
              {reading === 'side'
                ? 'Список писем слева, открытое письмо справа. В узком окне письмо всё равно открывается поверх списка.'
                : 'Письмо открывается вместо списка, к списку — кнопкой «Назад».'}
            </p>
          </div>
        )}
        <div className="stack-s">
          <p className="small">Картинки из интернета в письмах</p>
          <Seg
            cols
            small
            label="Картинки из интернета в письмах"
            value={pictures}
            options={[
              ['auto', 'Показывать сразу'],
              ['button', 'Только по кнопке'],
            ]}
            onChange={setPictures}
          />
          <p className="small muted">
            {pictures === 'auto'
              ? 'По картинкам отправитель узнаёт, что письмо открыли. В «Спаме» они всё равно — только по кнопке «Показать картинки».'
              : 'По картинкам отправитель узнаёт, что письмо открыли: они загрузятся, только когда нажмёте «Показать картинки» в письме.'}
          </p>
        </div>
        <div className="stack-s">
          <p className="small">Письма в тёмной теме</p>
          <Seg
            cols
            small
            label="Письма в тёмной теме"
            value={look}
            options={[
              ['dark', 'Тёмные'],
              ['light', 'Как прислали'],
            ]}
            onChange={setLook}
          />
          <p className="small muted">
            {look === 'dark'
              ? 'Письмо с оформлением перекрашивается в тёмные цвета, картинки — как есть, чуть приглушённые; письмо, оформленное тёмным, остаётся как есть. У одного письма — «Ещё» → «Показать как прислали».'
              : 'Письмо с оформлением — на белом, как его оформил отправитель: в тёмной теме оно ярче остального экрана.'}
          </p>
        </div>
        {!isMobileApp && (
          <button type="button" className="link-btn" onClick={() => setKeys(true)}>
            <Icon name="keyboard" size={18} /> Клавиши — что можно делать с клавиатуры
          </button>
        )}
      </Cut>
      {keys && <Keys onClose={() => setKeys(false)} />}

      <SecuritySection sec={security} />

      <WifiSection onSynced={onSynced} />

      <CloudSection />

      <BackupSection toast={nav.toast} onRestored={onSynced} />

      <UpdateSection api={api} />

      <Cut id="data" title="Данные">
        <p className="small muted">
          Ящики и пароли — в зашифрованной базе на устройстве{about ? `; ${METHOD[about.key_method] ?? about.key_method}` : ''}. На другие ваши устройства они уходят только по Wi-Fi или через облако, а в файл — резервной копией; везде — зашифрованными.
        </p>
        {!inApp && <p className="small warn-text">Это демо в браузере: изменения пропадут после перезагрузки.</p>}
      </Cut>

      <p className="small muted3">
        {NAME} {__APP_VERSION__}
      </p>
    </div>
  );
}
