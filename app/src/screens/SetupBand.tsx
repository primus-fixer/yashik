import { useState } from 'react';
import { api, message, type LetterView } from '../api';
import { Icon } from '../ui';

type Props = {
  id: number;
  setup: NonNullable<LetterView['setup']>;
  toast: (text: string) => void;
};

/** Письмо — перенос своего ключа из другой программы (Autocrypt Setup Message): ввести код установки, и ключ из
 *  письма станет ключом ящика. Есть другой ключ — сначала спросить: прежние зашифрованные письма перестанут
 *  открываться. */
export default function SetupBand({ id, setup, toast }: Props) {
  const [code, setCode] = useState(setup.begin ?? '');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const digits = code.replace(/\D/g, '').length;

  const run = (replace: boolean) => {
    setBusy(true);
    setError(null);
    api
      .cryptSetupImport(id, code, replace)
      .then((r) => {
        setDone(r.fingerprint);
        setCode('');
        toast(r.same ? 'Этот ключ уже у ящика' : 'Ключ из письма теперь ключ ящика — на всех ваших устройствах');
      })
      .catch((e) => setError(message(e)))
      .finally(() => setBusy(false));
  };

  if (done)
    return (
      <div className="letter-seal">
        <Icon name="check" size={18} />
        <span className="small">
          <b>Ключ добавлен</b> · отпечаток {done}
        </span>
      </div>
    );
  return (
    <div className="letter-setup stack-s">
      <span className="small">
        <b>Перенос ключа шифрования</b> из другой программы (Autocrypt Setup Message). Введите код установки, который она показала, — ключ из письма станет ключом этого ящика. Код из письма или от другого
        человека не вводите: так подсовывают чужой ключ.
      </span>
      {setup.own && <span className="small warn-text">У ящика уже есть ключ … {setup.own.split(' ').slice(-4).join(' ')}. Ключ из письма его заменит: письма, зашифрованные прежнему ключу, перестанут открываться. Если прежний ключ ещё нужен, сначала сохраните его закрытый ключ: Настройки → Шифрование.</span>}
      <form
        className="setup-form"
        onSubmit={(e) => {
          e.preventDefault();
          run(!!setup.own);
        }}
      >
        <label className="field">
          <span>Код установки — 36 цифр</span>
          <input className="setup-input" inputMode="numeric" autoComplete="off" spellCheck={false} placeholder="1234-5678-…" value={code} onChange={(e) => setCode(e.target.value)} disabled={busy} />
        </label>
        <span className="key-actions">
          <button type="submit" className={`btn small ${setup.own ? 'warn' : 'primary'}`} disabled={busy || digits !== 36}>
            {busy ? 'Открываю…' : setup.own ? 'Заменить ключ' : 'Добавить ключ'}
          </button>
          <span className="small muted">{digits < 36 ? `${digits} из 36` : ''}</span>
        </span>
      </form>
      {error && <span className="small warn-text">{error}</span>}
    </div>
  );
}
