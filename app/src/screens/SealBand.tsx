import type { Seal } from '../api';
import { Icon } from '../ui';

/** Отпечаток коротко: последние четыре группы — как «длинный номер ключа» у GnuPG. */
const short = (fingerprint: string) =>
  (fingerprint.replace(/\s/g, '').match(/.{1,4}/g) ?? [])
    .slice(-4)
    .join(' ')
    .toUpperCase();

/** Зашифровано ли письмо и чья на нём подпись — полосой под заголовком письма. `trust` — подтверждён ли ключ
 *  отправителя при встрече (или сменился после проверки). */
export default function SealBand({ seal, trust }: { seal: Seal; trust?: 'verified' | 'changed' | null }) {
  if (!seal.encrypted && !seal.signature) return null;
  if (seal.error)
    return (
      <div className="letter-seal warn">
        <Icon name="lock" size={18} />
        <span className="small">
          Письмо зашифровано и не открылось: {seal.error}. Если ключ этого ящика есть в другой программе, добавьте его: Настройки → Шифрование.
        </span>
      </div>
    );
  const sig = seal.signature;
  const changed = sig?.kind === 'valid' && trust === 'changed';
  const signText =
    sig?.kind === 'valid'
      ? trust === 'verified'
        ? `подпись проверена, ключ … ${short(sig.fingerprint)} подтверждён при встрече`
        : changed
          ? `подпись проверена, но ключ отправителя … ${short(sig.fingerprint)} сменился после проверки при встрече — сверьте отпечатки заново (Настройки → Шифрование)`
          : `подпись проверена, ключ … ${short(sig.fingerprint)}`
      : sig?.kind === 'unknown'
        ? 'подпись не проверить: ключа отправителя нет'
        : sig?.kind === 'bad'
          ? 'подпись не сходится — письмо могли изменить по дороге'
          : 'без подписи';
  return (
    <div className={`letter-seal${sig?.kind === 'bad' || changed ? ' warn' : ''}`}>
      <Icon name={seal.encrypted ? 'lock' : 'check'} size={18} />
      <span className="small">
        <b>{seal.encrypted ? 'Зашифровано' : 'Подписано'}</b> · {signText}
      </span>
    </div>
  );
}
