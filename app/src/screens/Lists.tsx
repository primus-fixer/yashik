import { Cut } from '../ui';

/** Рассылки: отдельно от личных писем (своя папка, без уведомлений) или вместе с ними во «Входящих». У каждого устройства своя настройка. */
export default function ListsSection({ apart, onChange }: { apart: boolean; onChange: (apart: boolean) => void }) {
  return (
    <Cut id="lists" title="Рассылки" hint={apart ? 'отдельно' : 'во «Входящих»'}>
      <label className="cloud-check">
        <input type="checkbox" role="switch" aria-label="Отдельно от личных писем" checked={apart} onChange={(e) => onChange(e.target.checked)} />
        <span className="row-label">
          <span>Отдельно от личных писем</span>
          <span className="small muted">Письма магазинов, сервисов и новостные рассылки — в папке «Рассылки» и без уведомлений. Во «Входящих» остаются личные письма.</span>
        </span>
      </label>
      <p className="small muted">Рассылку видно по служебным заголовкам письма. Отписаться можно из самого письма — кнопкой «Отписаться».</p>
    </Cut>
  );
}
