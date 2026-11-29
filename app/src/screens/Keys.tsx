import { useEffect } from 'react';
import { KEYS } from '../keys';
import { Icon } from '../ui';

/** «Клавиши»: что можно делать с клавиатуры на компьютере. Закрывается Esc, крестиком и нажатием мимо. */
export default function Keys({ onClose }: { onClose: () => void }) {
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      e.preventDefault();
      onClose();
    };
    window.addEventListener('keydown', key, true);
    return () => window.removeEventListener('keydown', key, true);
  }, [onClose]);
  return (
    <div className="sheet-back" onClick={onClose}>
      <div className="sheet keys" role="dialog" aria-label="Клавиши" onClick={(e) => e.stopPropagation()}>
        <div className="sheet-head">
          <h2 className="sec">Клавиши</h2>
          <button type="button" className="icon-btn" aria-label="Закрыть" onClick={onClose}>
            <Icon name="x" />
          </button>
        </div>
        <p className="small muted">Клавиши работают и в русской раскладке: R — это и «К».</p>
        {KEYS.map((g) => (
          <section key={g.title} className="stack-s">
            <h3 className="label keys-title">{g.title}</h3>
            {g.note && <p className="small muted">{g.note}</p>}
            <dl className="keys-list">
              {g.rows.map(([alts, text]) => (
                <div key={text + alts.join()} className="keys-row">
                  <dt>
                    {alts.map((combo, i) => (
                      <span key={i}>
                        {i > 0 && <span className="muted"> или </span>}
                        {combo.map((key, j) => (
                          <span key={j}>
                            {j > 0 && ' + '}
                            <kbd>{key}</kbd>
                          </span>
                        ))}
                      </span>
                    ))}
                  </dt>
                  <dd>{text}</dd>
                </div>
              ))}
            </dl>
          </section>
        ))}
      </div>
    </div>
  );
}
